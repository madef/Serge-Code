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

/// What a command would do to work that is already published, when it
/// would: the words put to the user before it runs.
#[derive(Debug, PartialEq)]
pub enum Rewrite {
    /// `git push` told to replace what the remote holds.
    ForcedPush,
    /// `git push` told to remove a branch or a tag of the remote.
    RemoteDelete,
    /// `git commit --amend`: asked only when the commit is already pushed.
    Amend,
}

/// The Git commands of a shell text that replace or remove published work.
/// Read from the words of the command: it catches a model's mistake, not
/// somebody who hides what they run.
pub fn rewrites(command: &str) -> Vec<(Rewrite, String)> {
    let mut found = Vec::new();
    // A commit made earlier in the same text: what is amended after it is not published yet.
    let mut committed = false;
    for simple in command.split(['\n', ';', '&', '|', '(', ')', '{', '}', '`']) {
        let words: Vec<String> = simple.split_whitespace().map(|word| word.trim_matches(|c| c == '"' || c == '\'').to_string()).collect();
        let Some(start) = words.iter().position(|word| word == "git" || word.ends_with("/git")) else {
            continue;
        };
        // Git's own options come before the name of the command.
        let mut rest = words[start + 1..].iter();
        let mut name = None;
        while let Some(word) = rest.next() {
            if matches!(word.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace") {
                rest.next();
            } else if !word.starts_with('-') {
                name = Some(word.as_str());
                break;
            }
        }
        let arguments: Vec<&str> = rest.map(String::as_str).collect();
        let short = |letter: char| arguments.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter));
        let what = match name {
            Some("push") => {
                let refs = || arguments.iter().filter(|a| !a.starts_with('-'));
                if short('f') || arguments.iter().any(|a| *a == "--force" || a.starts_with("--force-with-lease") || *a == "--mirror") || refs().any(|a| a.starts_with('+')) {
                    Some(Rewrite::ForcedPush)
                } else if short('d') || arguments.contains(&"--delete") || refs().skip(1).any(|a| a.starts_with(':')) {
                    Some(Rewrite::RemoteDelete)
                } else {
                    None
                }
            }
            Some("commit") if arguments.contains(&"--amend") => (!committed).then_some(Rewrite::Amend),
            Some("commit") => {
                committed = true;
                None
            }
            _ => None,
        };
        if let Some(what) = what {
            found.push((what, words[start..].join(" ")));
        }
    }
    found
}

/// Puts to the user a command that would replace or remove published work.
/// `None`: the command may run. Otherwise what the model is told instead.
pub async fn guard(ctx: &ToolContext, command: &str) -> Option<ToolOutput> {
    let mut asked = Vec::new();
    for (what, line) in rewrites(command) {
        if what == Rewrite::Amend {
            // Amending a commit nobody else has is nobody's business.
            let published = tokio::process::Command::new("git").args(["branch", "-r", "--contains", "HEAD"]).current_dir(&ctx.cwd).stdin(Stdio::null()).stderr(Stdio::null()).output().await;
            if !published.is_ok_and(|out| out.status.success() && !out.stdout.iter().all(u8::is_ascii_whitespace)) {
                continue;
            }
        }
        asked.push((what, line));
    }
    let (what, line) = asked.into_iter().next()?;
    const INSTEAD: &str = "Do not get around it: keep what is published and add a new commit on top, or report that you could not.";
    let Some(asker) = &ctx.asker else {
        return Some(ToolOutput::error(format!("`{line}` would replace or remove work that is already published: that needs the user's agreement, and there is nobody to ask here. {INSTEAD}")));
    };
    let french = crate::prompt::language() == Some("French");
    let shown = first_line(&line, 300);
    let (yes, no) = if french { ("Oui", "Non") } else { ("Yes", "No") };
    let question = match (&what, french) {
        (Rewrite::ForcedPush, true) => format!("Serge Code veut forcer un envoi : « {shown} ». Cela remplace des commits déjà publiés sur le dépôt distant. D'accord ?"),
        (Rewrite::ForcedPush, false) => format!("Serge Code wants to force a push: \"{shown}\". It replaces commits already published on the remote. Agreed?"),
        (Rewrite::RemoteDelete, true) => format!("Serge Code veut supprimer une branche ou une étiquette du dépôt distant : « {shown} ». D'accord ?"),
        (Rewrite::RemoteDelete, false) => format!("Serge Code wants to remove a branch or a tag of the remote: \"{shown}\". Agreed?"),
        (Rewrite::Amend, true) => format!("Serge Code veut réécrire un commit déjà publié : « {shown} ». Il faudra ensuite forcer l'envoi pour le publier. D'accord ?"),
        (Rewrite::Amend, false) => format!("Serge Code wants to rewrite a commit that is already published: \"{shown}\". Publishing it will then take a forced push. Agreed?"),
    };
    match asker.ask(&question, &[yes.to_string(), no.to_string()]).await {
        Some(answer) if answer == yes => None,
        Some(answer) if answer == no => Some(ToolOutput::error(format!("the user refused `{line}`: nothing was run. {INSTEAD}"))),
        // Anything else is the user's own words: nothing is run, and the model reads them.
        Some(answer) => Some(ToolOutput::error(format!("the user did not agree to `{line}` and answered: {answer}\nNothing was run."))),
        None => Some(ToolOutput::error("the user did not answer: the work was stopped")),
    }
}

