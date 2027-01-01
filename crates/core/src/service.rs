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

/// Where a screen is connected from.
#[derive(Debug, Clone)]
pub enum Origin {
    Local,
    /// An associated device, named by the fingerprint of its key.
    Remote { device: String },
}

pub struct Service {
    pub(crate) remote: crate::remote::host::RemoteState,
    shared: Arc<Shared>,
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    pub shutdown: CancellationToken,
    /// The follow-up site while it listens.
    pub(crate) site: tokio::sync::Mutex<Option<crate::site::Listening>>,
}

/// The lock of each service this process runs, by its socket: given back
/// when the service stops (and by the system if the process dies).
static LOCKS: Mutex<BTreeMap<std::path::PathBuf, std::fs::File>> = Mutex::new(BTreeMap::new());

/// Opens the local socket. A socket left by a dead service is replaced; a
/// living service is not disturbed.
pub fn bind(paths: &Paths) -> Result<UnixListener> {
    if let Some(parent) = paths.socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // One service per installation, decided by a lock the system releases
    // when its holder dies: two services starting together cannot both think
    // that the other one's socket is a leftover.
    let lock_path = paths.socket.with_extension("lock");
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).with_context(|| format!("cannot open {}", lock_path.display()))?;
    // SAFETY: flock on a descriptor this function owns.
    let locked = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !locked {
        bail!("a Serge Code service is already running on {}", paths.socket.display());
    }
    // Held until the service that binds here stops.
    LOCKS.lock().unwrap().insert(paths.socket.clone(), lock);
    if paths.socket.exists() {
        std::fs::remove_file(&paths.socket)?;
    }
    let listener = UnixListener::bind(&paths.socket).with_context(|| format!("cannot open {}", paths.socket.display()))?;
    // Closed to other users; whoever slipped in before this line is turned
    // away when accepted, by the account it comes from.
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
        crate::secrets::learn(&paths, &config);
        std::fs::create_dir_all(paths.sessions_dir())?;
        let news = crate::news::News::load(paths.data_dir.join("notifications.jsonl"));
        let mcp = crate::mcp::Hub::load(&paths);
        let shared = Arc::new(Shared { paths, config: RwLock::new(config), providers: RwLock::new(providers), news, mcp });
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
        Ok(Arc::new(Self { remote: Default::default(), shared, sessions: Mutex::new(sessions), shutdown: CancellationToken::new(), site: Default::default() }))
    }

    /// Reads the configuration and the keys, then builds the service.
    pub fn from_disk(paths: Paths) -> Result<Arc<Self>> {
        let config = Config::load(&paths)?;
        crate::prompt::set_memory_dir(paths.config_dir.join("memory"));
        crate::prompt::set_previews_dir(paths.previews_dir());
        crate::prompt::set_language(match crate::i18n::Lang::detect(config.language.as_deref()) {
            crate::i18n::Lang::Fr => "French",
            crate::i18n::Lang::En => "English",
        });
        let providers = Providers::from_config(&paths, &config);
        Self::new(paths, config, providers)
    }

    pub async fn serve(self: Arc<Self>, listener: UnixListener) {
        crate::site::start(&self).await;
        tokio::spawn(self.clone().learn_contexts());
        // The servers may have changed their tools since they were last listed.
        let hub = self.shared.mcp.clone();
        tokio::spawn(async move { hub.refresh_all().await });
        if self.shared.config.read().unwrap().remote.open {
            if let Err(error) = crate::remote::host::open(&self, false, Default::default()).await {
                tracing::error!("remote access could not be opened: {error:#}");
            }
        }
        // The watches of the sessions: each is looked at when its time comes,
        // whether a screen is connected or not.
        let mut second = tokio::time::interval(std::time::Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = second.tick() => {
                    for session in self.sessions() {
                        session.tick();
                    }
                }
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        // Only the account that runs the service talks to it.
                        // SAFETY: getuid has no failure mode and touches nothing.
                        let own = stream.peer_cred().map(|peer| peer.uid() == unsafe { libc::getuid() }).unwrap_or(false);
                        if own {
                            tokio::spawn(self.clone().connection(stream));
                        }
                    }
                    Err(error) => {
                        // Out of file descriptors, most likely: wait instead of spinning.
                        tracing::warn!("connection refused: {error}");
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                },
                _ = self.shutdown.cancelled() => break,
            }
        }
        let _ = crate::remote::host::close_listener(&self);
        // The turns under way are stopped and given the time to write where
        // they are: the conversation they leave can be taken up again.
        let sessions = self.sessions();
        for session in &sessions {
            session.stop();
        }
        let patience = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while sessions.iter().any(|s| s.info().working) && tokio::time::Instant::now() < patience {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let _ = std::fs::remove_file(&self.shared.paths.socket);
        LOCKS.lock().unwrap().remove(&self.shared.paths.socket);
    }

    /// A screen connected to the local socket.
    async fn connection(self: Arc<Self>, stream: UnixStream) {
        let (read, mut write) = stream.into_split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                // A screen that stopped reading (a suspended terminal) is let
                // go: it would otherwise make this queue grow for ever. It
                // reconnects and takes the journal up where it was.
                if !matches!(tokio::time::timeout(std::time::Duration::from_secs(60), write.write_all(line.as_bytes())).await, Ok(Ok(()))) {
                    break;
                }
            }
            out_rx.close();
        });
        let (incoming_tx, incoming) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if incoming_tx.send(line).is_err() {
                    break;
                }
            }
        });
        self.serve_peer(incoming, out, Origin::Local, CancellationToken::new()).await;
        let _ = writer.await;
    }

    /// Answers one screen, whatever carries its messages: the local socket or
    /// the encrypted remote channel. Each incoming string is one request.
    /// `gone` is cancelled when the screen is no longer welcome (a revoked
    /// device, remote access closed): what it had queued is then dropped.
    pub(crate) async fn serve_peer(self: Arc<Self>, mut incoming: mpsc::UnboundedReceiver<String>, out: UnboundedSender<String>, origin: Origin, gone: CancellationToken) {
        let mut follows: HashMap<String, JoinHandle<()>> = HashMap::new();
        loop {
            let line = tokio::select! {
                biased;
                _ = gone.cancelled() => break,
                line = incoming.recv() => match line {
                    Some(line) => line,
                    None => break,
                },
            };
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Request>(&line) {
                Ok(request) => match self.handle(request.body, &out, &mut follows, &origin).await {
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
    }

    /// Asks the providers how much the models the catalogue does not know
    /// can read at once. Without it such a model is taken for a small one,
    /// and its conversation is summarized long before it has to be.
    pub(crate) async fn learn_contexts(self: Arc<Self>) {
        let providers = self.shared.config.read().unwrap().providers.clone();
        for (name, provider) in providers {
            if provider.models.iter().all(|model| crate::catalog::lookup(&format!("{name}/{model}")).is_some()) {
                continue;
            }
            match crate::provider::list_models(&self.shared.paths, &name, &provider).await {
                Ok(listed) => Self::learn(&name, &listed),
                Err(error) => tracing::warn!("{name}: the size of its models could not be asked: {error:#}"),
            }
        }
    }

    fn learn(provider: &str, listed: &[crate::provider::Listed]) {
        for model in listed {
            if let Some(context) = model.context {
                crate::catalog::learn_context(&format!("{provider}/{}", model.id), context);
            }
        }
    }

    /// The efforts the lead can pick for each role it starts, as things stand.
    fn efforts_of(roles: &crate::config::Roles) -> Value {
        // `scale`: every effort the model of each role knows, for a screen that offers them.
        let scale = |models: &[String]| crate::config::effort_choices(models, &crate::config::Role { effort_mode: Some("auto".into()), ..Default::default() });
        let one = |role: &crate::config::Role| scale(std::slice::from_ref(&role.model));
        json!({"developer": roles.developer_choices().1, "reviewer": roles.member("reviewer").1, "integrator": roles.member("integrator").1,
               "scale": {"developer": scale(&roles.developer_choices().0), "reviewer": one(&roles.member("reviewer").0), "integrator": one(&roles.member("integrator").0),
                         "lead": one(&roles.lead), "solo": one(&roles.solo_role())}})
    }

    /// The models a provider lists, with what the catalogue knows of each.
    fn describe(provider: &str, listed: Vec<crate::provider::Listed>) -> Vec<Value> {
        Self::learn(provider, &listed);
        let mut models: Vec<Value> = listed
            .into_iter()
            .map(|model| {
                let known = crate::catalog::lookup(&format!("{provider}/{}", model.id));
                json!({"id": model.id, "context": known.map(|k| k.context).or(model.context), "images": known.map(|k| k.images).or(model.images),
                       "known": known.is_some(), "input": known.map(|k| k.input), "output": known.map(|k| k.output),
                       "efforts": crate::catalog::efforts(&format!("{provider}/{}", model.id))})
            })
            .collect();
        // The models the catalogue knows come first: they are the ones with a price.
        models.sort_by_key(|m| !m["known"].as_bool().unwrap_or(false));
        models
    }

    pub(crate) fn sessions(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().unwrap().values().cloned().collect()
    }

    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned().with_context(|| format!("unknown_session: {id}"))
    }

    async fn handle(self: &Arc<Self>, body: RequestBody, out: &UnboundedSender<String>, follows: &mut HashMap<String, JoinHandle<()>>, origin: &Origin) -> Result<Value> {
        // A remote screen does everything a local one does, providers and
        // their keys included (the channel is encrypted from end to end),
        // except stopping the service and managing remote access itself.
        let local_only = matches!(
            body,
            RequestBody::Shutdown
                | RequestBody::SiteSet { .. }
                | RequestBody::RemoteOpen { .. }
                | RequestBody::RemoteClose
                | RequestBody::RemotePair { .. }
                | RequestBody::RemoteRevoke { .. }
        );
        if local_only && matches!(origin, Origin::Remote { .. }) {
            bail!("not_allowed_remotely");
        }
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
                    "site": if config.site.enabled { json!({"local": format!("http://{}:{}", if config.site.bind == "0.0.0.0" { "127.0.0.1" } else { &config.site.bind }, config.site.port), "public": config.site.public_url}) } else { Value::Null },
                    "team": config.chain.team,
                    "model": if config.chain.team { config.roles.lead.model.clone() } else { solo.model.clone() },
                    "solo_model": solo.model,
                    "model_ready": providers.resolve(if config.chain.team { &config.roles.lead.model } else { &solo.model }).is_ok(),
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
            RequestBody::Send { session, text, go, attachments } => {
                if text.trim().is_empty() && attachments.is_empty() {
                    bail!("empty_message");
                }
                let session = self.session(&session)?;
                // `/test` typed as a message, from a screen that has no such command of its own.
                if text.trim() == "/test" && attachments.is_empty() {
                    return session.test();
                }
                let go = go.unwrap_or_else(|| self.shared.config.read().unwrap().console.send == SendMode::Direct);
                let id = session.send(text, attachments, go)?;
                Ok(json!({"id": id, "started": go}))
            }
            RequestBody::Answer { session, question, allow, text } => Ok(json!({"answered": self.session(&session)?.answer(question, allow, text)})),
            RequestBody::Diff { session } => self.session(&session)?.diff(),
            RequestBody::Attachment { session, message, index, max_side } => self.session(&session)?.attachment(message, index, max_side),
            RequestBody::Worktree { session } => Ok(json!({"cwd": self.session(&session)?.worktree()?})),
            RequestBody::Test { session } => self.session(&session)?.test(),
            RequestBody::Capture { session } => {
                let session = self.session(&session)?;
                session.capture().await
            }
            RequestBody::Report { session, exchanges, question } => self.session(&session)?.report(exchanges, question),
            RequestBody::McpList => {
                let mut listed = self.shared.mcp.describe();
                listed["redirect"] = json!(self.shared.config.read().unwrap().mcp.redirect);
                Ok(listed)
            }
            RequestBody::McpAdd { name, url, token, confirm } => self.shared.mcp.add(&name, &url, token, confirm).await.map_err(anyhow::Error::msg),
            RequestBody::McpRemove { name } => self.shared.mcp.remove(&name).map(|_| Value::Null).map_err(anyhow::Error::msg),
            RequestBody::McpSet { name, confirm, enabled, token, trust, untrust } => {
                let hub = &self.shared.mcp;
                for (tool, trusted) in [(trust, true), (untrust, false)] {
                    if let Some(tool) = tool {
                        hub.trust(&name, &tool, trusted).map_err(anyhow::Error::msg)?;
                    }
                }
                hub.set(&name, confirm, enabled, token).await.map_err(anyhow::Error::msg)
            }
            RequestBody::McpSignIn { name, redirect } => {
                let redirect = redirect.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| self.shared.config.read().unwrap().mcp.redirect.clone());
                let page = self.shared.mcp.sign_in(&name, &redirect).await.map_err(anyhow::Error::msg)?;
                Ok(json!({"url": page, "redirect": redirect}))
            }
            RequestBody::McpFinish { callback } => {
                let name = self.shared.mcp.finish(&callback).await.map_err(anyhow::Error::msg)?;
                let connector = self.shared.mcp.list().into_iter().find(|c| c.name == name).map(|c| c.described());
                Ok(json!({"name": name, "connector": connector}))
            }
            RequestBody::McpSignOut { name } => self.shared.mcp.sign_out(&name).map(|_| Value::Null).map_err(anyhow::Error::msg),
            RequestBody::McpRefresh { name } => {
                self.shared.mcp.refresh(&name).await;
                self.shared.mcp.list().into_iter().find(|c| c.name == name).map(|c| c.described()).with_context(|| format!("unknown_connector: {name}"))
            }
            RequestBody::ProviderList => {
                let config = self.shared.config.read().unwrap();
                let providers: Vec<Value> = config
                    .providers
                    .iter()
                    .map(|(name, provider)| {
                        json!({"name": name, "kind": provider.kind, "base_url": crate::provider::base_url(provider),
                               "has_key": crate::config::resolve_key(&self.shared.paths, name, provider).is_some() || provider.kind == "ollama",
                               "models": provider.models})
                    })
                    .collect();
                Ok(json!({"providers": providers, "kinds": crate::provider::KINDS.iter().map(|(kind, _)| *kind).collect::<Vec<_>>()}))
            }
            RequestBody::ProviderAdd { name, kind, key, base_url } => {
                anyhow::ensure!(crate::provider::KINDS.iter().any(|(k, _)| *k == kind), "unknown_kind: {kind}");
                anyhow::ensure!(!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "the name of a provider is made of letters, digits and dashes");
                let provider = crate::config::ProviderConfig { kind, key: None, base_url, models: Vec::new() };
                // The key goes to the keys file, never to the configuration.
                if let Some(key) = key.filter(|k| !k.trim().is_empty()) {
                    crate::config::store_key(&self.shared.paths, &name, key.trim())?;
                }
                let listed = crate::provider::list_models(&self.shared.paths, &name, &provider).await;
                {
                    let mut config = self.shared.config.write().unwrap();
                    let kept = config.providers.get(&name).map(|p| p.models.clone()).unwrap_or_default();
                    config.providers.insert(name.clone(), crate::config::ProviderConfig { models: kept, ..provider });
                    config.save(&self.shared.paths)?;
                    crate::secrets::learn(&self.shared.paths, &config);
                    *self.shared.providers.write().unwrap() = Providers::from_config(&self.shared.paths, &config);
                }
                match listed {
                    Ok(models) => Ok(json!({"models": Self::describe(&name, models)})),
                    // The provider is kept: its list of models may simply not exist.
                    Err(error) => Ok(json!({"models": [], "warning": format!("{error:#}")})),
                }
            }
            RequestBody::ProviderKey { name, key } => {
                let key = key.trim().to_string();
                anyhow::ensure!(!key.is_empty(), "empty_key: a key is needed");
                let provider = self.shared.config.read().unwrap().providers.get(&name).cloned().with_context(|| format!("unknown_provider: {name}"))?;
                // Tried before it replaces the one in place: a key the provider
                // refuses is not kept, and the provider goes on as it was.
                let tried = crate::config::ProviderConfig { key: Some(key.clone()), ..provider };
                let warning = match crate::provider::list_models(&self.shared.paths, &name, &tried).await {
                    Ok(_) => None,
                    Err(error) if format!("{error:#}").contains("refused the API key") => anyhow::bail!("key_refused: the provider refused this key; the earlier one is kept"),
                    // Not reached, or no list of models: the key cannot be told wrong.
                    Err(error) => Some(format!("{error:#}")),
                };
                crate::config::store_key(&self.shared.paths, &name, &key)?;
                let config = self.shared.config.read().unwrap().clone();
                crate::secrets::learn(&self.shared.paths, &config);
                *self.shared.providers.write().unwrap() = Providers::from_config(&self.shared.paths, &config);
                Ok(match warning {
                    Some(warning) => json!({"warning": warning}),
                    None => json!({}),
                })
            }
            RequestBody::ProviderRemove { name } => {
                let mut config = self.shared.config.write().unwrap();
                config.providers.remove(&name).with_context(|| format!("unknown_provider: {name}"))?;
                config.save(&self.shared.paths)?;
                crate::secrets::learn(&self.shared.paths, &config);
                    *self.shared.providers.write().unwrap() = Providers::from_config(&self.shared.paths, &config);
                Ok(Value::Null)
            }
            RequestBody::ProviderModels { name } => {
                let provider = self.shared.config.read().unwrap().providers.get(&name).cloned().with_context(|| format!("unknown_provider: {name}"))?;
                let listed = crate::provider::list_models(&self.shared.paths, &name, &provider).await?;
                Ok(json!({"models": Self::describe(&name, listed), "kept": provider.models}))
            }
            RequestBody::ModelsSet { provider, models } => {
                let mut config = self.shared.config.write().unwrap();
                config.providers.get_mut(&provider).with_context(|| format!("unknown_provider: {provider}"))?.models = models;
                config.save(&self.shared.paths)?;
                Ok(Value::Null)
            }
            RequestBody::RoleList { session } => {
                let config = self.shared.config.read().unwrap().clone();
                match session {
                    Some(session) => {
                        let (roles, origin) = self.session(&session)?.roles(&config.roles);
                        Ok(json!({"developer_efforts": roles.developer_choices().1, "efforts": Self::efforts_of(&roles), "roles": roles, "origin": origin, "team": config.chain.team}))
                    }
                    None => Ok(json!({"developer_efforts": config.roles.developer_choices().1, "efforts": Self::efforts_of(&config.roles), "roles": config.roles, "team": config.chain.team})),
                }
            }
            RequestBody::RoleSet { role, model, effort, effort_mode, session, scope } => {
                let role = crate::config::role_name(&role).with_context(|| format!("unknown_role: {role}"))?;
                if let Some(mode) = &effort_mode {
                    anyhow::ensure!(crate::config::EFFORT_MODES.contains(&mode.as_str()), "unknown_effort_mode: {mode}");
                    // The lead picks the effort of those it starts; nobody picks its own, nor that of a model alone.
                    anyhow::ensure!(matches!(role, "developer" | "reviewer" | "integrator") || mode == "only", "effort_mode_not_for_this_role: only the efforts of the developer, the reviewer and the integrator can be left to the lead");
                }
                let mode = effort_mode;
                if let Some(model) = &model {
                    crate::config::split_model(model)?;
                    self.shared.providers.read().unwrap().resolve(model)?;
                }
                let scope = scope.unwrap_or_else(|| if session.is_some() { "session".into() } else { "global".into() });
                match (scope.as_str(), &session) {
                    ("session", Some(session)) => self.session(session)?.set_role(role, model, effort, mode)?,
                    ("project", Some(session)) => crate::project::save_role(&self.session(session)?.cwd(), role, model, effort, mode)?,
                    ("global", _) => {
                        let mut config = self.shared.config.write().unwrap();
                        let roles = &mut config.roles;
                        let empty = crate::config::Role::default;
                        let target = match role {
                            "lead" => &mut roles.lead,
                            "developer" => &mut roles.developer,
                            "reviewer" => roles.reviewer.get_or_insert_with(empty),
                            "integrator" => roles.integrator.get_or_insert_with(empty),
                            "summary" => roles.summary.get_or_insert_with(empty),
                            _ => roles.solo.get_or_insert_with(empty),
                        };
                        crate::config::set_role(target, role, model, effort, mode);
                        config.save(&self.shared.paths)?;
                    }
                    ("session" | "project", None) => bail!("no_session: this scope needs a session"),
                    (other, _) => bail!("unknown_scope: {other}"),
                }
                let config = self.shared.config.read().unwrap().clone();
                match session {
                    Some(session) => {
                        let (roles, origin) = self.session(&session)?.roles(&config.roles);
                        Ok(json!({"developer_efforts": roles.developer_choices().1, "efforts": Self::efforts_of(&roles), "roles": roles, "origin": origin, "scope": scope}))
                    }
                    None => Ok(json!({"developer_efforts": config.roles.developer_choices().1, "efforts": Self::efforts_of(&config.roles), "roles": config.roles, "scope": scope})),
                }
            }
            RequestBody::Go { session } => Ok(json!({"started": self.session(&session)?.go()})),
            RequestBody::Unqueue { session, message } => Ok(json!({"removed": self.session(&session)?.unqueue(message)})),
            RequestBody::Stop { session } => Ok(json!({"stopped": self.session(&session)?.stop()})),
            RequestBody::SetMode { session, mode } => {
                self.session(&session)?.set_mode(mode);
                Ok(Value::Null)
            }
            RequestBody::SetFolder { session, cwd } => {
                let cwd = cwd.canonicalize().with_context(|| format!("{}", cwd.display()))?;
                if !cwd.is_dir() {
                    bail!("{} is not a folder", cwd.display());
                }
                if !self.shared.config.read().unwrap().is_allowed(&cwd) {
                    bail!("folder_not_authorized: {}", cwd.display());
                }
                self.session(&session)?.set_folder(cwd.clone())?;
                Ok(json!({"cwd": cwd}))
            }
            RequestBody::RemoveSession { session } => {
                let removed = self.sessions.lock().unwrap().remove(&session).with_context(|| format!("unknown_session: {session}"))?;
                removed.stop();
                if let Some(follow) = follows.remove(&session) {
                    follow.abort();
                }
                // The turn under way is given the time to stop: it would
                // otherwise write into the folder while it is being deleted.
                let patience = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                while removed.info().working && tokio::time::Instant::now() < patience {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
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
            RequestBody::ListProjects => {
                let roots = self.shared.config.read().unwrap().allowed_roots();
                Ok(json!({"projects": crate::remote::projects(&roots)}))
            }
            RequestBody::SiteSet { bind, port, public_url } => crate::site::set(self, bind, port, public_url).await,
            RequestBody::Notifications { after, follow } => {
                let (kept, mut live) = self.shared.news.follow(after.unwrap_or(0));
                const FOLLOW: &str = "\u{0}notifications";
                match follow {
                    Some(true) => {
                        let out = out.clone();
                        let task = tokio::spawn(async move {
                            loop {
                                match live.recv().await {
                                    Ok(notification) => push(&out, &ServerMessage::Notification { notification }),
                                    // Far behind: the screen asks again for what it missed.
                                    Err(RecvError::Lagged(_)) => {}
                                    Err(RecvError::Closed) => break,
                                }
                            }
                        });
                        if let Some(old) = follows.insert(FOLLOW.into(), task) {
                            old.abort();
                        }
                    }
                    Some(false) => {
                        if let Some(old) = follows.remove(FOLLOW) {
                            old.abort();
                        }
                    }
                    None => {}
                }
                Ok(json!({"notifications": kept}))
            }
            RequestBody::WatchList => {
                let mut watches: Vec<Value> = Vec::new();
                for session in self.sessions() {
                    let info = session.info();
                    for watch in session.watches() {
                        let mut entry = serde_json::to_value(&watch)?;
                        entry["session"] = json!(info.id);
                        entry["title"] = json!(info.title);
                        watches.push(entry);
                    }
                }
                watches.sort_by_key(|w| w["due"].as_u64());
                Ok(json!({"watches": watches, "now": crate::journal::now_ms()}))
            }
            RequestBody::WatchCancel { session, watch } => Ok(json!({"cancelled": self.session(&session)?.unwatch(watch)})),
            RequestBody::RemoteStatus => crate::remote::host::status(self),
            RequestBody::RemoteOpen { bind, port, address } => crate::remote::host::open(self, true, crate::remote::host::Listen { bind, port, address }).await,
            RequestBody::RemoteClose => crate::remote::host::close(self),
            RequestBody::RemotePair { name } => crate::remote::host::pair(self, name).await,
            RequestBody::RemoteRevoke { device } => crate::remote::host::revoke(self, &device),
            RequestBody::Shutdown => {
                self.shutdown.cancel();
                Ok(Value::Null)
            }
        }
    }
}
