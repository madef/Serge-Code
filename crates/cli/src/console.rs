//! The terminal screen: a client of the service like any other.

use crate::render::Renderer;
use crate::{session_line, sessions};
use anyhow::Result;
use rustyline::error::ReadlineError;
use rustyline::ExternalPrinter;
use serge_code_core::client::{connect_or_start, Client, Events};
use serge_code_core::config::Paths;
use serge_code_core::i18n::{t, Lang, Msg};
use serge_code_core::protocol::{EndReason, EventKind, Mode, RequestBody, ServerMessage, SessionInfo, Upload};
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use tokio::sync::mpsc::{self, UnboundedReceiver};

enum Input {
    Line(String),
    Interrupt,
    Eof,
}

/// Where lines go: above the prompt in a terminal, plain output otherwise.
enum Out {
    Printer(Box<dyn ExternalPrinter + Send>),
    Plain,
}

impl Out {
    fn line(&mut self, text: &str) {
        match self {
            Out::Printer(printer) => {
                let _ = printer.print(format!("{text}\n"));
            }
            Out::Plain => println!("{text}"),
        }
    }
}

fn start_input(lang: Lang, skills: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> Result<(UnboundedReceiver<Input>, Out)> {
    let (tx, rx) = mpsc::unbounded_channel();
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        // Tab lists what can be typed: the commands, then what each one takes.
        let config = rustyline::Config::builder().completion_type(rustyline::CompletionType::List).build();
        let mut editor: rustyline::Editor<crate::complete::Complete, rustyline::history::DefaultHistory> = rustyline::Editor::with_config(config)?;
        editor.set_helper(Some(crate::complete::Complete { lang, skills }));
        let printer = editor.create_external_printer()?;
        std::thread::spawn(move || loop {
            let input = match editor.readline("› ") {
                Ok(line) => {
                    let _ = editor.add_history_entry(line.as_str());
                    Input::Line(line)
                }
                Err(ReadlineError::Interrupted) => Input::Interrupt,
                Err(_) => Input::Eof,
            };
            let eof = matches!(input, Input::Eof);
            if tx.send(input).is_err() || eof {
                break;
            }
        });
        Ok((rx, Out::Printer(Box::new(printer))))
    } else {
        // Piped input: one message per line, then wait for the work to end.
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(|l| l.ok()) {
                if tx.send(Input::Line(line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Input::Eof);
        });
        Ok((rx, Out::Plain))
    }
}

struct Console {
    client: Client,
    out: Out,
    lang: Lang,
    color: bool,
    renderer: Renderer,
    cwd: PathBuf,
    mode: Mode,
    session: Option<String>,
    /// A message kept while the user is asked to authorize the folder.
    pending: Option<String>,
    listed: Vec<SessionInfo>,
    /// Work was asked for and its end has not been seen yet.
    expecting: bool,
    paths: Paths,
    /// Set when the screen is attached to a remote host: its fingerprint.
    remote: Option<String>,
    projects: Vec<PathBuf>,
    /// Models chosen with /model before the session exists: applied when it starts.
    pending_roles: Vec<(String, Option<String>, Option<String>)>,
    /// `/worktree` typed before the first message: the session moves into its worktree as soon as it exists.
    pending_worktree: bool,
    /// A new connection asked by /connect, taken by the main loop: the
    /// client, its events, the host's fingerprint and its address.
    swap: Option<(Client, Events, String, String)>,
    /// How to reach the service again when the connection drops.
    link: Link,
}

#[derive(Clone)]
enum Link {
    Local,
    Remote { address: String },
}

fn host_name() -> String {
    std::fs::read_to_string("/etc/hostname").map(|n| n.trim().to_string()).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "serge-code".into())
}

/// The lines that describe remote access on a host, for `/remote` and `serge-code remote`.
/// The state of remote access, then what can be typed next: `command` is
/// how it is typed here, `serge-code remote` in a shell or `/remote` in the console.
pub fn remote_lines(lang: Lang, status: &serde_json::Value, command: &str) -> Vec<String> {
    let mut lines = remote_state(lang, status);
    let next = if status["open"].as_bool().unwrap_or(false) { Msg::RemoteNext } else { Msg::RemoteNextOpen };
    lines.push(format!("{command} …  {}", t(lang, next)));
    lines
}

/// The state of the follow-up site and how to change it.
pub fn site_lines(lang: Lang, site: &serde_json::Value, command: &str) -> Vec<String> {
    if !site["enabled"].as_bool().unwrap_or(false) {
        return vec![t(lang, Msg::SiteOff).to_string()];
    }
    let bind = site["bind"].as_str().unwrap_or("");
    let mut lines = vec![format!("{} http://{}:{}", t(lang, Msg::SiteAt), if bind == "0.0.0.0" { "127.0.0.1" } else { bind }, site["port"])];
    if let Some(public) = site["public_url"].as_str() {
        lines.push(format!("  {} {public}", t(lang, Msg::SitePublic)));
    }
    lines.push(t(lang, if site["local_only"].as_bool().unwrap_or(true) { Msg::SiteLocalOnly } else { Msg::SiteOpenNetworks }).to_string());
    lines.push(format!("{command} …  {}", t(lang, Msg::SiteUsage)));
    lines
}

/// The value that follows an option in a line of words.
pub fn option_of(words: &[&str], name: &str) -> Option<String> {
    words.iter().position(|w| *w == name).and_then(|at| words.get(at + 1)).map(|v| v.to_string())
}

