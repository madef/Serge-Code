use super::{clip, first_line, text_arg, ToolContext, ToolOutput};
use serde_json::Value;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

const DEFAULT_TIMEOUT: u64 = 120;
/// Output kept in memory while a command runs; the rest is read and dropped.
const MAX_CAPTURE: usize = 4 * 1024 * 1024;

fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        // The command runs in its own process group: this stops its children too.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

/// Counts the tests of a running command and tells the screens, not more
/// than a few times a second.
struct Counting {
    reader: crate::progress::Reader,
    tell: Option<super::Tell>,
    command: String,
    started: Instant,
    told: Option<Instant>,
}

impl Counting {
    fn feed(&mut self, stream: usize, bytes: &[u8]) {
        if !self.reader.feed(stream, bytes) {
            return;
        }
        let (Some(tell), Some(tally)) = (&self.tell, self.reader.tally()) else {
            return;
        };
        if self.told.is_none_or(|told| told.elapsed() >= Duration::from_millis(300)) {
            self.told = Some(Instant::now());
            (tell.0)(&self.command, &tally, self.started.elapsed().as_secs());
        }
    }
}

async fn drain(mut reader: impl AsyncRead + Unpin, sink: Arc<Mutex<Vec<u8>>>, counting: Arc<Mutex<Counting>>, stream: usize) {
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                counting.lock().unwrap().feed(stream, &chunk[..n]);
                let mut sink = sink.lock().unwrap();
                if sink.len() < MAX_CAPTURE {
                    sink.extend_from_slice(&chunk[..n]);
                }
            }
        }
    }
}

/// bash, ready to be given `-c` and a command. Confined, the command runs
/// through the program that applies the rules, then becomes bash: it may
/// read everything but write only where allowed. The keys of the providers
/// stay with the service either way.
pub fn launcher(ctx: &ToolContext) -> tokio::process::Command {
    let mut launcher = match &ctx.sandbox {
        Some(sandbox) => {
            let mut launcher = tokio::process::Command::new(&sandbox.program);
            launcher.arg("sandbox-exec");
            let granted = ctx.granted.lock().unwrap().clone();
            for folder in ctx.roots.iter().chain(&sandbox.writable).chain(&granted) {
                launcher.arg("--write").arg(folder);
            }
            launcher.arg("--").arg("bash");
            launcher
        }
        None => tokio::process::Command::new("bash"),
    };
    crate::secrets::keep_from(&mut launcher);
    launcher
}

/// Read by bash before the command: `tail`, `head` and `grep` used as the
/// filter of a pipe also write what they receive where Serge Code reads
/// it, so that the count of tests shows as it comes even when the command
/// only keeps its last lines. Nothing else changes: same output, same exit
/// code, and the scripts the command starts do not see any of this.
const TAP: &str = r#"unset BASH_ENV
if [ -n "$SERGE_CODE_TAP" ]; then
  __serge_code_tap() {
    local filter=$1
    shift
    if [ -p /dev/stdin ]; then
      tee -a "$SERGE_CODE_TAP" 2>/dev/null | command "$filter" "$@"
      return "${PIPESTATUS[1]}"
    fi
    command "$filter" "$@"
  }
  tail() { __serge_code_tap tail "$@"; }
  head() { __serge_code_tap head "$@"; }
  grep() { __serge_code_tap grep "$@"; }
  egrep() { __serge_code_tap egrep "$@"; }
fi
"#;

/// Where the file above is kept, written once.
fn tap_script() -> Option<std::path::PathBuf> {
    static SCRIPT: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            let file = dirs::cache_dir()?.join("serge-code").join("tap.sh");
            std::fs::create_dir_all(file.parent()?).ok()?;
            std::fs::write(&file, TAP).ok()?;
            Some(file)
        })
        .clone()
}

