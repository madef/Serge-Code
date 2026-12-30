//! The service: it owns every session and answers the screens connected to it.
//! A screen is only a view; the work goes on when no screen is connected.

use crate::config::{Config, Paths, SendMode};
use crate::protocol::{Request, RequestBody, ServerMessage};
use crate::provider::Providers;
use crate::session::{Session, Shared};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, RwLock};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub struct Service {
    shared: Arc<Shared>,
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    pub shutdown: CancellationToken,
}

/// Opens the local socket. A socket left by a dead service is replaced; a
/// living service is not disturbed.
pub fn bind(paths: &Paths) -> Result<UnixListener> {
    if let Some(parent) = paths.socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if paths.socket.exists() {
        if std::os::unix::net::UnixStream::connect(&paths.socket).is_ok() {
            bail!("a Serge Code service is already running on {}", paths.socket.display());
        }
        std::fs::remove_file(&paths.socket)?;
    }
    let listener = UnixListener::bind(&paths.socket).with_context(|| format!("cannot open {}", paths.socket.display()))?;
    std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn new_id() -> String {
    let mut bytes = [0u8; 4];
    match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)) {
        Ok(()) => {}
        Err(_) => bytes = (crate::journal::now_ms() as u32 ^ std::process::id()).to_be_bytes(),
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn push(out: &UnboundedSender<String>, message: &ServerMessage) {
    if let Ok(line) = serde_json::to_string(message) {
        let _ = out.send(line);
    }
}

impl Service {
    pub fn new(paths: Paths, config: Config, providers: Providers) -> Result<Arc<Self>> {
        std::fs::create_dir_all(paths.sessions_dir())?;
        let shared = Arc::new(Shared { paths, config: RwLock::new(config), providers: RwLock::new(providers) });
        let mut sessions = BTreeMap::new();
        for entry in std::fs::read_dir(shared.paths.sessions_dir())?.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            match Session::restore(shared.clone(), &entry.path()) {
                Ok(session) => {
                    sessions.insert(session.id.clone(), session);
                }
                Err(error) => tracing::warn!("session {} left aside: {error:#}", entry.path().display()),
            }
        }
        Ok(Arc::new(Self { shared, sessions: Mutex::new(sessions), shutdown: CancellationToken::new() }))
    }

    /// Reads the configuration and the keys, then builds the service.
    pub fn from_disk(paths: Paths) -> Result<Arc<Self>> {
        let config = Config::load(&paths)?;
        crate::prompt::set_language(match crate::i18n::Lang::detect(config.language.as_deref()) {
            crate::i18n::Lang::Fr => "French",
            crate::i18n::Lang::En => "English",
        });
        let providers = Providers::from_config(&paths, &config);
        Self::new(paths, config, providers)
    }

    pub async fn serve(self: Arc<Self>, listener: UnixListener) {
        loop {
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        tokio::spawn(self.clone().connection(stream));
                    }
                    Err(error) => tracing::warn!("connection refused: {error}"),
                },
                _ = self.shutdown.cancelled() => break,
            }
        }
        let _ = std::fs::remove_file(&self.shared.paths.socket);
    }

    async fn connection(self: Arc<Self>, stream: UnixStream) {
        let (read, mut write) = stream.into_split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let mut follows: HashMap<String, JoinHandle<()>> = HashMap::new();
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Request>(&line) {
                Ok(request) => match self.handle(request.body, &out, &mut follows) {
                    Ok(data) => ServerMessage::Reply { id: request.id, ok: true, data, error: None },
                    Err(error) => ServerMessage::Reply { id: request.id, ok: false, data: Value::Null, error: Some(format!("{error:#}")) },
                },
                Err(error) => ServerMessage::Reply { id: 0, ok: false, data: Value::Null, error: Some(format!("unreadable request: {error}")) },
            };
            push(&out, &reply);
        }
        for (_, follow) in follows {
            follow.abort();
        }
        drop(out);
        let _ = writer.await;
    }

    fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned().with_context(|| format!("unknown_session: {id}"))
    }

    fn handle(&self, body: RequestBody, out: &UnboundedSender<String>, follows: &mut HashMap<String, JoinHandle<()>>) -> Result<Value> {
        match body {
            RequestBody::Hello { .. } => Ok(json!({"version": crate::VERSION})),
            RequestBody::Status => {
                let config = self.shared.config.read().unwrap();
                let providers = self.shared.providers.read().unwrap();
                let solo = config.roles.solo_role();
                Ok(json!({
                    "version": crate::VERSION,
                    "pid": std::process::id(),
                    "send": config.console.send,
                    "language": config.language,
                    "folders": config.folders.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                    "model": solo.model,
                    "model_ready": providers.resolve(&solo.model).is_ok(),
                    "sessions": self.sessions.lock().unwrap().len(),
                }))
            }
            RequestBody::ListSessions => {
                let mut infos: Vec<_> = self.sessions.lock().unwrap().values().map(|s| s.info()).collect();
                infos.sort_by_key(|i| std::cmp::Reverse(i.updated));
                Ok(json!({"sessions": infos}))
            }
            RequestBody::ListSkills { cwd } => {
                let skills: Vec<Value> = crate::skills::discover(&cwd, &self.shared.paths.config_dir, &self.shared.paths.data_dir)
                    .iter()
                    .filter(|s| s.user_invocable)
                    .map(|s| json!({"name": s.name, "description": s.description, "origin": s.origin}))
                    .collect();
                Ok(json!({"skills": skills}))
            }
            RequestBody::NewSession { cwd, mode } => {
                let cwd = cwd.canonicalize().with_context(|| format!("{}", cwd.display()))?;
                if !self.shared.config.read().unwrap().is_allowed(&cwd) {
                    bail!("folder_not_authorized: {}", cwd.display());
                }
                let mut sessions = self.sessions.lock().unwrap();
                let mut id = new_id();
                while sessions.contains_key(&id) {
                    id = new_id();
                }
                let session = Session::create(self.shared.clone(), id.clone(), cwd, mode.unwrap_or_default())?;
                sessions.insert(id, session.clone());
                Ok(json!({"session": session.info()}))
            }
            RequestBody::Attach { session, after_seq } => {
                let session = self.session(&session)?;
                let (events, mut live) = session.follow(after_seq);
                let mut last = after_seq;
                for event in events {
                    last = event.seq;
                    push(out, &ServerMessage::Event { session: session.id.clone(), event });
                }
                let (out, followed) = (out.clone(), session.clone());
                let follow = tokio::spawn(async move {
                    loop {
                        match live.recv().await {
                            Ok(ServerMessage::Event { session, event }) => {
                                if event.seq > last {
                                    last = event.seq;
                                    push(&out, &ServerMessage::Event { session, event });
                                }
                            }
                            Ok(other) => push(&out, &other),
                            // This screen fell behind: the journal has what it missed.
                            Err(RecvError::Lagged(_)) => {
                                for event in followed.since(last) {
                                    last = event.seq;
                                    push(&out, &ServerMessage::Event { session: followed.id.clone(), event });
                                }
                            }
                            Err(RecvError::Closed) => break,
                        }
                    }
                });
                if let Some(old) = follows.insert(session.id.clone(), follow) {
                    old.abort();
                }
                Ok(json!({"session": session.info()}))
            }
            RequestBody::Detach { session } => {
                if let Some(follow) = follows.remove(&session) {
                    follow.abort();
                }
                Ok(Value::Null)
            }
            RequestBody::Send { session, text, go } => {
                if text.trim().is_empty() {
                    bail!("empty_message");
                }
                let session = self.session(&session)?;
                let go = go.unwrap_or_else(|| self.shared.config.read().unwrap().console.send == SendMode::Direct);
                let id = session.send(text, go);
                Ok(json!({"id": id, "started": go}))
            }
            RequestBody::Go { session } => Ok(json!({"started": self.session(&session)?.go()})),
            RequestBody::Unqueue { session, message } => Ok(json!({"removed": self.session(&session)?.unqueue(message)})),
            RequestBody::Stop { session } => Ok(json!({"stopped": self.session(&session)?.stop()})),
            RequestBody::SetMode { session, mode } => {
                self.session(&session)?.set_mode(mode);
                Ok(Value::Null)
            }
            RequestBody::RemoveSession { session } => {
                let removed = self.sessions.lock().unwrap().remove(&session).with_context(|| format!("unknown_session: {session}"))?;
                removed.stop();
                if let Some(follow) = follows.remove(&session) {
                    follow.abort();
                }
                std::fs::remove_dir_all(removed.dir())?;
                Ok(Value::Null)
            }
            RequestBody::AuthorizeFolder { path } => {
                let path = path.canonicalize().with_context(|| format!("{}", path.display()))?;
                if !path.is_dir() {
                    bail!("{} is not a folder", path.display());
                }
                let mut config = self.shared.config.write().unwrap();
                let added = config.authorize(&path);
                if added {
                    config.save(&self.shared.paths)?;
                }
                Ok(json!({"added": added, "path": path}))
            }
            RequestBody::Shutdown => {
                self.shutdown.cancel();
                Ok(Value::Null)
            }
        }
    }
}