fn remote_state(lang: Lang, status: &serde_json::Value) -> Vec<String> {
    let mut lines = Vec::new();
    if status["open"].as_bool().unwrap_or(false) {
        lines.push(format!("{} {}:{}", t(lang, Msg::RemoteOpen), status["bind"].as_str().unwrap_or(""), status["port"]));
        lines.extend(address_lines(lang, status));
    } else {
        lines.push(t(lang, Msg::RemoteClosed).to_string());
    }
    lines.push(format!("{} {}", t(lang, Msg::RemoteThisHost), status["fingerprint"].as_str().unwrap_or("")));
    let devices = status["devices"].as_array().cloned().unwrap_or_default();
    if devices.is_empty() {
        lines.push(t(lang, Msg::RemoteNoDevice).to_string());
    }
    for device in devices {
        let live = device["connections"].as_u64().unwrap_or(0);
        let state = if live > 0 { format!("  [{} : {live}]", t(lang, Msg::RemoteConnected)) } else { String::new() };
        lines.push(format!("  {}  {}{state}", device["name"].as_str().unwrap_or(""), device["fingerprint"].as_str().unwrap_or("")));
    }
    lines
}

/// The files named in a message as `@path`: they are read on this machine
/// and sent with the message, wherever the service runs. Also returns the
/// names that look like paths and are not files.
/// Largest file joined to a message: what a model can take, with room to spare.
const MAX_UPLOAD: u64 = 30 * 1024 * 1024;

pub fn uploads_in(text: &str, base: &std::path::Path) -> (Vec<Upload>, Vec<String>) {
    use base64::Engine;
    let (mut uploads, mut missing) = (Vec::new(), Vec::new());
    for token in text.split_whitespace().filter(|t| t.starts_with('@') && t.len() > 1) {
        let raw = token[1..].trim_end_matches([',', ';', ')', '?', '!']);
        let path = match raw.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            // A relative path is read from the folder the user is working in.
            None => base.join(raw),
        };
        // A regular file of a size that can be sent; anything else (a device, a
        // pipe, a file of gigabytes) is never opened.
        let sendable = std::fs::metadata(&path).map(|m| m.is_file() && m.len() <= MAX_UPLOAD).unwrap_or(false);
        match std::fs::read(&path).ok().filter(|_| sendable) {
            Some(bytes) => {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| raw.to_string());
                uploads.push(Upload { name, media_type: None, data: base64::engine::general_purpose::STANDARD.encode(bytes) });
            }
            // `@word` that is not a file is just text, unless it looks like a path.
            None if raw.contains('/') || raw.contains('.') => missing.push(raw.to_string()),
            None => {}
        }
    }
    (uploads, missing)
}

/// One model of a provider's list: its number, what is known of it, and whether it is kept.
pub fn model_line(lang: Lang, index: usize, model: &serde_json::Value, kept: &[&str]) -> String {
    let id = model["id"].as_str().unwrap_or("");
    let mark = if kept.contains(&id) { "✓" } else { " " };
    let price = match (model["input"].as_f64(), model["output"].as_f64()) {
        (Some(input), Some(output)) => format!("  ${input} / ${output}"),
        _ => String::new(),
    };
    let context = model["context"].as_u64().map(|c| format!("  {} jetons", serge_code_core::i18n::number(lang, c))).unwrap_or_default();
    let images = match model["images"].as_bool() {
        Some(true) => "  images",
        _ => "",
    };
    format!("{mark}{:>3}. {id}{price}{context}{images}", index + 1)
}

pub fn token_lines(lang: Lang, reply: &serde_json::Value) -> Vec<String> {
    let mut lines = vec![format!("{} {}", t(lang, Msg::RemoteToken), reply["minutes"]), format!("  {}", reply["token"].as_str().unwrap_or(""))];
    lines.extend(address_lines(lang, reply));
    lines.push(format!("{} {}", t(lang, Msg::RemoteCompare), reply["fingerprint"].as_str().unwrap_or("")));
    lines.push(t(lang, Msg::RemoteTokenHow).to_string());
    lines
}

/// Where a device must be pointed, or why no other machine can come yet.
fn address_lines(lang: Lang, reply: &serde_json::Value) -> Vec<String> {
    if reply["local_only"].as_bool().unwrap_or(false) {
        return vec![t(lang, Msg::RemoteLocalOnly).to_string(), format!("  {}", t(lang, Msg::RemoteLocalOnlyHow))];
    }
    let mut lines = vec![t(lang, Msg::RemoteAddresses).to_string()];
    lines.extend(reply["addresses"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).map(|a| format!("  {a}")));
    lines
}