pub async fn run_command(ctx: &ToolContext, args: &Value, cancel: &CancellationToken) -> ToolOutput {
    let Some(command) = text_arg(args, &["command", "cmd"]) else {
        return ToolOutput::error("missing \"command\"");
    };
    if let Some(refused) = guard(ctx, command).await {
        return refused;
    }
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

    #[test]
    fn a_forced_push_is_told_from_an_ordinary_one() {
        let kinds = |command: &str| rewrites(command).into_iter().map(|(what, _)| what).collect::<Vec<_>>();
        for forced in [
            "git push --force-with-lease origin main",
            "set -e\ncd android && ./gradlew assembleDebug\ngit add -A && git commit --no-edit -q && git push -f",
            "git -C /somewhere push origin +main",
            "git push --force-with-lease=main:abc origin main",
            "/usr/bin/git push -uf origin main",
            "git push --mirror",
        ] {
            assert!(kinds(forced).contains(&Rewrite::ForcedPush), "{forced}");
        }
        assert_eq!(kinds("git push origin --delete old"), [Rewrite::RemoteDelete]);
        assert_eq!(kinds("git push origin :old"), [Rewrite::RemoteDelete]);
        assert_eq!(kinds("git commit --amend --no-edit && git push origin main"), [Rewrite::Amend]);
        assert!(kinds("git commit -qm new && git commit --amend --no-edit").is_empty());
        for plain in [
            "git push origin main",
            "git push -u origin main",
            "git push --follow-tags",
            "git commit -m 'never push --force here'",
            "git log --format=%f -n 3",
            "echo git push; grep -rn -- --force docs",
            "git fetch --force origin",
        ] {
            assert!(kinds(plain).is_empty(), "{plain}");
        }
    }

    struct Answers(&'static str, Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl crate::tools::Asker for Answers {
        async fn authorize(&self, _folder: &std::path::Path, _path: &std::path::Path) -> bool {
            false
        }

        async fn ask(&self, question: &str, _options: &[String]) -> Option<String> {
            self.1.lock().unwrap().push(question.to_string());
            Some(self.0.to_string())
        }
    }

    /// A repository with one commit pushed to a remote of its own.
    fn pushed() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (remote, work) = (dir.path().join("remote.git"), dir.path().join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let git = |folder: &std::path::Path, args: &[&str]| {
            let status = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "init.defaultBranch=main"]).args(args).current_dir(folder).output().unwrap();
            assert!(status.status.success(), "{args:?}: {}", String::from_utf8_lossy(&status.stderr));
        };
        git(dir.path(), &["init", "-q", "--bare", "remote.git"]);
        git(&work, &["init", "-q"]);
        std::fs::write(work.join("a.txt"), "one\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-qm", "one"]);
        git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        (dir, work)
    }

    #[tokio::test]
    async fn a_forced_push_waits_for_the_user_and_is_not_run_when_refused() {
        let (_dir, work) = pushed();
        let head = |folder: &std::path::Path, name: &str| String::from_utf8(std::process::Command::new("git").args(["rev-parse", name]).current_dir(folder).output().unwrap().stdout).unwrap();
        let published = head(&work, "origin/main");
        let amend = "git -c user.name=t -c user.email=t@example.org commit -q --amend -m rewritten";
        let cancel = CancellationToken::new();

        // Refused: the published commit is neither rewritten nor replaced.
        let mut ctx = test_context(&work);
        let no = Arc::new(Answers("No", Mutex::default()));
        ctx.asker = Some(no.clone());
        let out = run_command(&ctx, &json!({"command": amend}), &cancel).await;
        assert!(!out.ok && out.content.contains("the user refused") && out.content.contains("add a new commit"), "{}", out.content);
        assert_eq!(head(&work, "HEAD"), published);
        let out = run_command(&ctx, &json!({"command": "git push --force-with-lease origin main"}), &cancel).await;
        assert!(!out.ok && out.content.contains("nothing was run"), "{}", out.content);
        assert_eq!(no.1.lock().unwrap().len(), 2);
        assert!(no.1.lock().unwrap()[1].contains("git push --force-with-lease origin main"));

        // Nobody to ask: refused too.
        ctx.asker = None;
        let out = run_command(&ctx, &json!({"command": "git push -f"}), &cancel).await;
        assert!(!out.ok && out.content.contains("nobody to ask"), "{}", out.content);

        // An ordinary push, and the amendment of a commit nobody has, ask nothing.
        let yes = Arc::new(Answers("Yes", Mutex::default()));
        ctx.asker = Some(yes.clone());
        std::fs::write(work.join("b.txt"), "two\n").unwrap();
        let commit = "git add -A && git -c user.name=t -c user.email=t@example.org commit -qm two";
        let out = run_command(&ctx, &json!({"command": format!("{commit} && {amend} && git push -q origin main")}), &cancel).await;
        assert!(out.ok, "{}", out.content);
        assert!(yes.1.lock().unwrap().is_empty());

        // Agreed: the commands run.
        assert!(run_command(&ctx, &json!({"command": amend}), &cancel).await.ok);
        let out = run_command(&ctx, &json!({"command": "git push -q --force-with-lease origin main"}), &cancel).await;
        assert!(out.ok, "{}", out.content);
        assert_eq!(yes.1.lock().unwrap().len(), 2);
        assert_eq!(head(&work, "HEAD"), head(&work, "origin/main"));
        assert_ne!(head(&work, "HEAD"), published);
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
