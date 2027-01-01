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

pub async fn run_command(ctx: &ToolContext, args: &Value, cancel: &CancellationToken) -> ToolOutput {
    let Some(command) = text_arg(args, &["command", "cmd"]) else {
        return ToolOutput::error("missing \"command\"");
    };
    // A day at most: beyond, a number is a mistake, and the wait could not be computed.
    let timeout = Duration::from_secs(args["timeout_seconds"].as_u64().filter(|t| *t > 0).unwrap_or(DEFAULT_TIMEOUT).min(86_400));
    let mut launcher = launcher(ctx);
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