impl Console {
    /// The first lines of a screen: where it is attached and how it sends.
    fn greet(&mut self, status: &serde_json::Value, remote: Option<String>) {
        self.remote = remote;
        if let Some(host) = &self.remote {
            // On a remote host the local folder means nothing: start in its first authorized folder.
            self.cwd = status["folders"][0].as_str().map(PathBuf::from).unwrap_or_default();
            let line = format!("{} {host}", t(self.lang, Msg::ConnectedTo));
            self.out.line(&line);
        }
        // The local address everywhere, unless a public one is set and this screen is remote.
        self.renderer.site = match (&self.remote, status["site"]["public"].as_str()) {
            (Some(_), Some(public)) => Some(public.trim_end_matches('/').to_string()),
            _ => status["site"]["local"].as_str().map(str::to_string),
        };
        let send = if status["send"] == "queue" { Msg::SendQueue } else { Msg::SendDirect };
        let line = format!(
            "Serge Code {} · {} · {} · {}",
            status["version"].as_str().unwrap_or("?"),
            self.cwd.display(),
            status["model"].as_str().unwrap_or("?"),
            t(self.lang, send)
        );
        self.out.line(&line);
        if !status["model_ready"].as_bool().unwrap_or(false) {
            let line = format!("{} {}", t(self.lang, Msg::Error), t(self.lang, Msg::NoKey));
            self.out.line(&line);
        }
        let theirs = status["version"].as_str().unwrap_or("");
        if self.remote.is_none() && theirs != serge_code_core::VERSION {
            let line = format!("{} {theirs} / {}", t(self.lang, Msg::VersionDiffers), serge_code_core::VERSION);
            self.out.line(&line);
        }
    }

    /// The sessions that already exist for the folder the screen was started
    /// in: one of them can be resumed, or a new one started.
    async fn sessions_here(&mut self) {
        let Ok(all) = sessions(&self.client).await else {
            return;
        };
        self.listed = all.into_iter().filter(|s| s.cwd == self.cwd).collect();
        if self.listed.is_empty() {
            return;
        }
        self.say(Msg::SessionsHere);
        for index in 0..self.listed.len().min(8) {
            let line = session_line(self.lang, index, &self.listed[index]);
            self.out.line(&line);
        }
        self.say(Msg::SessionsHereHint);
    }

    /// Opens a new connection to the same service and follows the current
    /// session again from the last event this screen saw.
    async fn reconnect(&mut self) -> Result<Events> {
        let (client, events) = match self.link.clone() {
            Link::Local => connect_or_start(&self.paths).await?,
            Link::Remote { address } => {
                let connected = serge_code_core::remote::client::connect(&self.paths, &address, None, &host_name()).await?;
                (connected.client, connected.events)
            }
        };
        self.client = client;
        self.renderer.resync();
        self.expecting = false;
        if let Some(session) = self.session.clone() {
            let attached = self.client.request(RequestBody::Attach { session, after_seq: self.renderer.last_seq }).await;
            if matches!(&attached, Err(error) if error.to_string().starts_with("unknown_session")) {
                self.session = None;
                self.renderer = Renderer::new(self.lang, self.color);
                self.say(Msg::SessionGone);
            } else {
                attached?;
            }
        }
        Ok(events)
    }

    fn say(&mut self, msg: Msg) {
        let text = t(self.lang, msg);
        self.out.line(text);
    }

    async fn leave_session(&mut self) {
        if let Some(session) = self.session.take() {
            let _ = self.client.request(RequestBody::Detach { session }).await;
        }
        let site = self.renderer.site.take();
        self.renderer = Renderer::new(self.lang, self.color);
        self.renderer.site = site;
        self.expecting = false;
    }

