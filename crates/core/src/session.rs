//! A session: its journal, its conversation with the model, its queue of
//! messages waiting for the work to start.

use crate::agent::{run_turn, Compaction, Sink, Turn};
use crate::chain::{run_chain, Chain};
use crate::catalog;
use crate::config::{Config, Paths, RoleOverrides, Roles};
use crate::journal::{now_ms, Journal};
use crate::prompt::system_prompt;
use crate::protocol::{EndReason, Event, EventKind, Joined, Mode, RoleUsage, ServerMessage, SessionInfo, Upload, Usage, Watch};
use crate::provider::{media_type_of, Attachment, Message, Providers};
use crate::skills;
use crate::tools::{Access, Asker, Tell, ToolContext, WakeRequest, Waker};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use tokio::sync::oneshot;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// What every session shares with the service.
pub struct Shared {
    pub paths: Paths,
    pub config: RwLock<Config>,
    pub providers: RwLock<Providers>,
    /// What the sessions have to tell whoever was not looking.
    pub news: crate::news::News,
    /// The connectors: MCP servers whose tools the lead is offered.
    pub mcp: Arc<crate::mcp::Hub>,
}

pub struct Session {
    pub id: String,
    dir: PathBuf,
    shared: Arc<Shared>,
    inner: Mutex<Inner>,
    live: broadcast::Sender<ServerMessage>,
    /// Raised while the session is in plan mode: see `ToolContext::frozen`.
    frozen: Arc<std::sync::atomic::AtomicBool>,
}

/// A message waiting for the work to start.
struct Waiting {
    id: u64,
    text: String,
    attachments: Vec<Attachment>,
}

struct Inner {
    journal: Journal,
    history: Vec<Message>,
    queue: Vec<Waiting>,
    next_id: u64,
    mode: Mode,
    cwd: PathBuf,
    title: String,
    running: Option<CancellationToken>,
    /// A start was asked while a turn was running: start again when it ends.
    go_again: bool,
    /// While a turn of the team or of a single model runs: how a message
    /// of the user reaches it without waiting for its end.
    mail: Option<Arc<crate::agent::Mail>>,
    /// What answering such messages cost, added to the turn when it ends.
    asides: Vec<RoleUsage>,
    /// Questions put to the screens and not answered yet.
    /// The questions waiting for an answer; the flag marks an authorization, answered by yes or no.
    questions: HashMap<u64, (oneshot::Sender<Reply>, bool)>,
    next_question: u64,
    /// Size of the conversation at the end of the last turn, as the provider counted it.
    context_tokens: u64,
    /// The models chosen for this session, over those of its project and the general ones.
    roles: RoleOverrides,
    /// The wake-ups the session armed for itself.
    watches: Vec<Watch>,
    next_watch: u64,
    /// The watches whose command is being run right now.
    looking: HashSet<u64>,
    /// What `/test` found since the model last spoke: told to it with the
    /// next message, so that it knows without having run anything.
    tested: Option<String>,
    /// In a turn a watch started: when the wait it carries on began.
    woken_since: Option<u64>,
    /// The turn under way armed a watch: its end is a wait, not an answer.
    armed: bool,
}

/// A watch that starts a turn, with what its command printed.
struct Wake {
    watch: Watch,
    output: Option<String>,
}

/// The seconds before the next look of a wait that has lasted `waited`
/// seconds: what the model asked, or more when the wait is long and looks
/// are spaced out.
pub fn paced(asked: u64, waited: u64, slow_down: bool) -> u64 {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 3600;
    let least = match waited {
        _ if !slow_down => 0,
        w if w >= 7 * 24 * HOUR => 12 * HOUR,
        w if w >= 24 * HOUR => HOUR,
        w if w >= 6 * HOUR => 15 * MINUTE,
        w if w >= HOUR => 5 * MINUTE,
        w if w >= 30 * MINUTE => 2 * MINUTE,
        _ => 0,
    };
    asked.max(least).max(1)
}

/// What a screen answered to a question.
enum Reply {
    Allow(bool),
    Text(String),
}

fn title_of(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut title: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        title.push('…');
    }
    title
}

/// Where the file joined to a message is kept: the place is derived from the
/// message, so that a restart finds it again.
fn attachment_path(dir: &Path, message: u64, index: usize, name: &str) -> PathBuf {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    dir.join("attachments").join(format!("{message}-{index}-{safe}"))
}

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("git").args(args).current_dir(cwd).stdin(std::process::Stdio::null()).output().context("git is not available")?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

impl Session {
    fn build(shared: Arc<Shared>, id: String, dir: PathBuf, inner: Inner) -> Arc<Self> {
        let frozen = Arc::new(std::sync::atomic::AtomicBool::new(inner.mode == Mode::Plan));
        Arc::new(Self { id, dir, shared, inner: Mutex::new(inner), live: broadcast::channel(1024).0, frozen })
    }

    pub fn create(shared: Arc<Shared>, id: String, cwd: PathBuf, mode: Mode) -> Result<Arc<Self>> {
        let dir = shared.paths.sessions_dir().join(&id);
        std::fs::create_dir_all(&dir)?;
        let mut journal = Journal::open(&dir.join("journal.jsonl"))?;
        journal.append(EventKind::SessionCreated { cwd: cwd.clone(), title: String::new() })?;
        if mode != Mode::Auto {
            journal.append(EventKind::ModeChanged { mode })?;
        }
        let inner = Inner { journal, history: Vec::new(), queue: Vec::new(), next_id: 1, mode, cwd, title: String::new(), running: None, go_again: false, mail: None, asides: Vec::new(), questions: HashMap::new(), next_question: 1, context_tokens: 0, roles: RoleOverrides::default(), watches: Vec::new(), next_watch: 1, looking: HashSet::new(), woken_since: None, armed: false, tested: None };
        Ok(Self::build(shared, id, dir, inner))
    }