/// Follows the file a command's filters copy their input to.
async fn follow(tap: std::path::PathBuf, counting: Arc<Mutex<Counting>>, over: CancellationToken) {
    let mut read = 0u64;
    loop {
        let ended = over.is_cancelled();
        if let Ok(mut file) = tokio::fs::File::open(&tap).await {
            use tokio::io::AsyncSeekExt;
            if file.seek(std::io::SeekFrom::Start(read)).await.is_ok() {
                let mut fresh = Vec::new();
                if file.read_to_end(&mut fresh).await.is_ok() && !fresh.is_empty() {
                    read += fresh.len() as u64;
                    counting.lock().unwrap().feed(crate::progress::Reader::CAUGHT, &fresh);
                }
            }
        }
        if ended {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            _ = over.cancelled() => {}
        }
    }
}

pub async fn run_command(ctx: &ToolContext, args: &Value, cancel: &CancellationToken) -> ToolOutput {
    let Some(command) = text_arg(args, &["command", "cmd"]) else {
        return ToolOutput::error("missing \"command\"");
    };
    // A day at most: beyond, a number is a mistake, and the wait could not be computed.
    let timeout = Duration::from_secs(args["timeout_seconds"].as_u64().filter(|t| *t > 0).unwrap_or(DEFAULT_TIMEOUT).min(86_400));
    let mut launcher = launcher(ctx);
    // A file in memory the command's filters copy their input to; only when
    // somebody follows the count, and where a confined command may write.
    static TAPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tap = ctx.tell.as_ref().and(tap_script()).map(|script| {
        let tap = std::path::PathBuf::from(format!("/dev/shm/serge-code-tap-{}-{}", std::process::id(), TAPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        launcher.env("BASH_ENV", script).env("SERGE_CODE_TAP", &tap);
        tap
    });
    let mut child = match launcher
        .arg("-c")
        .arg(command)
        .current_dir(&ctx.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return ToolOutput::error(format!("cannot start bash: {e}")),
    };
    let pid = child.id();
    let output = Arc::new(Mutex::new(Vec::new()));
    let counting = Arc::new(Mutex::new(Counting { reader: Default::default(), tell: ctx.tell.clone(), command: first_line(command, 100), started: Instant::now(), told: None }));
    let readers = [
        tokio::spawn(drain(child.stdout.take().expect("stdout"), output.clone(), counting.clone(), 0)),
        tokio::spawn(drain(child.stderr.take().expect("stderr"), output.clone(), counting.clone(), 1)),
    ];
    let over = CancellationToken::new();
    let following = tap.clone().map(|tap| tokio::spawn(follow(tap, counting.clone(), over.clone())));
    enum End {
        Exit(Option<i32>),
        Timeout,
        Stopped,
    }
    let end = tokio::select! {
        status = child.wait() => End::Exit(status.ok().and_then(|s| s.code())),
        _ = tokio::time::sleep(timeout) => End::Timeout,
        _ = cancel.cancelled() => End::Stopped,
    };
    if !matches!(end, End::Exit(_)) {
        kill_group(pid);
        let _ = child.wait().await;
    }
    // A background child may keep the pipes open: do not wait for it forever.
    for mut reader in readers {
        if tokio::time::timeout(Duration::from_secs(2), &mut reader).await.is_err() {
            reader.abort();
        }
    }
    // What the filters caught is read to its end before the count is closed.
    over.cancel();
    if let Some(following) = following {
        let _ = tokio::time::timeout(Duration::from_secs(2), following).await;
    }
    if let Some(tap) = &tap {
        let _ = std::fs::remove_file(tap);
    }
    let text = String::from_utf8_lossy(&output.lock().unwrap()).to_string();
    let text = clip(text.trim_end());
    let last = text.lines().last().map(|l| first_line(l, 100)).unwrap_or_default();
    // A line without its end is read too: the command is over.
    let tests = {
        let mut counting = counting.lock().unwrap();
        counting.tell = None;
        counting.feed(0, b"\n");
        counting.feed(1, b"\n");
        counting.reader.tally()
    };
    let output = match end {
        End::Exit(Some(0)) => ToolOutput::ok(format!("exit code 0\n{text}"), format!("ok {last}").trim().to_string()),
        End::Exit(code) => ToolOutput {
            ok: false,
            content: format!("exit code {}\n{text}", code.map(|c| c.to_string()).unwrap_or_else(|| "unknown (killed by a signal)".into())),
            summary: format!("exit {} {last}", code.unwrap_or(-1)).trim().to_string(),
            images: Vec::new(),
            tests: None,
        },
        End::Timeout => ToolOutput {
            ok: false,
            content: format!("The command was stopped after {} seconds without finishing. Output so far:\n{text}", timeout.as_secs()),
            summary: format!("stopped after {} s", timeout.as_secs()),
            images: Vec::new(),
            tests: None,
        },
        End::Stopped => ToolOutput { ok: false, content: format!("The user stopped the command. Output so far:\n{text}"), summary: "stopped by the user".into(), images: Vec::new(), tests: None },
    };
    ToolOutput { tests, ..output }
}

#[cfg(test)]
mod tests {
    use super::super::test_context;
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn output_and_exit_code_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let ok = run_command(&ctx, &json!({"command": "echo out; echo err >&2; pwd"}), &CancellationToken::new()).await;
        assert!(ok.ok);
        assert!(ok.content.contains("out") && ok.content.contains("err"));
        assert!(ok.content.contains(ctx.cwd.to_str().unwrap()));
        let failed = run_command(&ctx, &json!({"command": "echo no; exit 3"}), &CancellationToken::new()).await;
        assert!(!failed.ok);
        assert!(failed.content.starts_with("exit code 3"));
    }

    #[tokio::test]
    async fn the_count_of_tests_shows_as_it_comes_through_a_filter() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        type Seen = Vec<(u64, Option<u64>)>;
        let told: Arc<Mutex<Seen>> = Arc::default();
        let seen = told.clone();
        ctx.tell = Some(crate::tools::Tell(Arc::new(move |_, tests, _| seen.lock().unwrap().push((tests.done, tests.total)))));
        let command = "(echo 'running 3 tests'; echo 'test a ... ok'; sleep 0.7; echo 'test b ... ok'; echo 'test c ... FAILED'; exit 101) 2>&1 | tail -2";
        let out = run_command(&ctx, &json!({"command": command}), &CancellationToken::new()).await;
        // What the model reads is what tail kept, and the code is tail's, as without Serge Code.
        assert!(out.ok && out.content.ends_with("test b ... ok\ntest c ... FAILED"), "{}", out.content);
        assert!(!out.content.contains("test a"));
        // Seen on the way, before the end; and the whole count at the end, nothing twice.
        assert!(told.lock().unwrap().contains(&(1, Some(3))), "{:?}", told.lock().unwrap());
        let tests = out.tests.unwrap();
        assert_eq!((tests.done, tests.total, tests.failed), (3, Some(3), 1));
        // A filter that reads a file, and a failing one, behave as ever.
        std::fs::write(dir.path().join("f.txt"), "one\ntwo\n").unwrap();
        let out = run_command(&ctx, &json!({"command": "tail -1 f.txt; echo x | grep -q y"}), &CancellationToken::new()).await;
        assert!(!out.ok && out.content.contains("exit code 1") && out.content.contains("two"), "{}", out.content);
    }

    #[tokio::test]
    async fn a_command_that_hangs_is_stopped_with_its_children() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let started = std::time::Instant::now();
        let out = run_command(&ctx, &json!({"command": "echo before; sleep 30 & sleep 30", "timeout_seconds": 1}), &CancellationToken::new()).await;
        assert!(!out.ok);
        assert!(out.content.contains("stopped after 1 seconds") && out.content.contains("before"));
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[tokio::test]
    async fn the_user_can_stop_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            trigger.cancel();
        });
        let out = run_command(&ctx, &json!({"command": "sleep 30"}), &cancel).await;
        assert!(out.content.contains("user stopped"));
    }
}
