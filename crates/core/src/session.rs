//! A session: its journal, its conversation with the model, its queue of
//! messages waiting for the work to start.

use crate::agent::{run_turn, Sink, Turn};
use crate::chain::{run_chain, Chain};
use crate::catalog;
use crate::config::{Config, Paths};
use crate::journal::{now_ms, Journal};
use crate::prompt::system_prompt;
use crate::protocol::{EndReason, Event, EventKind, Mode, RoleUsage, ServerMessage, SessionInfo, Usage};
use crate::provider::{Message, Providers};
use crate::skills;
use crate::tools::{Access, ToolContext};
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
}

pub struct Session {
    pub id: String,
    dir: PathBuf,
    shared: Arc<Shared>,
    inner: Mutex<Inner>,
    live: broadcast::Sender<ServerMessage>,
}

struct Inner {
    journal: Journal,
    history: Vec<Message>,
    /// Messages waiting for the work to start: (id, text).
    queue: Vec<(u64, String)>,
    next_id: u64,
    mode: Mode,
    cwd: PathBuf,
    title: String,
    running: Option<CancellationToken>,
    /// A start was asked while a turn was running: start again when it ends.
    go_again: bool,
}

fn title_of(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut title: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        title.push('…');
    }
    title
}

impl Session {
    pub fn create(shared: Arc<Shared>, id: String, cwd: PathBuf, mode: Mode) -> Result<Arc<Self>> {
        let dir = shared.paths.sessions_dir().join(&id);
        std::fs::create_dir_all(&dir)?;
        let mut journal = Journal::open(&dir.join("journal.jsonl"))?;
        journal.append(EventKind::SessionCreated { cwd: cwd.clone(), title: String::new() })?;
        if mode != Mode::Auto {
            journal.append(EventKind::ModeChanged { mode })?;
        }
        let inner = Inner { journal, history: Vec::new(), queue: Vec::new(), next_id: 1, mode, cwd, title: String::new(), running: None, go_again: false };
        Ok(Arc::new(Self { id, dir, shared, inner: Mutex::new(inner), live: broadcast::channel(1024).0 }))
    }