    /// Rebuilds a session from its journal after a restart of the service.
    pub fn restore(shared: Arc<Shared>, dir: &Path) -> Result<Arc<Self>> {
        let id = dir.file_name().and_then(|n| n.to_str()).context("session folder without a name")?.to_string();
        let mut journal = Journal::open(&dir.join("journal.jsonl"))?;
        let (mut cwd, mut title, mut mode) = (PathBuf::new(), String::new(), Mode::Auto);
        let mut queue: Vec<Waiting> = Vec::new();
        let (mut next_id, mut next_question, mut next_watch, mut open_turn) = (1, 1, 1, false);
        for event in journal.events() {
            match &event.kind {
                EventKind::SessionCreated { cwd: c, title: t } => {
                    cwd = c.clone();
                    title = t.clone();
                }
                EventKind::TitleChanged { title: t } => title = t.clone(),
                EventKind::ModeChanged { mode: m } => mode = *m,
                EventKind::FolderChanged { cwd: c } => cwd = c.clone(),
                EventKind::Queued { id, text, attachments } => {
                    let attachments = attachments
                        .iter()
                        .enumerate()
                        .map(|(index, joined)| Attachment { name: joined.name.clone(), media_type: joined.media_type.clone(), path: attachment_path(dir, *id, index, &joined.name) })
                        .collect();
                    queue.push(Waiting { id: *id, text: text.clone(), attachments });
                    next_id = next_id.max(id + 1);
                }
                EventKind::Unqueued { id } => queue.retain(|w| w.id != *id),
                EventKind::TurnStarted { messages, .. } => {
                    queue.retain(|w| !messages.contains(&w.id));
                    open_turn = true;
                }
                EventKind::TurnEnded { .. } => open_turn = false,
                EventKind::Question { id, .. } => next_question = next_question.max(id + 1),
                EventKind::Watching { watch } => next_watch = next_watch.max(watch.number + 1),
                _ => {}
            }
        }
        anyhow::ensure!(!cwd.as_os_str().is_empty(), "journal without a session start");
        if open_turn {
            journal.append(EventKind::Error { message: "the service stopped during this turn".into() })?;
            journal.append(EventKind::TurnEnded { reason: EndReason::Error, usage: Usage::default(), cost_usd: None, by_role: Vec::new() })?;
        }
        let mut history: Vec<Message> = match std::fs::read_to_string(dir.join("history.json")) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                tracing::error!("session {id}: its conversation cannot be read and starts empty: {error}");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        // The conversation was kept up to the last finished step of the turn
        // that was cut: it is closed by a word of the assistant, so that the
        // next message of the user follows an answer, as providers expect.
        if open_turn && matches!(history.last(), Some(Message::User { .. } | Message::Tool { .. })) {
            history.push(Message::Assistant { content: "[The service stopped while I was working on this. What appears above was done; what was still to do was not. I will check where things stand before going on.]".into(), tool_calls: Vec::new(), raw: None });
        }
        let roles = std::fs::read_to_string(dir.join("roles.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        // The watches armed before the service stopped go on: one whose time
        // has passed meanwhile fires at once.
        let watches: Vec<Watch> = std::fs::read_to_string(dir.join("watches.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let inner = Inner { journal, history, queue, next_id, mode, cwd, title, running: None, go_again: false, mail: None, asides: Vec::new(), questions: HashMap::new(), next_question, context_tokens: 0, roles, watches, next_watch, looking: HashSet::new(), woken_since: None, armed: false, tested: None };
        Ok(Self::build(shared, id, dir.to_path_buf(), inner))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn cwd(&self) -> PathBuf {
        self.inner.lock().unwrap().cwd.clone()
    }

    /// The folder the session started in: its project, even after the
    /// session moved into a worktree of its own.
    pub fn origin(&self) -> PathBuf {
        let inner = self.inner.lock().unwrap();
        let started = inner.journal.events().iter().find_map(|event| match &event.kind {
            EventKind::SessionCreated { cwd, .. } => Some(cwd.clone()),
            _ => None,
        });
        started.unwrap_or_else(|| inner.cwd.clone())
    }

    pub fn info(&self) -> SessionInfo {
        let inner = self.inner.lock().unwrap();
        SessionInfo {
            id: self.id.clone(),
            title: inner.title.clone(),
            cwd: inner.cwd.clone(),
            mode: inner.mode,
            working: inner.running.is_some(),
            asking: !inner.questions.is_empty(),
            queued: inner.queue.len(),
            watching: inner.watches.len(),
            last_seq: inner.journal.last_seq(),
            updated: inner.journal.events().last().map(|e| e.time).unwrap_or_else(now_ms),
        }
    }

    fn emit_locked(&self, inner: &mut Inner, kind: EventKind) {
        match inner.journal.append(kind) {
            Ok(event) => {
                let _ = self.live.send(ServerMessage::Event { session: self.id.clone(), event });
            }
            Err(error) => tracing::error!("session {}: cannot write the journal: {error}", self.id),
        }
    }

    pub(crate) fn emit(&self, kind: EventKind) {
        let mut inner = self.inner.lock().unwrap();
        self.emit_locked(&mut inner, kind);
    }

    /// The journal after `after_seq`, and a receiver for what follows. Taken
    /// under one lock, so that no event falls between the two.
    pub fn follow(&self, after_seq: u64) -> (Vec<Event>, broadcast::Receiver<ServerMessage>) {
        let inner = self.inner.lock().unwrap();
        (inner.journal.since(after_seq), self.live.subscribe())
    }

    pub fn since(&self, seq: u64) -> Vec<Event> {
        self.inner.lock().unwrap().journal.since(seq)
    }

    /// Queues a message, with the files joined to it. `go` starts the work at once.
    pub fn send(self: &Arc<Self>, text: String, uploads: Vec<Upload>, go: bool) -> Result<u64> {
        use base64::Engine;
        let id = {
            let mut inner = self.inner.lock().unwrap();
            let id = inner.next_id;
            let mut attachments = Vec::new();
            let mut joined = Vec::new();
            for (index, upload) in uploads.iter().enumerate() {
                let bytes = base64::engine::general_purpose::STANDARD.decode(upload.data.trim()).with_context(|| format!("{}: the file did not arrive whole", upload.name))?;
                let path = attachment_path(&self.dir, id, index, &upload.name);
                std::fs::create_dir_all(path.parent().context("no folder for attachments")?)?;
                std::fs::write(&path, &bytes)?;
                let media_type = upload.media_type.clone().unwrap_or_else(|| media_type_of(&upload.name).to_string());
                joined.push(Joined { name: upload.name.clone(), media_type: media_type.clone(), size: bytes.len() as u64 });
                attachments.push(Attachment { name: upload.name.clone(), media_type, path });
            }
            inner.next_id += 1;
            // While the team works, a message does not wait for the end of
            // the turn: it goes to the model that talks to the user.
            if let (true, true, Some(mail)) = (go && attachments.is_empty(), inner.running.is_some(), inner.mail.clone()) {
                self.emit_locked(&mut inner, EventKind::Interjected { id, text: text.clone() });
                let delegating = mail.delegation.lock().unwrap().is_some();
                drop(inner);
                if delegating {
                    // The lead waits for its developers: a stand-in reads the message.
                    let session = self.clone();
                    tokio::spawn(async move { session.aside(id, text, mail).await });
                } else {
                    mail.lead.lock().unwrap().push(text);
                }
                return Ok(id);
            }
            if inner.title.is_empty() {
                inner.title = title_of(&text);
                let title = inner.title.clone();
                self.emit_locked(&mut inner, EventKind::TitleChanged { title });
            }
            inner.queue.push(Waiting { id, text: text.clone(), attachments });
            self.emit_locked(&mut inner, EventKind::Queued { id, text, attachments: joined });
            id
        };
        if go {
            self.go();
        }
        Ok(id)
    }

    pub fn unqueue(&self, id: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.queue.len();
        inner.queue.retain(|w| w.id != id);
        if inner.queue.len() == before {
            return false;
        }
        self.emit_locked(&mut inner, EventKind::Unqueued { id });
        true
    }

    pub fn set_mode(&self, mode: Mode) {
        let mut inner = self.inner.lock().unwrap();
        if inner.mode != mode {
            inner.mode = mode;
            // A turn under way stops writing the moment plan mode is chosen,
            // and may write again if automatic comes back before it ends.
            self.frozen.store(mode == Mode::Plan, std::sync::atomic::Ordering::SeqCst);
            self.emit_locked(&mut inner, EventKind::ModeChanged { mode });
        }
    }

    /// Moves the session to another folder, between two turns.
    pub fn set_folder(&self, cwd: PathBuf) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        anyhow::ensure!(inner.running.is_none(), "busy: wait for the work in progress to end");
        if inner.cwd != cwd {
            inner.cwd = cwd.clone();
            self.emit_locked(&mut inner, EventKind::FolderChanged { cwd });
        }
        Ok(())
    }

    /// Stops the running turn. Returns false when nothing was running.
    pub fn stop(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.go_again = false;
        // A question nobody will answer any more counts as a refusal.
        self.withdraw_questions(&mut inner);
        match &inner.running {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Drops the questions nobody will answer, and tells the screens: an
    /// answer with neither yes, no nor text means the question is withdrawn.
    fn withdraw_questions(&self, inner: &mut Inner) {
        let mut dropped: Vec<u64> = inner.questions.drain().map(|(id, _)| id).collect();
        dropped.sort_unstable();
        for id in dropped {
            self.emit_locked(inner, EventKind::Answered { id, allow: None, text: None });
        }
    }

    /// The answer of a screen to a question; the first one wins. Returns false
    /// when the question is not waiting any more, or the answer has the wrong shape.
    pub fn answer(&self, question: u64, allow: Option<bool>, text: Option<String>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let reply = match (allow, text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())) {
            (_, Some(text)) => Reply::Text(text),
            (Some(allow), None) => Reply::Allow(allow),
            (None, None) => return false,
        };
        // An authorization is answered by yes or no: a text leaves it waiting.
        if matches!((inner.questions.get(&question), &reply), (Some((_, true)), Reply::Text(_))) {
            return false;
        }
        let Some((waiting, _)) = inner.questions.remove(&question) else {
            return false;
        };
        let (allow, text) = match &reply {
            Reply::Allow(allow) => (Some(*allow), None),
            Reply::Text(text) => (None, Some(text.clone())),
        };
        self.emit_locked(&mut inner, EventKind::Answered { id: question, allow, text });
        let _ = waiting.send(reply);
        true
    }

    /// Puts a question to the screens and returns what will carry the answer.
    fn question(&self, text: String, path: Option<PathBuf>, options: Vec<String>) -> oneshot::Receiver<Reply> {
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next_question;
        inner.next_question += 1;
        let (answer, waiting) = oneshot::channel();
        inner.questions.insert(id, (answer, path.is_some()));
        self.shared.news.publish(&self.id, &inner.title, "asking", &text);
        self.emit_locked(&mut inner, EventKind::Question { id, text, path, options });
        waiting
    }

    fn save_watches(&self, inner: &Inner) {
        let saved = serde_json::to_vec(&inner.watches).map_err(anyhow::Error::from).and_then(|text| crate::config::write_whole(&self.dir.join("watches.json"), &text, true));
        if let Err(error) = saved {
            tracing::error!("session {}: cannot save its watches: {error:#}", self.id);
        }
    }

    /// The wake-ups this session waits for.
    pub fn watches(&self) -> Vec<Watch> {
        self.inner.lock().unwrap().watches.clone()
    }

    /// Arms a wake-up. Returns its number and the seconds before its first look.
    fn arm(&self, request: WakeRequest) -> (u64, u64) {
        let slow_down = self.shared.config.read().unwrap().watch.slow_down;
        let mut inner = self.inner.lock().unwrap();
        let now = now_ms();
        // Armed again by the turn a watch started, the wait goes on: it
        // keeps its beginning, and so the pace it had come down to.
        let since = inner.woken_since.unwrap_or(now);
        let seconds = paced(request.every, now.saturating_sub(since) / 1000, slow_down);
        let number = inner.next_watch;
        inner.next_watch += 1;
        let watch = Watch { number, reason: request.reason, command: request.command, every: request.every, since, due: now + seconds * 1000, looks: 0, last: None };
        inner.watches.push(watch.clone());
        inner.armed = true;
        self.save_watches(&inner);
        self.emit_locked(&mut inner, EventKind::Watching { watch });
        (number, seconds)
    }

    /// Gives up a watch. Returns false when there is none with this number.
    pub fn unwatch(&self, number: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.watches.len();
        inner.watches.retain(|w| w.number != number);
        if inner.watches.len() == before {
            return false;
        }
        self.save_watches(&inner);
        self.emit_locked(&mut inner, EventKind::Unwatched { number });
        true
    }

    /// Called by the service every second: looks whether a watch is due. A
    /// session at work is left alone; its watches wait for the turn to end.
    pub(crate) fn tick(self: &Arc<Self>) {
        let now = now_ms();
        let due = {
            let mut inner = self.inner.lock().unwrap();
            if inner.running.is_some() {
                return;
            }
            let Some(watch) = inner.watches.iter().find(|w| w.due <= now && !inner.looking.contains(&w.number)).cloned() else {
                return;
            };
            if watch.command.is_some() {
                inner.looking.insert(watch.number);
            }
            watch
        };
        let Some(command) = due.command.clone() else {
            self.wake(Wake { watch: due, output: None });
            return;
        };
        // The command that tells when it is time is run without any model.
        let session = self.clone();
        tokio::spawn(async move {
            let tools = {
                let config = session.shared.config.read().unwrap();
                ToolContext { sandbox: session.sandbox(&config), ..ToolContext::new(session.cwd(), config.allowed_roots(), Access::ReadAndRun) }
            };
            let arguments = json!({"command": command, "timeout_seconds": 300}).to_string();
            let output = crate::tools::run(&tools, "run_command", &arguments, &CancellationToken::new()).await;
            session.looked(due.number, output);
        });
    }

    /// What the command of a watch showed: time to wake the session, or wait on.
    fn looked(self: &Arc<Self>, number: u64, output: crate::tools::ToolOutput) {
        let slow_down = self.shared.config.read().unwrap().watch.slow_down;
        let woken = {
            let mut inner = self.inner.lock().unwrap();
            inner.looking.remove(&number);
            // Given up while its command was running.
            let Some(watch) = inner.watches.iter_mut().find(|w| w.number == number) else {
                return;
            };
            let now = now_ms();
            watch.looks += 1;
            watch.last = Some(output.summary.clone());
            watch.due = now + paced(watch.every, now.saturating_sub(watch.since) / 1000, slow_down) * 1000;
            let woken = output.ok.then(|| watch.clone());
            self.save_watches(&inner);
            woken
        };
        if let Some(watch) = woken {
            self.wake(Wake { watch, output: Some(output.content) });
        }
    }

    /// Starts the turn of a watch. When it cannot start (the user took the
    /// session meanwhile, its model is not reachable), the watch stays and
    /// looks again later.
    fn wake(self: &Arc<Self>, wake: Wake) {
        let number = wake.watch.number;
        if !self.start(Some(wake)) {
            let mut inner = self.inner.lock().unwrap();
            if let Some(watch) = inner.watches.iter_mut().find(|w| w.number == number) {
                watch.due = watch.due.max(now_ms() + 60_000);
                self.save_watches(&inner);
            }
        }
    }

    /// A file joined to a message, as it was received; an image may be asked
    /// smaller, and then comes as a JPEG.
    pub fn attachment(&self, message: u64, index: u32, max_side: Option<u32>) -> Result<Value> {
        use base64::Engine;
        let prefix = format!("{message}-{index}-");
        let found = std::fs::read_dir(self.dir.join("attachments"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .context("unknown_attachment: no such file in this session")?;
        let name = found.file_name().to_string_lossy()[prefix.len()..].to_string();
        let mut media_type = media_type_of(&name).to_string();
        let mut bytes = std::fs::read(found.path())?;
        if let (Some(side), true) = (max_side.filter(|side| *side > 0), media_type.starts_with("image/")) {
            // An image that cannot be read is sent as it is.
            if let Ok(picture) = image::load_from_memory(&bytes) {
                if picture.width() > side || picture.height() > side {
                    let mut small = std::io::Cursor::new(Vec::new());
                    if image::DynamicImage::ImageRgb8(picture.thumbnail(side, side).to_rgb8()).write_to(&mut small, image::ImageFormat::Jpeg).is_ok() {
                        bytes = small.into_inner();
                        media_type = "image/jpeg".into();
                    }
                }
            }
        }
        Ok(json!({"name": name, "media_type": media_type, "data": base64::engine::general_purpose::STANDARD.encode(bytes)}))
    }

    /// The changes of the session's folder: a summary and the diff against the last commit.
    pub fn diff(&self) -> Result<Value> {
        let cwd = self.cwd();
        let status = git(&cwd, &["status", "--short"])?;
        let diff = git(&cwd, &["diff", "HEAD"]).or_else(|_| git(&cwd, &["diff"]))?;
        Ok(json!({"status": status, "diff": crate::tools::clip(&diff)}))
    }

    /// Writes the conversation whole, beside the journal.
    fn save_history(&self, history: &[Message]) {
        let saved = serde_json::to_vec(history).map_err(anyhow::Error::from).and_then(|text| crate::config::write_whole(&self.dir.join("history.json"), &text, true));
        if let Err(error) = saved {
            tracing::error!("session {}: cannot save the conversation: {error:#}", self.id);
        }
    }

    /// How commands are confined, when the configuration asks for it.
    fn sandbox(&self, config: &crate::config::Config) -> Option<crate::tools::Sandbox> {
        (config.commands.isolation == "landlock").then(|| {
            let home = dirs::home_dir().unwrap_or_default();
            let mut writable: Vec<PathBuf> = config
                .commands
                .writable
                .iter()
                .map(|w| match w.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None => PathBuf::from(w),
                })
                .collect();
            writable.extend([PathBuf::from("/tmp"), PathBuf::from("/dev"), self.shared.paths.worktrees_dir().join(&self.id)]);
            crate::tools::Sandbox { program: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("serge-code")), writable }
        })
    }

    /// Moves the session into a Git worktree of its own, on its own branch,
    /// so that several sessions can work on one repository without touching
    /// each other's files. Uncommitted changes stay where they are.
    pub fn worktree(&self) -> Result<PathBuf> {
        let mut inner = self.inner.lock().unwrap();
        anyhow::ensure!(inner.running.is_none(), "busy: wait for the work in progress to end");
        let top = PathBuf::from(git(&inner.cwd, &["rev-parse", "--show-toplevel"]).context("this folder is not in a Git repository")?.trim());
        let inside = inner.cwd.strip_prefix(&top).unwrap_or(Path::new("")).to_path_buf();
        let target = self.shared.paths.worktrees_dir().join(&self.id);
        anyhow::ensure!(!target.exists(), "this session already has its worktree");
        std::fs::create_dir_all(self.shared.paths.worktrees_dir())?;
        let branch = format!("serge-code/{}", self.id);
        git(&top, &["worktree", "add", "-b", &branch, &target.to_string_lossy(), "HEAD"])?;
        let cwd = target.join(inside).canonicalize()?;
        inner.cwd = cwd.clone();
        self.emit_locked(&mut inner, EventKind::FolderChanged { cwd: cwd.clone() });
        Ok(cwd)
    }

    /// Changes the model or the effort of a role for this session only.
    pub fn set_role(&self, role: &str, model: Option<String>, effort: Option<String>, mode: Option<String>) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let slot = inner.roles.slot(role).with_context(|| format!("unknown_role: {role}"))?;
        crate::config::set_role(slot.get_or_insert_with(Default::default), role, model, effort, mode);
        crate::config::write_whole(&self.dir.join("roles.json"), serde_json::to_string(&inner.roles)?.as_bytes(), true)?;
        Ok(())
    }

    /// The roles this session works with, and for each the level that
    /// decides it: "session", "project" or "global".
    pub fn roles(&self, general: &Roles) -> (Roles, Value) {
        let inner = self.inner.lock().unwrap();
        let project = crate::project::Project::load(&inner.cwd).roles;
        let mut roles = general.clone();
        project.apply(&mut roles);
        inner.roles.apply(&mut roles);
        let origin: serde_json::Map<String, Value> = ["solo", "lead", "developer", "reviewer", "integrator", "summary"]
            .iter()
            .map(|role| {
                let level = if inner.roles.has(role) {
                    "session"
                } else if project.has(role) {
                    "project"
                } else {
                    "global"
                };
                (role.to_string(), json!(level))
            })
            .collect();
        (roles, Value::Object(origin))
    }

    /// What keeps the versions of this session's screenshots.
    fn watch(self: &Arc<Self>) -> crate::captures::Watch {
        let session = self.clone();
        crate::captures::Watch::new(self.dir.clone(), self.shared.paths.previews_dir(), Arc::new(move |kind| session.emit(kind)))
    }

    /// Takes screenshots of the project's pages now, as the next version of
    /// the session on the follow-up site.
    pub async fn capture(self: &Arc<Self>) -> Result<Value> {
        let cwd = self.cwd();
        let preview = crate::preview::of(&self.shared.paths.previews_dir(), &cwd).context("no_preview: Serge Code does not know how to show this project. Ask the model to set it: it only has to be said once.")?;
        let tools = {
            let config = self.shared.config.read().unwrap();
            ToolContext { sandbox: self.sandbox(&config), ..ToolContext::new(cwd.clone(), config.allowed_roots(), Access::Full) }
        };
        let taken = crate::captures::record(&tools, &preview, &self.dir, None, &CancellationToken::new()).await?;
        let path = format!("/s/{}#v{}", self.id, taken.version);
        if taken.new {
            self.emit(EventKind::Captures { path: path.clone(), pages: taken.shots, version: taken.version });
        } else {
            self.emit(EventKind::Notice { text: format!("the pages look exactly as in version {}: no new version", taken.version) });
        }
        Ok(json!({"path": path, "pages": taken.shots, "version": taken.version, "new": taken.new}))
    }

    /// `/test`: runs the tests the project lists, one command after the
    /// other, without any model: it costs nothing, and the count of tests
    /// shows as it comes. A project that lists none has a model find them.
    pub fn test(self: &Arc<Self>) -> Result<Value> {
        let commands = crate::project::Project::load(&self.cwd()).tests.commands;
        if commands.is_empty() {
            let asked = "/test was asked, and this project does not say yet how it is tested. Find every command that checks it (formatter, linter, static analysis, unit tests, end-to-end tests), from its own files (Cargo.toml, package.json, composer.json, Makefile, the CI configuration). Try each one once. Then write them, in the order they should run, in .serge-code/project.toml, as:\n\n[tests]\ncommands = [\"first command\", \"second command\"]\n\nEach command runs with bash from the project's folder: put in it whatever it needs (a `cd`, a PATH), and no pipe that would hold its output back. Keep the other sections of that file as they are. Then tell the user what /test will run from now on, and what each command showed.";
            self.send(asked.into(), Vec::new(), true)?;
            return Ok(json!({"asked": true, "started": true}));
        }
        let (tools, cancel) = {
            let mut inner = self.inner.lock().unwrap();
            anyhow::ensure!(inner.running.is_none(), "busy: wait for the work in progress to end");
            let mut config = self.shared.config.read().unwrap().clone();
            crate::project::Project::load(&inner.cwd).roles.apply(&mut config.roles);
            inner.roles.apply(&mut config.roles);
            let model = if config.chain.team { config.roles.lead.model.clone() } else { config.roles.solo_role().model };
            let tools = ToolContext {
                sandbox: self.sandbox(&config),
                tell: Some(self.teller()),
                ..ToolContext::new(inner.cwd.clone(), config.allowed_roots(), Access::ReadAndRun)
            };
            let mode = inner.mode;
            self.emit_locked(&mut inner, EventKind::TurnStarted { messages: Vec::new(), model, mode });
            let cancel = CancellationToken::new();
            inner.running = Some(cancel.clone());
            (tools, cancel)
        };
        let reply = json!({"started": true, "commands": commands});
        let session = self.clone();
        let work = tokio::spawn(async move {
            let mut told = String::from("[Since your last answer the user ran the tests of the project with /test. What they showed:");
            let (mut passed, mut run) = (0, 0);
            for command in &commands {
                if cancel.is_cancelled() {
                    break;
                }
                let arguments = json!({"command": command, "timeout_seconds": 3600}).to_string();
                let output = crate::tools::run(&tools, "run_command", &arguments, &cancel).await;
                session.emit(EventKind::Check { command: command.clone(), ok: output.ok, summary: output.summary.clone(), tests: output.tests.clone() });
                run += 1;
                passed += usize::from(output.ok);
                let count = output.tests.as_ref().map(|tests| format!(" ({})", crate::progress::brief(tests))).unwrap_or_default();
                if output.ok {
                    told.push_str(&format!("\n- $ {command} → passed{count}"));
                } else {
                    // The end of what a failed command printed: what is needed to fix it.
                    let tail: String = output.content.chars().rev().take(4000).collect::<Vec<_>>().into_iter().rev().collect();
                    told.push_str(&format!("\n- $ {command} → FAILED{count}:\n{tail}"));
                }
            }
            told.push(']');
            let stopped = cancel.is_cancelled();
            let french = crate::prompt::language() == Some("French");
            let text = match (french, stopped, passed == run) {
                (true, true, _) => format!("Tests arrêtés : {passed} commande(s) réussie(s) sur {run} lancée(s), {} prévue(s).", commands.len()),
                (false, true, _) => format!("Tests stopped: {passed} of the {run} commands run passed, out of {} planned.", commands.len()),
                (true, false, true) => format!("Tests : les {run} commandes passent."),
                (false, false, true) => format!("Tests: all {run} commands pass."),
                (true, false, false) => format!("Tests : {} commande(s) en échec sur {run}.", run - passed),
                (false, false, false) => format!("Tests: {} of {run} commands failed.", run - passed),
            };
            session.emit(EventKind::AssistantText { text });
            session.inner.lock().unwrap().tested = Some(told);
            session.finish(None, if stopped { EndReason::Stopped } else { EndReason::Done }, Vec::new());
        });
        let session = self.clone();
        tokio::spawn(async move {
            if work.await.is_err() {
                session.emit(EventKind::Error { message: "the tests broke down on an internal error".into() });
                session.finish(None, EndReason::Error, Vec::new());
            }
        });
        Ok(reply)
    }

    /// Where the progress of a running command goes: the screens of the session.
    fn teller(&self) -> Tell {
        let (live, id) = (self.live.clone(), self.id.clone());
        Tell(Arc::new(move |command, tests, seconds| {
            let _ = live.send(ServerMessage::Progress { session: id.clone(), command: command.to_string(), tests: tests.clone(), seconds });
        }))
    }

    /// Starts a reporter on the last `exchanges` exchanges of the session (1
    /// when absent, 0 for all): a model that took no part in the work reads
    /// their record and tells who did what. It runs like a turn, can be
    /// stopped like one, and its text is no part of the conversation.
    pub fn report(self: &Arc<Self>, exchanges: Option<u32>, question: Option<String>) -> Result<Value> {
        let (turn, input, reference, held) = {
            let mut inner = self.inner.lock().unwrap();
            anyhow::ensure!(inner.running.is_none(), "busy: wait for the work in progress to end");
            let mut config = self.shared.config.read().unwrap().clone();
            crate::project::Project::load(&inner.cwd).roles.apply(&mut config.roles);
            inner.roles.apply(&mut config.roles);
            // The one who reports is the main model of the session: the lead of the team, or the model that works alone.
            let role = if config.chain.team { config.roles.lead.clone() } else { config.roles.solo_role() };
            let (provider, model) = self.shared.providers.read().unwrap().resolve(&role.model)?;
            // The record may take half of what the model reads at once: the rest is for its own work.
            let budget = (catalog::context(&role.model) as usize).saturating_mul(3) / 2;
            let (record, held) = crate::report::record(inner.journal.events(), &inner.history, exchanges.unwrap_or(1), budget).context("nothing_to_report: this session has no finished exchange yet")?;
            let mut input = format!("The record of the last {held} exchange(s) of the session, out of {}:\n\n{record}", crate::report::count(inner.journal.events()));
            if let Some(question) = question.map(|q| q.trim().to_string()).filter(|q| !q.is_empty()) {
                input.push_str(&format!("\n\nWhat the user wants to understand in particular:\n{question}"));
            }
            let tools = ToolContext {
                denied: vec![self.shared.paths.config_dir.canonicalize().unwrap_or_else(|_| self.shared.paths.config_dir.clone())],
                readable: vec![self.dir.join("captures")],
                sees: catalog::lookup(&role.model).map(|m| m.images).unwrap_or(true),
                sandbox: self.sandbox(&config),
                ..ToolContext::new(inner.cwd.clone(), config.allowed_roots(), Access::Read)
            };
            let effort = role.effort.as_deref().map(|e| catalog::fit_effort(&role.model, e));
            let mode = inner.mode;
            self.emit_locked(&mut inner, EventKind::TurnStarted { messages: Vec::new(), model: role.model.clone(), mode });
            self.emit_locked(&mut inner, EventKind::Stage { role: "reporter".into(), title: String::new(), model: role.model.clone(), effort: effort.clone(), at: Default::default() });
            let cancel = CancellationToken::new();
            inner.running = Some(cancel.clone());
            let turn = Turn { provider, model, bills: ("reporter", role.model.clone()), effort, tools, max_steps: config.chain.max_steps, cancel, compaction: None, start_tokens: 0, handoff_tools: Vec::new(), inbox: None };
            (turn, input, role.model, held)
        };
        let reply = json!({"started": true, "exchanges": held, "model": reference});
        let session = self.clone();
        let cwd = turn.tools.cwd.clone();
        let work = tokio::spawn(async move {
            let mut history = vec![Message::System { content: crate::prompt::reporter_prompt(&cwd) }, Message::user(input)];
            let sink = Reporter { session: &session, held: Mutex::new(None) };
            let outcome = run_turn(&turn, &mut history, &sink).await;
            // What the reporter wrote last is the report; a turn cut short leaves none.
            match (sink.held.lock().unwrap().take(), outcome.reason) {
                (Some(text), EndReason::Done) => session.emit(EventKind::Report { text, model: reference.clone(), exchanges: held }),
                (Some(text), _) => session.emit(EventKind::AgentText { role: "reporter".into(), text }),
                _ => {}
            }
            let cost_usd = catalog::cost_usd(&reference, &outcome.usage);
            session.finish(None, outcome.reason, vec![RoleUsage { role: "reporter".into(), model: reference, usage: outcome.usage, cost_usd }]);
        });
        let session = self.clone();
        tokio::spawn(async move {
            if work.await.is_err() {
                session.emit(EventKind::Error { message: "the report broke down on an internal error".into() });
                session.finish(None, EndReason::Error, Vec::new());
            }
        });
        Ok(reply)
    }

    /// The summarizer of conversations for a model: the `summary` role when it
    /// is set and usable, else the model itself.
    pub(crate) fn compaction(config: &Config, providers: &Providers, reference: &str) -> Option<Compaction> {
        let share = (catalog::context(reference) as f64 * config.context.compact_at) as u64;
        let limit = config.context.compact_at_tokens.map(|cap| cap.min(share)).unwrap_or(share);
        let summary = config.roles.summary.as_ref().map(|r| r.model.clone()).filter(|m| !m.is_empty() && providers.resolve(m).is_ok());
        let chosen = summary.unwrap_or_else(|| reference.to_string());
        let (provider, model) = providers.resolve(&chosen).ok()?;
        Some(Compaction { provider, model, reference: chosen, limit })
    }

    /// Starts the work on the queued messages. Returns false when there is
    /// nothing to start, or when a turn is already running: the queue then
    /// starts by itself when that turn ends.
    pub fn go(self: &Arc<Self>) -> bool {
        self.start(None)
    }

    /// Starts a turn: on the queued messages, or on a watch that is due (and
    /// then on whatever was queued too).
    fn start(self: &Arc<Self>, wake: Option<Wake>) -> bool {
        let (work, history) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.queue.is_empty() && wake.is_none() {
                return false;
            }
            if inner.running.is_some() {
                inner.go_again |= wake.is_none();
                return false;
            }
            let mut config = self.shared.config.read().unwrap().clone();
            // The models of the project, then those of the session, over the general ones.
            crate::project::Project::load(&inner.cwd).roles.apply(&mut config.roles);
            inner.roles.apply(&mut config.roles);
            let providers = self.shared.providers.read().unwrap().clone();
            let team = config.chain.team;
            let role = if team { config.roles.lead.clone() } else { config.roles.solo_role() };
            let (provider, model) = match providers.resolve(&role.model) {
                Ok(resolved) => resolved,
                Err(error) => {
                    self.emit_locked(&mut inner, EventKind::Error { message: format!("{error:#}") });
                    return false;
                }
            };
            // The folder may have been deleted or moved since the session began.
            if !inner.cwd.is_dir() {
                let message = format!("the folder of this session no longer exists: {}", inner.cwd.display());
                self.emit_locked(&mut inner, EventKind::Error { message });
                return false;
            }
            let mut roots = config.allowed_roots();
            // The worktree Serge Code made for this session is a place it may
            // work in; those of the other sessions are not.
            roots.extend(self.shared.paths.worktrees_dir().join(&self.id).canonicalize());
            let found = Arc::new(skills::discover(&inner.cwd, &self.shared.paths.config_dir, &self.shared.paths.data_dir));
            let mut readable: Vec<PathBuf> = found.iter().filter_map(|s| s.dir.clone()).collect();
            readable.extend(self.dir.join("attachments").canonicalize());
            readable.push(self.dir.join("captures"));
            // The scratch folder where the browser skill keeps its screenshots.
            readable.extend(dirs::cache_dir().map(|d| d.join("serge-code")));
            let tools = ToolContext {
                denied: vec![self.shared.paths.config_dir.canonicalize().unwrap_or_else(|_| self.shared.paths.config_dir.clone())],
                readable,
                skills: found.clone(),
                asker: Some(Arc::new(Screens(self.clone()))),
                waker: Some(Arc::new(Screens(self.clone()))),
                tell: Some(self.teller()),
                sees: catalog::lookup(&role.model).map(|m| m.images).unwrap_or(true),
                asks: true,
                sandbox: self.sandbox(&config),
                frozen: self.frozen.clone(),
                memory_dir: Some(self.shared.paths.config_dir.join("memory")),
                watch: Some(self.watch()),
                mcp: Some(self.shared.mcp.clone()),
                ..ToolContext::new(inner.cwd.clone(), roots.clone(), Access::of(inner.mode))
            };
            let queued: Vec<Waiting> = std::mem::take(&mut inner.queue);
            let messages: Vec<u64> = queued.iter().map(|w| w.id).collect();
            let mut attachments = Vec::new();
            // `/name …` starts a skill: its instructions go in front of the request.
            let mut texts = Vec::new();
            for waiting in queued {
                texts.push(skills::expand(&found, &waiting.text).unwrap_or(waiting.text));
                attachments.extend(waiting.attachments);
            }
            inner.armed = false;
            inner.woken_since = None;
            if let Some(Wake { watch, output }) = wake {
                // The watch has done its work: the turn it starts may arm another.
                inner.watches.retain(|w| w.number != watch.number);
                self.save_watches(&inner);
                inner.woken_since = Some(watch.since);
                let told = match (&watch.command, &output) {
                    (Some(command), Some(output)) => format!("The command `{command}` now succeeds. What it printed:\n{output}"),
                    _ => format!("The {} seconds you asked for have passed (the wait began {} seconds ago).", watch.every, now_ms().saturating_sub(watch.since) / 1000),
                };
                texts.push(format!(
                    "[Automatic wake-up: the user did not write this and may not be there. You set watch {} for this: {}\n{told}\nGo on with what you planned. If it is still too early, call watch again and end your turn in one line.]",
                    watch.number, watch.reason
                ));
                self.emit_locked(&mut inner, EventKind::Woke { number: watch.number, reason: watch.reason, output: output.map(|o| crate::tools::first_line(o.trim_start_matches("exit code 0").trim(), 300)).filter(|o| !o.is_empty()) });
            }
            if let Some(tested) = inner.tested.take() {
                texts.insert(0, tested);
            }
            inner.history.push(Message::User { content: texts.join("\n\n"), attachments });
            // Where the conversation stands is kept from the first moment: a
            // message sent while the team works is answered from it.
            self.save_history(&inner.history);
            let mail = Arc::new(crate::agent::Mail::default());
            inner.mail = Some(mail.clone());
            let mode = inner.mode;
            self.emit_locked(&mut inner, EventKind::TurnStarted { messages, model: role.model.clone(), mode });
            let cancel = CancellationToken::new();
            inner.running = Some(cancel.clone());
            inner.go_again = false;
            let work = if team {
                Work::Team(Box::new(Chain { mail: Some(mail.clone()), providers, config, tools, cancel, start_tokens: inner.context_tokens }))
            } else {
                let system = Message::System { content: system_prompt(&inner.cwd, &roots, inner.mode, &skills::listing(&found)) };
                match inner.history.first_mut() {
                    Some(first @ Message::System { .. }) => *first = system,
                    _ => inner.history.insert(0, system),
                }
                let effort = role.effort.as_deref().map(|e| catalog::fit_effort(&role.model, e));
                let compaction = Self::compaction(&config, &providers, &role.model);
                let turn = Turn { provider, model, bills: ("solo", role.model.clone()), effort, tools, max_steps: config.chain.max_steps, cancel, compaction, start_tokens: inner.context_tokens, handoff_tools: Vec::new(), inbox: Some(mail.lead.clone()) };
                Work::Solo(Box::new(turn), role.model)
            };
            (work, std::mem::take(&mut inner.history))
        };
        let session = self.clone();
        let turn = tokio::spawn(async move {
            let mut history = history;
            let (reason, roles, context_tokens) = match work {
                Work::Team(chain) => {
                    let outcome = run_chain(&chain, &mut history, &*session).await;
                    shots_at_the_end(&chain.tools, &chain.cancel).await;
                    (outcome.reason, outcome.roles, outcome.context_tokens)
                }
                Work::Solo(turn, model) => {
                    let outcome = run_turn(&turn, &mut history, &*session).await;
                    shots_at_the_end(&turn.tools, &turn.cancel).await;
                    let mut roles = vec![RoleUsage { role: "solo".into(), cost_usd: catalog::cost_usd(&model, &outcome.usage), model, usage: outcome.usage }];
                    if let (Some(compaction), true) = (&turn.compaction, outcome.summary_usage.requests > 0) {
                        let cost_usd = catalog::cost_usd(&compaction.reference, &outcome.summary_usage);
                        roles.push(RoleUsage { role: "summary".into(), model: compaction.reference.clone(), usage: outcome.summary_usage, cost_usd });
                    }
                    (outcome.reason, roles, outcome.context_tokens)
                }
            };
            session.inner.lock().unwrap().context_tokens = context_tokens;
            session.finish(Some(history), reason, roles);
        });
        // A turn that breaks down must not leave the session "working" for
        // ever with its conversation gone: it ends on an error, and the
        // conversation comes back as it was at its last finished step.
        let session = self.clone();
        tokio::spawn(async move {
            if turn.await.is_err() {
                let kept = std::fs::read_to_string(session.dir.join("history.json")).ok().and_then(|text| serde_json::from_str::<Vec<Message>>(&text).ok()).unwrap_or_default();
                session.emit(EventKind::Error { message: "the work broke down on an internal error; what was done up to its last step is kept".into() });
                session.finish(Some(kept), EndReason::Error, Vec::new());
            }
        });
        true
    }

    /// Ends a turn. `history` is the conversation the turn leaves; a report
    /// leaves none, the conversation is not its own.
    fn finish(self: &Arc<Self>, history: Option<Vec<Message>>, reason: EndReason, by_role: Vec<RoleUsage>) {
        let again = {
            let mut inner = self.inner.lock().unwrap();
            if let Some(history) = history {
                inner.history = history;
                self.save_history(&inner.history);
            }
            inner.running = None;
            self.withdraw_questions(&mut inner);
            // What the user wrote too late for this turn to read starts the next one.
            if let Some(mail) = inner.mail.take() {
                let unread: Vec<String> = std::mem::take(&mut *mail.lead.lock().unwrap());
                for text in unread {
                    let id = inner.next_id;
                    inner.next_id += 1;
                    inner.queue.push(Waiting { id, text: text.clone(), attachments: Vec::new() });
                    self.emit_locked(&mut inner, EventKind::Queued { id, text, attachments: Vec::new() });
                    inner.go_again = true;
                }
            }
            // What answering the user during the work cost is part of the turn.
            let mut by_role = by_role;
            for aside in std::mem::take(&mut inner.asides) {
                match by_role.iter_mut().find(|role| role.role == aside.role && role.model == aside.model) {
                    Some(role) => {
                        role.usage.add(&aside.usage);
                        role.cost_usd = match (role.cost_usd, aside.cost_usd) {
                            (Some(a), Some(b)) => Some(a + b),
                            _ => None,
                        };
                    }
                    None => by_role.push(aside),
                }
            }
            let mut usage = Usage::default();
            let mut cost_usd = Some(0.0);
            for role in &by_role {
                usage.add(&role.usage);
                // One unknown price makes the total unknown, not smaller.
                cost_usd = match (cost_usd, role.cost_usd) {
                    (Some(total), Some(cost)) => Some(total + cost),
                    (total, None) if role.usage.requests == 0 => total,
                    _ => None,
                };
            }
            self.emit_locked(&mut inner, EventKind::TurnEnded { reason, usage, cost_usd, by_role });
            // Whoever was not looking is told: the answer, or what went wrong.
            // A turn the user stopped, or one that ends on a wait, tells nothing.
            let turn = inner.journal.events().iter().rev().skip(1).take_while(|event| !matches!(event.kind, EventKind::TurnStarted { .. }));
            let told = match reason {
                EndReason::Done if !inner.armed => turn
                    .clone()
                    .find_map(|event| match &event.kind {
                        EventKind::AssistantText { text } | EventKind::Report { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .map(|text| ("done", text)),
                EndReason::Error | EndReason::StepLimit => {
                    let error = turn.clone().find_map(|event| match &event.kind {
                        EventKind::Error { message } => Some(message.clone()),
                        _ => None,
                    });
                    Some(("failed", error.unwrap_or_else(|| "the work paused on its limit of steps".into())))
                }
                _ => None,
            };
            if let Some((what, text)) = told {
                self.shared.news.publish(&self.id, &inner.title, what, &text);
            }
            inner.armed = false;
            inner.woken_since = None;
            std::mem::take(&mut inner.go_again) && !inner.queue.is_empty() && reason == EndReason::Done
        };
        if again {
            self.go();
        }
    }
}

/// Where the stand-in of the lead writes: on the screens of the session,
/// like the lead, but its conversation is not the session's and is not kept.
struct Aside<'a>(&'a Session);

impl Sink for Aside<'_> {
    fn event(&self, kind: EventKind) {
        self.0.emit(kind);
    }

    fn delta(&self, text: &str) {
        Sink::delta(self.0, text);
    }
}

const ASIDE: &str = "The user just wrote to you while your developers are at work on the delegation you started: you cannot act on the files yourself, and the team goes on while you answer. Below are the work in progress, as recorded so far, and the user's message. Decide which of these it is, and do that one thing:\n\
1. A question you can answer now (where the work is, what was decided, a reminder of the request, an address, what is left): answer in a few sentences, from the record and the conversation. You may read files to check a point. Call no other tool: the work goes on.\n\
2. A precision or a small change that fits in the work in progress: call tell_developers with exactly what they must know; they read it at their next step. Say in one sentence what you passed on.\n\
3. A change that makes the work in progress wrong or useless: call interrupt; the developers stop, and you take the hand back with the user's message to plan again. Say so in one sentence.\n\
4. Another request, or a change so large that much of what is done would be redone: do not decide alone. Ask the user with ask_user whether to take it now or after this work, saying in one sentence what taking it now would cost (what is thrown away, what waits). Then call interrupt (now) or later (after).\n\
When in doubt between 2 and 4, ask. Never say you did something you did not do: you only answer, pass on, interrupt or put aside.";

fn aside_tools() -> Vec<crate::provider::ToolSpec> {
    use crate::provider::ToolSpec;
    vec![
        ToolSpec {
            name: "tell_developers",
            description: "Pass a precision to the developers at work: they read it at their next step and take it into account. For what fits in the work in progress.",
            parameters: json!({"type": "object", "properties": {"message": {"type": "string", "description": "What they must know, complete: they do not see the user's message"}}, "required": ["message"]}),
        },
        ToolSpec {
            name: "interrupt",
            description: "Stop the delegation in progress now: you take the hand back with the user's message and plan again. What the developers did stays in the files, unfinished.",
            parameters: json!({"type": "object", "properties": {"why": {"type": "string", "description": "What must change, for yourself when you take the hand back"}}, "required": ["why"]}),
        },
        ToolSpec {
            name: "later",
            description: "Keep the user's message for after the work in progress: it starts the next turn by itself.",
            parameters: json!({"type": "object", "properties": {}}),
        },
    ]
}

impl Session {
    /// Reads a message the user sent while the lead waits for its
    /// developers: a stand-in of the lead, with the same model and the
    /// conversation as it was, answers it, passes it on, interrupts the
    /// work or keeps the message for later.
    async fn aside(self: Arc<Self>, id: u64, text: String, mail: Arc<crate::agent::Mail>) {
        let later = |session: &Arc<Self>, text: String| {
            let mut inner = session.inner.lock().unwrap();
            inner.queue.push(Waiting { id, text: text.clone(), attachments: Vec::new() });
            session.emit_locked(&mut inner, EventKind::Queued { id, text, attachments: Vec::new() });
            inner.go_again = true;
        };
        let prepared = {
            let inner = self.inner.lock().unwrap();
            let mut config = self.shared.config.read().unwrap().clone();
            crate::project::Project::load(&inner.cwd).roles.apply(&mut config.roles);
            inner.roles.apply(&mut config.roles);
            let providers = self.shared.providers.read().unwrap().clone();
            let role = config.roles.lead.clone();
            let record = crate::report::in_progress(inner.journal.events(), 60_000).unwrap_or_default();
            let tools = ToolContext {
                denied: vec![self.shared.paths.config_dir.canonicalize().unwrap_or_else(|_| self.shared.paths.config_dir.clone())],
                asker: Some(Arc::new(Screens(self.clone()))),
                asks: true,
                sandbox: self.sandbox(&config),
                ..ToolContext::new(inner.cwd.clone(), config.allowed_roots(), Access::Read)
            };
            match (providers.resolve(&role.model), inner.running.clone()) {
                (Ok((provider, model)), Some(cancel)) => Some((provider, model, role, record, tools, cancel.child_token(), config.chain.max_steps)),
                _ => None,
            }
        };
        // No model to read it, or the turn just ended: it waits like any message.
        let Some((provider, model, role, record, tools, cancel, max_steps)) = prepared else {
            later(&self, text);
            return;
        };
        let mut history: Vec<Message> = std::fs::read_to_string(self.dir.join("history.json")).ok().and_then(|kept| serde_json::from_str(&kept).ok()).unwrap_or_default();
        let asked = format!("{ASIDE}\n\nThe work in progress:\n{record}\n\nThe user's message:\n{text}");
        match history.last_mut() {
            Some(Message::User { content, .. }) => {
                content.push_str("\n\n");
                content.push_str(&asked);
            }
            _ => history.push(Message::user(asked)),
        }
        let effort = role.effort.as_deref().map(|e| catalog::fit_effort(&role.model, e));
        let turn = Turn { provider, model, bills: ("lead", role.model.clone()), effort, tools, max_steps, cancel, compaction: None, start_tokens: 0, handoff_tools: aside_tools(), inbox: None };
        let outcome = run_turn(&turn, &mut history, &Aside(&self)).await;
        let cost_usd = catalog::cost_usd(&role.model, &outcome.usage);
        self.inner.lock().unwrap().asides.push(RoleUsage { role: "lead".into(), model: role.model.clone(), usage: outcome.usage, cost_usd });
        let Some((calls, index)) = outcome.handoff else {
            // It answered, or could not: a message nobody answered is not lost.
            if outcome.reason != EndReason::Done {
                later(&self, text);
            }
            return;
        };
        let arguments: Value = serde_json::from_str(&calls[index].arguments).unwrap_or(Value::Null);
        // The delegation may have ended while the stand-in was thinking.
        let running = mail.delegation.lock().unwrap().clone();
        match (calls[index].name.as_str(), running) {
            ("tell_developers", Some(_)) => {
                let message = arguments["message"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or(&text).to_string();
                mail.passed.lock().unwrap().push(format!("the user wrote: {text} — passed on as: {message}"));
                mail.developers.lock().unwrap().push(message.clone());
                self.emit(EventKind::Notice { text: format!("passed on to the developers: {}", crate::tools::first_line(&message, 300)) });
            }
            ("interrupt", Some(halt)) => {
                let why = arguments["why"].as_str().unwrap_or("");
                *mail.interrupted.lock().unwrap() = Some(format!("The user wrote: {text}\nWhat you noted when you interrupted: {why}"));
                self.emit(EventKind::Notice { text: "the work in progress is interrupted: the lead takes the hand back".into() });
                halt.cancel();
            }
            // The developers are done: the lead, which has the hand again, reads it itself.
            ("tell_developers" | "interrupt", None) if self.inner.lock().unwrap().running.is_some() => mail.lead.lock().unwrap().push(text),
            _ => later(&self, text),
        }
    }
}

/// What the turn changed without the pages having been photographed since
/// becomes the next version, unless the user stopped the work.
async fn shots_at_the_end(tools: &ToolContext, cancel: &CancellationToken) {
    if let (Some(watch), false) = (&tools.watch, cancel.is_cancelled()) {
        watch.after_change(tools, None, cancel).await;
    }
}

enum Work {
    Solo(Box<Turn>, String),
    Team(Box<Chain>),
}

/// Puts the questions of the tools to the screens of the session.
struct Screens(Arc<Session>);

#[async_trait::async_trait]
impl Asker for Screens {
    async fn authorize(&self, folder: &Path, path: &Path) -> bool {
        let session = &self.0;
        let text = format!("Authorize writing in {} (asked for {})?", folder.display(), path.display());
        let waiting = session.question(text, Some(folder.to_path_buf()), Vec::new());
        // A stopped turn drops the question: that is a refusal.
        if !matches!(waiting.await, Ok(Reply::Allow(true))) {
            return false;
        }
        let mut config = session.shared.config.write().unwrap();
        if config.authorize(folder) {
            if let Err(error) = config.save(&session.shared.paths) {
                tracing::error!("the authorization could not be saved: {error:#}");
            }
        }
        true
    }

    async fn ask(&self, question: &str, options: &[String]) -> Option<String> {
        match self.0.question(question.to_string(), None, options.to_vec()).await {
            Ok(Reply::Text(text)) => Some(text),
            _ => None,
        }
    }
}

impl Waker for Screens {
    fn arm(&self, request: WakeRequest) -> Result<(u64, u64), String> {
        Ok(self.0.arm(request))
    }
}

/// Where a reporter writes. Its last text is the report, kept back until the
/// end; what it writes before using a tool is detail.
struct Reporter<'a> {
    session: &'a Session,
    held: Mutex<Option<String>>,
}

impl Sink for Reporter<'_> {
    fn event(&self, kind: EventKind) {
        let earlier = match &kind {
            EventKind::AssistantText { text } => self.held.lock().unwrap().replace(text.clone()),
            EventKind::ToolCall { .. } => self.held.lock().unwrap().take(),
            _ => None,
        };
        if let Some(text) = earlier {
            self.session.emit(EventKind::AgentText { role: "reporter".into(), text });
        }
        match kind {
            EventKind::AssistantText { .. } => {}
            EventKind::ToolCall { call_id, name, summary, .. } => self.session.emit(EventKind::ToolCall { call_id, name, summary, role: Some("reporter".into()) }),
            other => self.session.emit(other),
        }
    }

    fn delta(&self, text: &str) {
        let _ = self.session.live.send(ServerMessage::Delta { session: self.session.id.clone(), text: text.to_string() });
    }
}

impl Sink for Session {
    fn event(&self, kind: EventKind) {
        self.emit(kind);
    }

    fn delta(&self, text: &str) {
        let _ = self.live.send(ServerMessage::Delta { session: self.id.clone(), text: text.to_string() });
    }

    /// Kept at every step: a service that stops in the middle of a long turn
    /// finds the conversation where it was, not where the turn began.
    fn checkpoint(&self, history: &[Message]) {
        self.save_history(history);
    }
}