    async fn message(&mut self, text: String) -> Result<()> {
        if self.session.is_none() {
            let created = self.client.request(RequestBody::NewSession { cwd: self.cwd.clone(), mode: Some(self.mode) }).await;
            let reply = match created {
                Ok(reply) => reply,
                Err(error) if error.to_string().starts_with("folder_not_authorized") => {
                    self.out.line(&format!("{}\n  {}", t(self.lang, Msg::AskAuthorize), self.cwd.display()));
                    self.pending = Some(text);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let info: SessionInfo = serde_json::from_value(reply["session"].clone())?;
            self.client.request(RequestBody::Attach { session: info.id.clone(), after_seq: 0 }).await?;
            for (role, model, effort) in std::mem::take(&mut self.pending_roles) {
                self.client.request(RequestBody::RoleSet { role, model, effort, session: Some(info.id.clone()), scope: None }).await?;
            }
            self.session = Some(info.id.clone());
            if std::mem::take(&mut self.pending_worktree) {
                // Before the message leaves: a failure here must not start work in the main tree.
                let reply = self.client.request(RequestBody::Worktree { session: info.id }).await?;
                if let Some(cwd) = reply["cwd"].as_str() {
                    self.cwd = PathBuf::from(cwd);
                }
            }
        }
        let session = self.session.clone().unwrap_or_default();
        let attachments = self.attachments(&text);
        self.renderer.sent(&text);
        let reply = self.client.request(RequestBody::Send { session, text, go: None, attachments }).await?;
        if reply["started"].as_bool().unwrap_or(false) {
            self.expecting = true;
        } else {
            let line = format!("  ⏸ #{} {}", reply["id"], t(self.lang, Msg::QueuedHint));
            self.out.line(&line);
        }
        Ok(())
    }

    fn attachments(&mut self, text: &str) -> Vec<Upload> {
        // On a remote host the folder of the session is over there: files are read from here.
        let base = if self.remote.is_some() { std::env::current_dir().unwrap_or_default() } else { self.cwd.clone() };
        let (uploads, missing) = uploads_in(text, &base);
        for raw in missing {
            let line = format!("{} {raw}", t(self.lang, Msg::NoFile));
            self.out.line(&line);
        }
        uploads
    }

    async fn command(&mut self, command: &str) -> Result<bool> {
        let mut parts = command.split_whitespace();
        let name = parts.next().unwrap_or("");
        let argument = parts.next();
        match name {
            "quit" | "exit" | "q" | "quitter" => return Ok(true),
            "aide" | "help" | "?" => self.say(Msg::Help),
            "new" | "nouveau" => {
                self.leave_session().await;
                self.say(Msg::NewSession);
            }
            "sessions" => {
                self.listed = sessions(&self.client).await?;
                if self.listed.is_empty() {
                    self.say(Msg::NoSessions);
                }
                for index in 0..self.listed.len() {
                    let line = session_line(self.lang, index, &self.listed[index]);
                    self.out.line(&line);
                }
            }
            "load" | "charger" => {
                if self.listed.is_empty() {
                    self.listed = sessions(&self.client).await?;
                }
                let chosen = argument
                    .and_then(|a| a.parse::<usize>().ok().and_then(|n| self.listed.get(n.wrapping_sub(1))).or_else(|| self.listed.iter().find(|s| s.id == a)))
                    .cloned();
                let Some(info) = chosen else {
                    self.say(Msg::LoadUsage);
                    return Ok(false);
                };
                self.leave_session().await;
                self.renderer.replay_until = info.last_seq;
                self.out.line(&format!("— {} {} · {} —", t(self.lang, Msg::SessionOpened), info.id, info.title));
                self.client.request(RequestBody::Attach { session: info.id.clone(), after_seq: 0 }).await?;
                self.cwd = info.cwd.clone();
                self.mode = info.mode;
                self.session = Some(info.id);
            }
            "remove" | "supprimer" => match self.session.clone() {
                Some(session) => {
                    self.client.request(RequestBody::RemoveSession { session }).await?;
                    self.session = None;
                    self.renderer = Renderer::new(self.lang, self.color);
                    self.listed.clear();
                    self.say(Msg::SessionRemoved);
                }
                None => self.say(Msg::NoSession),
            },
            "go" | "send" | "work" => match self.session.clone() {
                Some(session) => {
                    let reply = self.client.request(RequestBody::Go { session }).await?;
                    if reply["started"].as_bool().unwrap_or(false) {
                        self.expecting = true;
                    } else if self.renderer.working {
                        self.say(Msg::QueuedWhileWorking);
                    } else {
                        self.say(Msg::NothingQueued);
                    }
                }
                None => self.say(Msg::NothingQueued),
            },
            "retire" | "unqueue" => match (self.session.clone(), argument.and_then(|a| a.trim_start_matches('#').parse::<u64>().ok())) {
                (Some(session), Some(id)) => {
                    let reply = self.client.request(RequestBody::Unqueue { session, message: id }).await?;
                    if !reply["removed"].as_bool().unwrap_or(false) {
                        self.say(Msg::NothingQueued);
                    }
                }
                _ => self.say(Msg::NothingQueued),
            },
            "mode" => {
                let mode = match argument {
                    Some("plan") => Mode::Plan,
                    Some("auto") => Mode::Auto,
                    _ if self.mode == Mode::Auto => Mode::Plan,
                    _ => Mode::Auto,
                };
                if mode == self.mode && self.session.is_some() {
                    let line = format!("{} {}", t(self.lang, Msg::ModeIs), if mode == Mode::Plan { "plan" } else { "auto" });
                    self.out.line(&line);
                }
                self.mode = mode;
                match self.session.clone() {
                    Some(session) => {
                        self.client.request(RequestBody::SetMode { session, mode }).await?;
                    }
                    None => {
                        let line = format!("{} {}", t(self.lang, Msg::ModeIs), if mode == Mode::Plan { "plan" } else { "auto" });
                        self.out.line(&line);
                    }
                }
            }
            "stop" => self.stop().await?,
            "cout" | "coût" | "cost" => {
                let line = self.renderer.cost_line();
                self.out.line(&line);
            }
            "remote" => {
                let reply = match (argument, parts.next()) {
                    (None, _) | (Some("status" | "etat" | "état"), _) => None,
                    (Some("open"), first) => {
                        // /remote open [--bind IP] [--port N] [--address ADDRESS]
                        let words: Vec<&str> = first.into_iter().chain(parts.by_ref()).collect();
                        let option = |name: &str| option_of(&words, name);
                        let port = match option("--port").map(|p| p.parse::<u16>()) {
                            Some(Ok(port)) => Some(port),
                            Some(Err(_)) => {
                                self.say(Msg::RemoteUsage);
                                return Ok(false);
                            }
                            None => None,
                        };
                        Some(self.client.request(RequestBody::RemoteOpen { bind: option("--bind"), port, address: option("--address") }).await?)
                    }
                    (Some("close"), _) => Some(self.client.request(RequestBody::RemoteClose).await?),
                    (Some("pair"), name) => {
                        let reply = self.client.request(RequestBody::RemotePair { name: name.map(str::to_string) }).await?;
                        for line in token_lines(self.lang, &reply) {
                            self.out.line(&line);
                        }
                        return Ok(false);
                    }
                    (Some("revoke"), Some(device)) => {
                        self.client.request(RequestBody::RemoteRevoke { device: device.to_string() }).await?;
                        self.say(Msg::RemoteRevoked);
                        None
                    }
                    _ => {
                        self.say(Msg::RemoteUsage);
                        return Ok(false);
                    }
                };
                let _ = reply;
                let status = self.client.request(RequestBody::RemoteStatus).await?;
                for line in remote_lines(self.lang, &status, "/remote") {
                    self.out.line(&line);
                }
            }
            "connect" => {
                let Some(address) = argument else {
                    self.say(Msg::ConnectUsage);
                    return Ok(false);
                };
                let token = parts.next();
                match serge_code_core::remote::client::connect(&self.paths, address, token, &host_name()).await {
                    Ok(connected) => {
                        if connected.paired {
                            self.say(Msg::Paired);
                        }
                        self.swap = Some((connected.client, connected.events, connected.host, address.to_string()));
                    }
                    Err(error) if error.downcast_ref::<serge_code_core::remote::client::PairingNeeded>().is_some() => self.say(Msg::PairingNeeded),
                    Err(error) => return Err(error),
                }
            }
            "projets" | "projects" => {
                let reply = self.client.request(RequestBody::ListProjects).await?;
                self.projects = reply["projects"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
                if self.projects.is_empty() {
                    self.say(Msg::NoProjects);
                }
                for index in 0..self.projects.len() {
                    let line = format!("{:>3}. {}", index + 1, self.projects[index].display());
                    self.out.line(&line);
                }
            }
            "cd" | "dossier" => {
                let chosen = argument.and_then(|a| a.parse::<usize>().ok().and_then(|n| self.projects.get(n.wrapping_sub(1)).cloned()).or_else(|| Some(PathBuf::from(a))));
                let Some(path) = chosen else {
                    self.say(Msg::CdUsage);
                    return Ok(false);
                };
                // A path is the host's: on a remote screen it cannot be checked here.
                self.cwd = if self.remote.is_none() { path.canonicalize().unwrap_or(path) } else { path };
                self.leave_session().await;
                let line = format!("{} {}", t(self.lang, Msg::FolderIs), self.cwd.display());
                self.out.line(&line);
            }
            "diff" => match self.session.clone() {
                Some(session) => {
                    let reply = self.client.request(RequestBody::Diff { session }).await?;
                    let (status, diff) = (reply["status"].as_str().unwrap_or(""), reply["diff"].as_str().unwrap_or(""));
                    if status.trim().is_empty() && diff.trim().is_empty() {
                        self.say(Msg::NoDiff);
                    }
                    for line in status.lines().chain(diff.lines()) {
                        let shown = match (self.color, line.as_bytes().first()) {
                            (true, Some(b'+')) if !line.starts_with("+++") => format!("\x1b[32m{line}\x1b[0m"),
                            (true, Some(b'-')) if !line.starts_with("---") => format!("\x1b[31m{line}\x1b[0m"),
                            (true, Some(b'@')) => format!("\x1b[36m{line}\x1b[0m"),
                            _ => line.to_string(),
                        };
                        self.out.line(&shown);
                    }
                }
                None => self.say(Msg::NoSession),
            },
            "worktree" => match self.session.clone() {
                Some(session) => {
                    let reply = self.client.request(RequestBody::Worktree { session }).await?;
                    if let Some(cwd) = reply["cwd"].as_str() {
                        self.cwd = PathBuf::from(cwd);
                    }
                }
                // No session yet: it will start in its worktree.
                None => {
                    self.pending_worktree = true;
                    self.say(Msg::WorktreeForNext);
                }
            },
            "captures" | "capture" => match self.session.clone() {
                Some(session) => {
                    self.client.request(RequestBody::Capture { session }).await?;
                }
                None => self.say(Msg::NoSession),
            },
            "site" => {
                // /site [--bind IP] [--port N] [--public-url ADDRESS]
                let words: Vec<&str> = argument.into_iter().chain(parts.by_ref()).collect();
                let port = match option_of(&words, "--port").map(|p| p.parse::<u16>()) {
                    Some(Ok(port)) => Some(port),
                    Some(Err(_)) => {
                        self.say(Msg::SiteUsage);
                        return Ok(false);
                    }
                    None => None,
                };
                let (bind, public_url) = (option_of(&words, "--bind"), option_of(&words, "--public-url"));
                if self.remote.is_some() && (bind.is_some() || port.is_some() || public_url.is_some()) {
                    // Changing where the host listens is for the host's own screens.
                    let line = format!("{} {}", t(self.lang, Msg::SiteAt), self.renderer.site.clone().unwrap_or_else(|| "—".into()));
                    self.out.line(&line);
                    return Ok(false);
                }
                if self.remote.is_some() {
                    let line = format!("{} {}", t(self.lang, Msg::SiteAt), self.renderer.site.clone().unwrap_or_else(|| "—".into()));
                    self.out.line(&line);
                } else {
                    let site = self.client.request(RequestBody::SiteSet { bind, port, public_url }).await?;
                    for line in site_lines(self.lang, &site, "/site") {
                        self.out.line(&line);
                    }
                }
            }
            "dossiers" | "folders" => {
                let status = self.client.request(RequestBody::Status).await?;
                let folders: Vec<String> = status["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
                if folders.is_empty() {
                    self.say(Msg::NoFolder);
                } else {
                    self.say(Msg::Folders);
                    for folder in folders {
                        self.out.line(&format!("  {folder}"));
                    }
                }
            }
            "autoriser" | "authorize" => {
                // The folder is on the machine of the service: a path typed here names it there.
                let path = match argument {
                    Some(path) => match path.strip_prefix("~/") {
                        Some(rest) if self.remote.is_none() => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
                        _ => PathBuf::from(path),
                    },
                    None => self.cwd.clone(),
                };
                let path = if path.is_absolute() { path } else { self.cwd.join(path) };
                let reply = self.client.request(RequestBody::AuthorizeFolder { path }).await?;
                self.out.line(&format!("{} {}", t(self.lang, Msg::Authorized), reply["path"].as_str().unwrap_or("")));
            }
            "fournisseur" | "fournisseurs" | "provider" | "providers" => match (argument, parts.next()) {
                (Some("retirer" | "remove"), Some(name)) => {
                    self.client.request(RequestBody::ProviderRemove { name: name.to_string() }).await?;
                    self.say(Msg::ProviderRemoved);
                }
                (Some("ajouter" | "add"), _) => self.say(Msg::ProviderAddHow),
                _ => {
                    let reply = self.client.request(RequestBody::ProviderList).await?;
                    for provider in reply["providers"].as_array().into_iter().flatten() {
                        let key = t(self.lang, if provider["has_key"].as_bool().unwrap_or(false) { Msg::ProviderKey } else { Msg::ProviderNoKey });
                        let kept = provider["models"].as_array().map(Vec::len).unwrap_or(0);
                        let line = format!("  {} ({}) · {key} · {} {kept}", provider["name"].as_str().unwrap_or(""), provider["kind"].as_str().unwrap_or(""), t(self.lang, Msg::ModelsKept));
                        self.out.line(&line);
                    }
                    self.say(Msg::ProviderAddHow);
                    self.say(Msg::ModelsHow);
                }
            },
            "modeles" | "modèles" | "models" => {
                let Some(name) = argument else {
                    self.say(Msg::ModelsHow);
                    return Ok(false);
                };
                let reply = self.client.request(RequestBody::ProviderModels { name: name.to_string() }).await?;
                let models: Vec<serde_json::Value> = reply["models"].as_array().cloned().unwrap_or_default();
                match parts.next() {
                    Some(choice) => {
                        let wanted: Vec<String> = if matches!(choice, "tout" | "all") {
                            models.iter().filter_map(|m| m["id"].as_str().map(str::to_string)).collect()
                        } else {
                            choice.split(',').filter_map(|n| n.trim().parse::<usize>().ok()).filter_map(|n| models.get(n.wrapping_sub(1))).filter_map(|m| m["id"].as_str().map(str::to_string)).collect()
                        };
                        let line = format!("{} {}", t(self.lang, Msg::ModelsKept), wanted.join(", "));
                        self.client.request(RequestBody::ModelsSet { provider: name.to_string(), models: wanted }).await?;
                        self.out.line(&line);
                    }
                    None => {
                        let kept: Vec<&str> = reply["kept"].as_array().into_iter().flatten().filter_map(|k| k.as_str()).collect();
                        for (index, model) in models.iter().enumerate() {
                            let line = model_line(self.lang, index, model, &kept);
                            self.out.line(&line);
                        }
                        self.say(Msg::ModelsHow);
                    }
                }
            }
            "model" | "modele" | "modèle" => {
                // `--projet` records the choice for the project, `--global` for every session;
                // without either, it holds for this session.
                let words: Vec<&str> = argument.into_iter().chain(parts).collect();
                let scope = words.iter().find_map(|w| match *w {
                    "--projet" | "--project" => Some("project"),
                    "--global" => Some("global"),
                    _ => None,
                });
                let words: Vec<&str> = words.into_iter().filter(|w| !w.starts_with("--")).collect();
                let reply = match (words.first(), words.get(1)) {
                    (Some(role), Some(second)) => {
                        // `/model lead high` changes the effort alone.
                        let (model, effort) = if second.contains('/') { (Some(second.to_string()), words.get(2).map(|e| e.to_string())) } else { (None, Some(second.to_string())) };
                        match (&self.session, scope) {
                            // No session yet: the choice waits for it, unless it is a general one.
                            (None, None) => {
                                self.pending_roles.push((role.to_string(), model, effort));
                                self.say(Msg::ModelForNext);
                                return Ok(false);
                            }
                            _ => self.client.request(RequestBody::RoleSet { role: role.to_string(), model, effort, session: self.session.clone(), scope: scope.map(str::to_string) }).await?,
                        }
                    }
                    _ => self.client.request(RequestBody::RoleList { session: self.session.clone() }).await?,
                };
                for (role, value) in reply["roles"].as_object().into_iter().flatten() {
                    let model = match value["model"].as_str().filter(|m| !m.is_empty()) {
                        Some(model) => model.to_string(),
                        None => value["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect::<Vec<_>>().join(", "),
                    };
                    if model.is_empty() {
                        continue;
                    }
                    let effort = value["effort"].as_str().map(|e| format!(" ({e})")).unwrap_or_default();
                    let origin = match reply["origin"][role].as_str() {
                        Some("session") => format!("  ← {}", t(self.lang, Msg::LevelSession)),
                        Some("project") => format!("  ← {}", t(self.lang, Msg::LevelProject)),
                        _ => String::new(),
                    };
                    self.out.line(&format!("  {role:<11} {model}{effort}{origin}"));
                }
                self.say(Msg::ModelUsage);
            }
            "skills" => {
                let skills = self.skills().await?;
                if skills.is_empty() {
                    self.say(Msg::NoSkills);
                }
                for (name, description) in skills {
                    let short: String = description.chars().take(110).collect();
                    self.out.line(&format!("  /{name}  {short}"));
                }
            }
            // Not a command: a skill started by its name, if there is one.
            other => {
                if self.skills().await?.iter().any(|(name, _)| name == other) {
                    self.message(format!("/{command}")).await?;
                } else {
                    self.say(Msg::UnknownCommand);
                }
            }
        }
        Ok(false)
    }

    async fn skills(&self) -> Result<Vec<(String, String)>> {
        let reply = self.client.request(RequestBody::ListSkills { cwd: self.cwd.clone() }).await?;
        Ok(reply["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| (s["name"].as_str().unwrap_or("").to_string(), s["description"].as_str().unwrap_or("").to_string()))
            .collect())
    }

    async fn stop(&mut self) -> Result<()> {
        let stopped = match self.session.clone() {
            Some(session) => self.client.request(RequestBody::Stop { session }).await?["stopped"].as_bool().unwrap_or(false),
            None => false,
        };
        self.say(if stopped { Msg::Stopping } else { Msg::NothingRunning });
        Ok(())
    }

    /// Handles one line typed by the user. Returns true to leave.
    async fn line(&mut self, line: String) -> Result<bool> {
        let text = line.trim();
        if text.is_empty() {
            return Ok(false);
        }
        if let Some(pending) = self.pending.take() {
            if matches!(text.to_lowercase().as_str(), "o" | "oui" | "y" | "yes") {
                let reply = self.client.request(RequestBody::AuthorizeFolder { path: self.cwd.clone() }).await?;
                self.out.line(&format!("{} {}", t(self.lang, Msg::Authorized), reply["path"].as_str().unwrap_or("")));
                self.message(pending).await?;
            } else {
                self.say(Msg::NotAuthorized);
            }
            return Ok(false);
        }
        if let (Some((question, options)), Some(session)) = (self.renderer.question.clone(), self.session.clone()) {
            match options {
                // An authorization: yes or no; anything else is an ordinary line.
                None => {
                    let allow = match text.to_lowercase().as_str() {
                        "o" | "oui" | "y" | "yes" => Some(true),
                        "n" | "non" | "no" => Some(false),
                        _ => None,
                    };
                    if allow.is_some() {
                        let reply = self.client.request(RequestBody::Answer { session, question, allow, text: None }).await?;
                        if reply["answered"] == false {
                            // Someone else answered, or the work stopped: nothing waits any more.
                            self.renderer.forget_question(question);
                            self.say(Msg::QuestionGone);
                        }
                        return Ok(false);
                    }
                }
                // A question of the model: the line is the answer, a number picks a suggestion.
                Some(options) if !text.starts_with('/') => {
                    let answer = text.parse::<usize>().ok().and_then(|n| options.get(n.wrapping_sub(1))).cloned().unwrap_or_else(|| text.to_string());
                    let reply = self.client.request(RequestBody::Answer { session, question, allow: None, text: Some(answer) }).await?;
                    if reply["answered"] != false {
                        return Ok(false);
                    }
                    // The question no longer waits: the line is an ordinary message.
                    self.renderer.forget_question(question);
                }
                Some(_) => {}
            }
        }
        if let Some(command) = text.strip_prefix('/') {
            return self.command(command).await;
        }
        self.message(text.to_string()).await?;
        Ok(false)
    }

    fn render(&mut self, message: &ServerMessage) {
        let ours = match message {
            ServerMessage::Event { session, .. } | ServerMessage::Delta { session, .. } => Some(session) == self.session.as_ref(),
            ServerMessage::Reply { .. } => false,
        };
        if !ours {
            return;
        }
        for line in self.renderer.handle(message) {
            self.out.line(&line);
        }
        if matches!(message, ServerMessage::Event { event, .. } if matches!(event.kind, EventKind::TurnEnded { .. })) {
            // A queued follow-up starts by itself after a finished turn.
            self.expecting = !self.renderer.queued.is_empty() && self.expecting;
        }
    }
}

pub async fn run(paths: Paths, plan: bool) -> Result<()> {
    let (client, events) = connect_or_start(&paths).await?;
    screen(paths, client, events, None, Link::Local, plan).await
}

/// The console attached to a remote host: pairs first when a token is given
/// or asked for.
pub async fn run_remote(paths: Paths, address: String, token: Option<String>, name: Option<String>, plan: bool) -> Result<()> {
    let name = name.unwrap_or_else(host_name);
    let lang = Lang::detect(None);
    let connected = match serge_code_core::remote::client::connect(&paths, &address, token.as_deref(), &name).await {
        Err(error) if error.downcast_ref::<serge_code_core::remote::client::PairingNeeded>().is_some() => {
            eprint!("{}", t(lang, Msg::AskToken));
            let mut typed = String::new();
            std::io::stdin().read_line(&mut typed)?;
            serge_code_core::remote::client::connect(&paths, &address, Some(typed.trim()), &name).await?
        }
        other => other?,
    };
    if connected.paired {
        println!("{}", t(lang, Msg::Paired));
    }
    screen(paths, connected.client, connected.events, Some(connected.host), Link::Remote { address }, plan).await
}

async fn screen(paths: Paths, client: Client, mut events: Events, remote: Option<String>, link: Link, plan: bool) -> Result<()> {
    client.request(RequestBody::Hello { client: "console".into(), version: serge_code_core::VERSION.into() }).await?;
    let status = client.request(RequestBody::Status).await?;
    let lang = Lang::detect(status["language"].as_str());
    let color = std::io::stdout().is_terminal();
    // The skills of this folder complete with Tab like the commands.
    let known: Vec<String> = client
        .request(RequestBody::ListSkills { cwd: std::env::current_dir().unwrap_or_default() })
        .await
        .ok()
        .and_then(|reply| reply["skills"].as_array().map(|list| list.iter().filter_map(|s| s["name"].as_str().map(str::to_string)).collect()))
        .unwrap_or_default();
    let (mut input, out) = start_input(lang, std::sync::Arc::new(std::sync::Mutex::new(known)))?;
    let mut console = Console {
        client,
        out,
        lang,
        color,
        renderer: Renderer::new(lang, color),
        cwd: std::env::current_dir()?,
        mode: if plan { Mode::Plan } else { Mode::Auto },
        session: None,
        pending: None,
        listed: Vec::new(),
        expecting: false,
        paths,
        remote: None,
        projects: Vec::new(),
        pending_roles: Vec::new(),
        pending_worktree: false,
        swap: None,
        link,
    };
    console.greet(&status, remote);
    console.sessions_here().await;
    let (mut input_open, mut leaving) = (true, false);
    loop {
        if leaving && !console.renderer.working && !console.expecting {
            break;
        }
        if let Some((client, fresh, host, address)) = console.swap.take() {
            console.leave_session().await;
            console.client = client;
            console.link = Link::Remote { address };
            events = fresh;
            match console.client.request(RequestBody::Status).await {
                Ok(status) => {
                    console.greet(&status, Some(host));
                    console.sessions_here().await;
                }
                Err(error) => console.out.line(&format!("{} {error:#}", t(lang, Msg::Error))),
            }
        }
        tokio::select! {
            typed = input.recv(), if input_open => match typed {
                Some(Input::Line(line)) => match console.line(line).await {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) => console.out.line(&format!("{} {error:#}", t(lang, Msg::Error))),
                },
                Some(Input::Interrupt) => {
                    if console.renderer.working {
                        if let Err(error) = console.stop().await {
                            console.out.line(&format!("{} {error:#}", t(lang, Msg::Error)));
                        }
                    } else {
                        console.say(Msg::InterruptHint);
                    }
                }
                Some(Input::Eof) | None => {
                    input_open = false;
                    leaving = true;
                }
            },
            message = events.recv() => match message {
                Some(message) => console.render(&message),
                // The service restarted, or the network dropped: come back by
                // ourselves and pick the session up where the journal says.
                None => {
                    console.say(Msg::Reconnecting);
                    let mut wait = 1;
                    let mut quit = false;
                    events = loop {
                        if let Ok(fresh) = console.reconnect().await {
                            break fresh;
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
                            typed = input.recv(), if input_open => match typed {
                                Some(Input::Line(line)) if !matches!(line.trim(), "/quit" | "/q" | "/exit" | "/quitter") => {}
                                _ => {
                                    quit = true;
                                    let (_, closed) = tokio::sync::mpsc::unbounded_channel();
                                    break closed;
                                }
                            },
                        }
                        wait = (wait * 2).min(15);
                    };
                    if quit {
                        break;
                    }
                    console.say(Msg::Reconnected);
                }
            },
        }
    }
    if std::io::stdin().is_terminal() {
        console.say(Msg::Bye);
    }
    // The input thread may still be waiting for a key: leave without it.
    std::process::exit(0);
}

async fn until_end(events: &mut Events, renderer: &mut Renderer, json: bool) -> Option<EndReason> {
    while let Some(message) = events.recv().await {
        if json {
            // One JSON document per line, as the service sends them: for scripts.
            if let Ok(line) = serde_json::to_string(&message) {
                println!("{line}");
            }
        } else {
            for line in renderer.handle(&message) {
                println!("{line}");
            }
        }
        if let ServerMessage::Event { event, .. } = &message {
            if let EventKind::TurnEnded { reason, .. } = event.kind {
                return Some(reason);
            }
        }
    }
    None
}

/// One request, without a prompt: for scripts and for the benchmark.
pub async fn run_once(paths: Paths, prompt: String, cwd: PathBuf, plan: bool, json: bool) -> Result<i32> {
    let (client, mut events) = connect_or_start(&paths).await?;
    let status = client.request(RequestBody::Status).await?;
    let lang = Lang::detect(status["language"].as_str());
    let mode = if plan { Mode::Plan } else { Mode::Auto };
    let reply = match client.request(RequestBody::NewSession { cwd, mode: Some(mode) }).await {
        Ok(reply) => reply,
        Err(error) if error.to_string().starts_with("folder_not_authorized") => {
            eprintln!("{}", t(lang, Msg::FolderHint));
            return Ok(2);
        }
        Err(error) => return Err(error),
    };
    let info: SessionInfo = serde_json::from_value(reply["session"].clone())?;
    client.request(RequestBody::Attach { session: info.id.clone(), after_seq: 0 }).await?;
    let mut renderer = Renderer::new(lang, std::io::stdout().is_terminal());
    renderer.sent(&prompt);
    let (attachments, _missing) = uploads_in(&prompt, &std::env::current_dir().unwrap_or_default());
    client.request(RequestBody::Send { session: info.id, text: prompt, go: Some(true), attachments }).await?;
    Ok(match until_end(&mut events, &mut renderer, json).await {
        Some(EndReason::Done) => 0,
        Some(_) => 1,
        None => {
            eprintln!("{}", t(lang, Msg::ServiceGone));
            1
        }
    })
}