    /// Rebuilds a session from its journal after a restart of the service.
    pub fn restore(shared: Arc<Shared>, dir: &Path) -> Result<Arc<Self>> {
        let id = dir.file_name().and_then(|n| n.to_str()).context("session folder without a name")?.to_string();
        let mut journal = Journal::open(&dir.join("journal.jsonl"))?;
        let (mut cwd, mut title, mut mode) = (PathBuf::new(), String::new(), Mode::Auto);
        let mut queue: Vec<(u64, String)> = Vec::new();
        let (mut next_id, mut open_turn) = (1, false);
        for event in journal.events() {
            match &event.kind {
                EventKind::SessionCreated { cwd: c, title: t } => {
                    cwd = c.clone();
                    title = t.clone();
                }
                EventKind::TitleChanged { title: t } => title = t.clone(),
                EventKind::ModeChanged { mode: m } => mode = *m,
                EventKind::Queued { id, text } => {
                    queue.push((*id, text.clone()));
                    next_id = next_id.max(id + 1);
                }
                EventKind::Unqueued { id } => queue.retain(|(q, _)| q != id),
                EventKind::TurnStarted { messages, .. } => {
                    queue.retain(|(q, _)| !messages.contains(q));
                    open_turn = true;
                }
                EventKind::TurnEnded { .. } => open_turn = false,
                _ => {}
            }
        }
        anyhow::ensure!(!cwd.as_os_str().is_empty(), "journal without a session start");
        if open_turn {
            journal.append(EventKind::Error { message: "the service stopped during this turn".into() })?;
            journal.append(EventKind::TurnEnded { reason: EndReason::Error, usage: Usage::default(), cost_usd: None, by_role: Vec::new() })?;
        }
        let history = std::fs::read_to_string(dir.join("history.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let inner = Inner { journal, history, queue, next_id, mode, cwd, title, running: None, go_again: false };
        Ok(Arc::new(Self { id, dir: dir.to_path_buf(), shared, inner: Mutex::new(inner), live: broadcast::channel(1024).0 }))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn info(&self) -> SessionInfo {
        let inner = self.inner.lock().unwrap();
        SessionInfo {
            id: self.id.clone(),
            title: inner.title.clone(),
            cwd: inner.cwd.clone(),
            mode: inner.mode,
            working: inner.running.is_some(),
            queued: inner.queue.len(),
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

    fn emit(&self, kind: EventKind) {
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

    /// Queues a message. `go` starts the work at once.
    pub fn send(self: &Arc<Self>, text: String, go: bool) -> u64 {
        let id = {
            let mut inner = self.inner.lock().unwrap();
            let id = inner.next_id;
            inner.next_id += 1;
            if inner.title.is_empty() {
                inner.title = title_of(&text);
                let title = inner.title.clone();
                self.emit_locked(&mut inner, EventKind::TitleChanged { title });
            }
            inner.queue.push((id, text.clone()));
            self.emit_locked(&mut inner, EventKind::Queued { id, text });
            id
        };
        if go {
            self.go();
        }
        id
    }

    pub fn unqueue(&self, id: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.queue.len();
        inner.queue.retain(|(q, _)| *q != id);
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
            self.emit_locked(&mut inner, EventKind::ModeChanged { mode });
        }
    }

    /// Stops the running turn. Returns false when nothing was running.
    pub fn stop(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.go_again = false;
        match &inner.running {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Starts the work on the queued messages. Returns false when there is
    /// nothing to start, or when a turn is already running: the queue then
    /// starts by itself when that turn ends.
    pub fn go(self: &Arc<Self>) -> bool {
        let (work, history) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.queue.is_empty() {
                return false;
            }
            if inner.running.is_some() {
                inner.go_again = true;
                return false;
            }
            let config = self.shared.config.read().unwrap().clone();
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
            let roots = config.allowed_roots();
            let found = Arc::new(skills::discover(&inner.cwd, &self.shared.paths.config_dir, &self.shared.paths.data_dir));
            let tools = ToolContext {
                cwd: inner.cwd.clone(),
                roots: roots.clone(),
                denied: vec![self.shared.paths.config_dir.canonicalize().unwrap_or_else(|_| self.shared.paths.config_dir.clone())],
                access: Access::of(inner.mode),
                readable: found.iter().filter_map(|s| s.dir.clone()).collect(),
                skills: found.clone(),
            };
            let queued: Vec<(u64, String)> = std::mem::take(&mut inner.queue);
            let messages: Vec<u64> = queued.iter().map(|(id, _)| *id).collect();
            // `/name …` starts a skill: its instructions go in front of the request.
            let text = queued.into_iter().map(|(_, text)| skills::expand(&found, &text).unwrap_or(text)).collect::<Vec<_>>().join("\n\n");
            inner.history.push(Message::User { content: text });
            let mode = inner.mode;
            self.emit_locked(&mut inner, EventKind::TurnStarted { messages, model: role.model.clone(), mode });
            let cancel = CancellationToken::new();
            inner.running = Some(cancel.clone());
            inner.go_again = false;
            let work = if team {
                Work::Team(Box::new(Chain { providers, config, tools, cancel }))
            } else {
                let system = Message::System { content: system_prompt(&inner.cwd, &roots, inner.mode, &skills::listing(&found)) };
                match inner.history.first_mut() {
                    Some(first @ Message::System { .. }) => *first = system,
                    _ => inner.history.insert(0, system),
                }
                let effort = role.effort.as_deref().map(|e| catalog::fit_effort(&role.model, e));
                let turn = Turn { provider, model, effort, tools, max_steps: config.chain.max_steps, cancel, handoff_tools: Vec::new() };
                Work::Solo(Box::new(turn), role.model)
            };
            (work, std::mem::take(&mut inner.history))
        };
        let session = self.clone();
        tokio::spawn(async move {
            let mut history = history;
            let (reason, roles) = match work {
                Work::Team(chain) => {
                    let outcome = run_chain(&chain, &mut history, &*session).await;
                    (outcome.reason, outcome.roles)
                }
                Work::Solo(turn, model) => {
                    let outcome = run_turn(&turn, &mut history, &*session).await;
                    let cost_usd = catalog::cost_usd(&model, &outcome.usage);
                    (outcome.reason, vec![RoleUsage { role: "solo".into(), model, usage: outcome.usage, cost_usd }])
                }
            };
            session.finish(history, reason, roles);
        });
        true
    }

    fn finish(self: &Arc<Self>, history: Vec<Message>, reason: EndReason, by_role: Vec<RoleUsage>) {
        let again = {
            let mut inner = self.inner.lock().unwrap();
            inner.history = history;
            match serde_json::to_string(&inner.history) {
                Ok(text) => {
                    if let Err(error) = std::fs::write(self.dir.join("history.json"), text) {
                        tracing::error!("session {}: cannot save the conversation: {error}", self.id);
                    }
                }
                Err(error) => tracing::error!("session {}: {error}", self.id),
            }
            inner.running = None;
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
            std::mem::take(&mut inner.go_again) && !inner.queue.is_empty() && reason == EndReason::Done
        };
        if again {
            self.go();
        }
    }
}

enum Work {
    Solo(Box<Turn>, String),
    Team(Box<Chain>),
}

impl Sink for Session {
    fn event(&self, kind: EventKind) {
        self.emit(kind);
    }

    fn delta(&self, text: &str) {
        let _ = self.live.send(ServerMessage::Delta { session: self.id.clone(), text: text.to_string() });
    }
}
