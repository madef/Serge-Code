//! The terminal screen: a client of the service like any other.

use crate::render::Renderer;
use crate::{session_line, sessions};
use anyhow::Result;
use crate::render::Paint;
use crate::tui::{Answer, Dialog, FromUi, Status, ToUi, Tui, TITLE, USER};
use tokio::sync::mpsc::UnboundedSender;
use serge_code_core::client::{connect_or_start, Client, Events};
use serge_code_core::config::Paths;
use serge_code_core::i18n::{t, Lang, Msg};
use serge_code_core::protocol::{EndReason, EventKind, Mode, Notification, RequestBody, ServerMessage, SessionInfo, Upload};
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use tokio::sync::mpsc::{self, UnboundedReceiver};

enum Input {
    Line(String),
    /// The answer to a question of the console itself.
    Answer(Answer),
    Interrupt,
    /// The input is over (a pipe that ends): leave once the work is done.
    Eof,
    /// The user leaves now.
    Quit,
}

/// Where lines go: the full-screen console in a terminal, plain output otherwise.
enum Out {
    Screen(UnboundedSender<ToUi>),
    Plain,
}

impl Out {
    fn line(&mut self, text: &str) {
        match self {
            // What the console says itself is plain text, not the Markdown of a model.
            Out::Screen(screen) => {
                let lines = text.split('\n').map(|line| if line.is_empty() || line.starts_with(crate::tui::TAG) { line.to_string() } else { format!("{}{line}", crate::tui::NOTE) }).collect();
                let _ = screen.send(ToUi::Lines(lines));
            }
            // The marks of the screen mean nothing in a pipe.
            Out::Plain => println!("{}", crate::tui::plain(text)),
        }
    }

    /// A line of the session itself: what the model wrote, the detail of its work.
    fn session(&mut self, text: &str) {
        match self {
            // A line may hold several: a mark at its start holds for each of them.
            Out::Screen(screen) => {
                let mark = if text.starts_with(crate::tui::TAG) { text.chars().take(2).collect::<String>() } else { String::new() };
                let lines = text.split('\n').enumerate().map(|(index, line)| if index == 0 { line.to_string() } else { format!("{mark}{line}") }).collect();
                let _ = screen.send(ToUi::Lines(lines));
            }
            Out::Plain => println!("{text}"),
        }
    }

    fn screen(&self) -> Option<&UnboundedSender<ToUi>> {
        match self {
            Out::Screen(screen) => Some(screen),
            Out::Plain => None,
        }
    }
}

/// What the console does once its own question is answered.
enum Pending {
    RemoveSession(String),
    RemoteClose,
    RemoteRevoke(String),
    /// The name of the device a pairing token is for.
    PairName,
    /// The first line is "a new session"; the others are these.
    PickSession(Vec<SessionInfo>),
    /// The sessions the notifications listed come from.
    PickNotification(Vec<String>),
    PickProject(Vec<PathBuf>),
    PickDevice(Vec<String>),
    /// Authorize the folder, then send the message that was waiting.
    AuthorizeAndSend(String),
    /// The providers: the first line adds one, the others are these (name, kind).
    ProviderMenu(Vec<(String, String)>),
    /// What to do with a provider that exists: its models, its key, remove it.
    ProviderAction(String, String),
    ProviderKind(Vec<String>),
    ProviderAddress(String),
    ProviderKey { name: String, kind: String, base_url: Option<String> },
    ProviderNewKey(String),
    /// The token of a connector, typed hidden.
    McpToken(String),
    ProviderModels { name: String, ids: Vec<String> },
    ProviderRemove(String),
    RoleRole(Vec<String>),
    RoleModel { role: String, models: Vec<String> },
    RoleEffort { role: String, model: String, efforts: Vec<Option<String>> },
    RoleScope { role: String, model: String, effort: Option<String> },
    /// How the effort chosen for the developer is meant: always, at most, at least.
    RoleMode { role: String, model: String, effort: String },
}

/// The effort of a role as the console carries it: "high" (always), "<=high"
/// (at most), ">=high" (at least), "auto" (the lead picks freely). Returns
/// the effort and how it is meant, as the service takes them.
fn effort_parts(effort: Option<String>) -> (Option<String>, Option<String>) {
    match effort.as_deref() {
        Some("auto") => (None, Some("auto".into())),
        Some(text) if text.starts_with("<=") => (Some(text[2..].to_string()), Some("at_most".into())),
        Some(text) if text.starts_with(">=") => (Some(text[2..].to_string()), Some("at_least".into())),
        _ => (effort, None),
    }
}

/// "high", "≤ high", "≥ high", "auto": the effort of a role as it is shown.
fn effort_shown(value: &serde_json::Value) -> String {
    let effort = value["effort"].as_str().unwrap_or("");
    match value["effort_mode"].as_str() {
        Some("auto") => " (auto)".into(),
        Some("at_most") => format!(" (≤ {effort})"),
        Some("at_least") => format!(" (≥ {effort})"),
        _ if effort.is_empty() => String::new(),
        _ => format!(" ({effort})"),
    }
}

/// Opens the input and the output of a screen: the full-screen console in
/// a terminal, lines in and lines out otherwise. The task returned ends once
/// the terminal has been given back.
fn start_input(lang: Lang, mouse: bool) -> Result<(UnboundedReceiver<Input>, Out, Option<tokio::task::JoinHandle<()>>)> {
    let (tx, rx) = mpsc::unbounded_channel();
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let screen = Tui::start(lang, mouse)?;
        let (to_screen, from_console) = mpsc::unbounded_channel();
        let (to_console, mut from_screen) = mpsc::unbounded_channel();
        let running = tokio::spawn(screen.run(from_console, to_console));
        tokio::spawn(async move {
            while let Some(typed) = from_screen.recv().await {
                let input = match typed {
                    FromUi::Line(line) => Input::Line(line),
                    FromUi::Answer(answer) => Input::Answer(answer),
                    FromUi::Interrupt => Input::Interrupt,
                    FromUi::Quit => Input::Quit,
                };
                if tx.send(input).is_err() {
                    break;
                }
            }
        });
        Ok((rx, Out::Screen(to_screen), Some(running)))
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
        Ok((rx, Out::Plain, None))
    }
}

struct Console {
    client: Client,
    out: Out,
    lang: Lang,
    paint: Paint,
    renderer: Renderer,
    /// A question of the console itself, and what to do with its answer.
    ask: Option<(Dialog, Pending)>,
    /// What the status line last showed, and the text last shown as being written.
    shown: (Status, String),
    version: String,
    /// The model the service uses when the session says nothing else.
    model: String,
    cwd: PathBuf,
    mode: Mode,
    session: Option<String>,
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
    /// The last notification of the service this screen knows of.
    told: u64,
    /// What other sessions told since the notifications were last read.
    unread: Vec<Notification>,
    /// The watches last listed by /watch: the session and the number of each.
    watched: Vec<(String, u64)>,
}

/// "done" and the like, in the words of the user.
fn told_word(lang: Lang, what: &str) -> &'static str {
    match (what, lang) {
        ("done", Lang::Fr) => "terminé",
        ("done", Lang::En) => "done",
        ("failed", Lang::Fr) => "en échec",
        ("failed", Lang::En) => "failed",
        ("asking", Lang::Fr) => "pose une question",
        ("asking", Lang::En) => "asks a question",
        (_, Lang::Fr) => "du nouveau",
        (_, Lang::En) => "news",
    }
}

fn told_title(notification: &Notification) -> String {
    if notification.title.is_empty() { notification.session.clone() } else { notification.title.chars().take(40).collect() }
}

/// "il y a 5 min", "2 h ago".
fn ago(lang: Lang, milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    let span = match seconds {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} j", s / 86_400),
    };
    match lang {
        Lang::Fr => format!("il y a {span}"),
        Lang::En => format!("{} ago", span.replace(" j", " d")),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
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
    let mut lines = remote_state(lang, status, command);
    let next = if status["open"].as_bool().unwrap_or(false) { Msg::RemoteNext } else { Msg::RemoteNextOpen };
    lines.push(format!("{}{command} …  {}", crate::tui::DIM, t(lang, next)));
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
    lines.push(format!("{}{command} …  {}", crate::tui::DIM, t(lang, Msg::SiteUsage)));
    lines
}

/// The value that follows an option in a line of words.
pub fn option_of(words: &[&str], name: &str) -> Option<String> {
    words.iter().position(|w| *w == name).and_then(|at| words.get(at + 1)).map(|v| v.to_string())
}

fn remote_state(lang: Lang, status: &serde_json::Value, command: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if status["open"].as_bool().unwrap_or(false) {
        lines.push(format!("{} {}:{}", t(lang, Msg::RemoteOpen), status["bind"].as_str().unwrap_or(""), status["port"]));
        lines.extend(address_lines(lang, status, command));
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

/// The files a message names: `@path`, or `@"a path with spaces"`.
fn mentions(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        // An `@` inside a word (an e-mail address) names no file.
        let starts_a_word = rest[..at].chars().next_back().map(char::is_whitespace).unwrap_or(true);
        let after = &rest[at + 1..];
        if !starts_a_word {
            rest = after;
        } else if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            if end > 0 {
                found.push(quoted[..end].to_string());
            }
            rest = &quoted[(end + 1).min(quoted.len())..];
        } else {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            let raw = after[..end].trim_end_matches([',', ';', ')', '?', '!']);
            if !raw.is_empty() {
                found.push(raw.to_string());
            }
            rest = &after[end..];
        }
    }
    found
}

/// What was pasted, when it is nothing but the paths of image files (what a
/// file manager or a screenshot tool puts in the clipboard): the same files,
/// written as attachments. Anything else is pasted as it is.
pub fn pasted_images(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = String::new();
    for line in lines {
        let line = line.strip_prefix('\'').and_then(|l| l.strip_suffix('\'')).or_else(|| line.strip_prefix('"').and_then(|l| l.strip_suffix('"'))).unwrap_or(line);
        let path = match line.strip_prefix("file://") {
            Some(address) => percent_decoded(address),
            // A terminal that receives a dropped file escapes its spaces.
            None => line.replace("\\ ", " "),
        };
        let full = match path.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from)?.join(rest),
            None => PathBuf::from(&path),
        };
        let image = matches!(full.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp"));
        if !full.is_absolute() || !image || !full.is_file() || path.contains('"') {
            return None;
        }
        out.push_str(&if path.contains(char::is_whitespace) { format!("@\"{path}\" ") } else { format!("@{path} ") });
    }
    Some(out)
}

fn percent_decoded(address: &str) -> String {
    let bytes = address.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%').then(|| address.get(at + 1..at + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn uploads_in(text: &str, base: &std::path::Path) -> (Vec<Upload>, Vec<String>) {
    use base64::Engine;
    let (mut uploads, mut missing) = (Vec::new(), Vec::new());
    for raw in mentions(text) {
        let raw = raw.as_str();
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

/// What a pairing gives, ready to read: the token, where to point the
/// device, and the fingerprint to compare. `command` is how remote access is
/// typed here. The lines carry the marks of the full-screen console; see
/// [`crate::tui::plain`] for a terminal that prints them as they are.
pub fn token_lines(lang: Lang, reply: &serde_json::Value, command: &str) -> Vec<String> {
    use crate::tui::{DIM, KEY, TITLE};
    let mut lines = vec![format!("{TITLE}{} {} min", t(lang, Msg::RemoteToken), reply["minutes"]), format!("{KEY}    {}", reply["token"].as_str().unwrap_or(""))];
    lines.extend(address_lines(lang, reply, command));
    lines.push(format!("{DIM}{}", t(lang, Msg::RemoteCompare)));
    lines.push(format!("    {}", reply["fingerprint"].as_str().unwrap_or("")));
    lines.push(format!("{DIM}{}", t(lang, Msg::RemoteTokenHow)));
    lines
}

/// Where a device must be pointed, or why no other machine can come yet.
fn address_lines(lang: Lang, reply: &serde_json::Value, command: &str) -> Vec<String> {
    use crate::tui::{DIM, ERROR, KEY};
    if reply["local_only"].as_bool().unwrap_or(false) {
        return vec![format!("{ERROR}{}", t(lang, Msg::RemoteLocalOnly)), format!("{DIM}    {}", t(lang, Msg::RemoteLocalOnlyHow).replace("open --", &format!("{command} open --")))];
    }
    let mut lines = vec![format!("{DIM}{}", t(lang, Msg::RemoteAddresses))];
    lines.extend(reply["addresses"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).map(|a| format!("{KEY}    {a}")));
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
        self.version = status["version"].as_str().unwrap_or("").to_string();
        self.model = status["model"].as_str().unwrap_or("?").to_string();
        let send = if status["send"] == "queue" { Msg::SendQueue } else { Msg::SendDirect };
        // The full-screen console shows all this around the conversation.
        if self.out.screen().is_none() {
            let line = format!("Serge Code {} · {} · {} · {}", self.version, self.cwd.display(), self.model, t(self.lang, send));
            self.out.line(&line);
        } else if status["send"] == "queue" {
            self.say(send);
        }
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
        if self.out.screen().is_some() {
            self.pick_session(self.listed.clone(), Msg::SessionsHere);
            return;
        }
        self.say(Msg::SessionsHere);
        for index in 0..self.listed.len().min(8) {
            let line = session_line(self.lang, index, &self.listed[index]);
            self.out.line(&line);
        }
        self.say(Msg::SessionsHereHint);
    }

    /// Offers sessions to resume, most recent first, after "a new session".
    fn pick_session(&mut self, mut sessions: Vec<SessionInfo>, title: Msg) {
        sessions.sort_by_key(|s| std::cmp::Reverse(s.updated));
        let mut items = vec![(t(self.lang, Msg::PickNew).to_string(), String::new())];
        items.extend(sessions.iter().map(|s| {
            let title = if s.title.is_empty() { s.id.clone() } else { s.title.clone() };
            let state = t(self.lang, if s.working { Msg::StateWorking } else if s.asking { Msg::StateAsking } else if s.queued > 0 { Msg::StateQueued } else { Msg::StateIdle });
            (title, format!("{state} · {}", s.cwd.display()))
        }));
        self.ask(Dialog::Pick { title: t(self.lang, title).trim_end_matches(':').trim().to_string(), items }, Pending::PickSession(sessions));
    }

    /// Opens a session on this screen and replays what it has lived.
    async fn load(&mut self, info: SessionInfo) -> Result<()> {
        // What this session had to tell is read by opening it.
        self.unread.retain(|n| n.session != info.id);
        self.leave_session().await;
        self.clear();
        self.renderer.replay_until = info.last_seq;
        let title = if info.title.is_empty() { info.id.clone() } else { format!("{} · {}", info.id, info.title) };
        self.out.line(&format!("{}{} {title}", if self.paint == Paint::Tags { crate::tui::DIM } else { "" }, t(self.lang, Msg::SessionOpened)));
        self.client.request(RequestBody::Attach { session: info.id.clone(), after_seq: 0 }).await?;
        self.cwd = info.cwd.clone();
        self.mode = info.mode;
        self.session = Some(info.id);
        Ok(())
    }

    async fn change_folder(&mut self, path: PathBuf) {
        // A path is the host's: on a remote screen it cannot be checked here.
        self.cwd = if self.remote.is_none() { path.canonicalize().unwrap_or(path) } else { path };
        self.leave_session().await;
        self.clear();
        let line = format!("{} {}", t(self.lang, Msg::FolderIs), self.cwd.display());
        self.out.line(&line);
    }

    /// Asks for a pairing token and shows it with what to type on the device.
    async fn pair(&mut self, name: Option<String>) -> Result<()> {
        let reply = self.client.request(RequestBody::RemotePair { name }).await?;
        self.out.line("");
        for line in token_lines(self.lang, &reply, "/remote") {
            self.out.line(&line);
        }
        Ok(())
    }

    /// One of two texts, by the language of the screen.
    fn both(&self, fr: &'static str, en: &'static str) -> &'static str {
        crate::commands::pick(self.lang, (fr, en))
    }

    /// Asks for the key of a provider, typed hidden.
    fn ask_key(&mut self, name: String, kind: String, base_url: Option<String>) {
        let title = format!("{} {name}", self.both("Clé d'API de", "API key of"));
        let detail = vec![self.both("Colle-la ici : elle ne s'affiche pas. Elle est enregistrée sur la machine du service, dans un fichier lisible par son seul compte, et ne lui est plus jamais redemandée ni montrée.", "Paste it here: it is not shown. It is stored on the machine of the service, in a file only its account can read, and is never asked for or shown again.").to_string()];
        self.ask(Dialog::Text { title, detail, secret: true }, Pending::ProviderKey { name, kind, base_url });
    }

    /// Records a provider with its key, then offers its models to choose from.
    async fn add_provider(&mut self, name: String, kind: String, key: Option<String>, base_url: Option<String>) -> Result<()> {
        let reply = self.client.request(RequestBody::ProviderAdd { name: name.clone(), kind, key, base_url }).await?;
        if let Some(warning) = reply["warning"].as_str() {
            let line = format!("{}{} {warning}", if self.paint == Paint::Tags { crate::tui::ERROR } else { "" }, t(self.lang, Msg::Error));
            self.out.line(&line);
        }
        let models = reply["models"].as_array().cloned().unwrap_or_default();
        // A key the provider refuses is worth saying plainly: nothing will work with it.
        if reply["warning"].as_str().map(|w| w.contains("refused")).unwrap_or(false) && models.is_empty() {
            let again = self.both("Vérifie la clé, puis recommence : /providers, le fournisseur, « Changer sa clé ».", "Check the key, then try again: /providers, the provider, \"Change its key\".").to_string();
            self.out.line(&again);
            return Ok(());
        }
        let saved = format!("{} {name}", self.both("Fournisseur enregistré :", "Provider saved:"));
        self.out.line(&saved);
        self.offer_models(name, models, None);
        Ok(())
    }

    /// The models a provider offers, to tick the ones kept for the roles.
    async fn choose_models(&mut self, name: String) -> Result<()> {
        let reply = self.client.request(RequestBody::ProviderModels { name: name.clone() }).await?;
        let kept: Vec<String> = reply["kept"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect();
        self.offer_models(name, reply["models"].as_array().cloned().unwrap_or_default(), Some(kept));
        Ok(())
    }

    fn offer_models(&mut self, name: String, models: Vec<serde_json::Value>, kept: Option<Vec<String>>) {
        if models.is_empty() {
            let line = self.both("Sa liste de modèles n'a pas pu être lue : donne un nom avec /model RÔLE fournisseur/modèle.", "Its list of models could not be read: give a name with /model ROLE provider/model.").to_string();
            self.out.line(&line);
            return;
        }
        let ids: Vec<String> = models.iter().map(|m| m["id"].as_str().unwrap_or("").to_string()).collect();
        // Ticked at first: the ones already kept, or the ones whose price is known.
        let ticked = models.iter().map(|m| match &kept {
            Some(kept) => kept.iter().any(|k| Some(k.as_str()) == m["id"].as_str()),
            None => m["known"].as_bool().unwrap_or(false),
        }).collect();
        let items = models
            .iter()
            .map(|m| {
                let price = match (m["input"].as_f64(), m["output"].as_f64()) {
                    (Some(input), Some(output)) => format!("{input} $ / {output} $"),
                    _ => self.both("prix inconnu", "price unknown").to_string(),
                };
                (m["id"].as_str().unwrap_or("").to_string(), price)
            })
            .collect();
        let title = format!("{} {name}", self.both("Modèles à garder pour", "Models to keep for"));
        self.ask(Dialog::Choose { title, items, ticked }, Pending::ProviderModels { name, ids });
    }

    /// Where a choice of model holds: this session, the project, everything.
    fn ask_scope(&mut self, role: String, model: String, effort: Option<String>) {
        let items = vec![
            (self.both("Cette session", "This session").to_string(), self.both("seulement elle", "only this one").to_string()),
            (self.both("Ce projet", "This project").to_string(), self.both("enregistré dans .serge-code/project.toml", "recorded in .serge-code/project.toml").to_string()),
            (self.both("Partout", "Everywhere").to_string(), self.both("le réglage général", "the general setting").to_string()),
        ];
        let title = format!("{role} → {model} : {}", self.both("pour quoi ?", "for what?"));
        self.ask(Dialog::Pick { title, items }, Pending::RoleScope { role, model, effort });
    }

    /// Says that something failed, as an error stands out on this screen.
    fn failed(&mut self, error: &anyhow::Error) {
        let mark = if self.paint == Paint::Tags { crate::tui::ERROR } else { "" };
        let line = format!("{mark}{} {error:#}", t(self.lang, Msg::Error));
        self.out.line(&line);
    }

    /// A title above something the console says.
    fn title(&mut self, msg: Msg) {
        let line = format!("{}{}", if self.paint == Paint::Tags { TITLE } else { "" }, t(self.lang, msg));
        self.out.line(&line);
    }

    /// Empties the conversation shown: another session, or none, takes its place.
    fn clear(&mut self) {
        if let Some(screen) = self.out.screen() {
            let _ = screen.send(ToUi::Clear);
        }
    }

    /// Puts a question of the console to the user. In a terminal it opens
    /// over the input line; in a pipe it is printed and the next line answers.
    fn ask(&mut self, dialog: Dialog, pending: Pending) {
        match self.out.screen() {
            Some(screen) => {
                let _ = screen.send(ToUi::Ask(Some(dialog.clone())));
            }
            None => match &dialog {
                Dialog::Confirm { title, detail } => {
                    println!("{title}");
                    detail.iter().for_each(|line| println!("  {line}"));
                    println!("{}", t(self.lang, Msg::AnswerYesNo));
                }
                Dialog::Text { title, detail, .. } => {
                    println!("{title}");
                    detail.iter().for_each(|line| println!("  {line}"));
                }
                Dialog::Pick { title, items } | Dialog::Choose { title, items, .. } => {
                    println!("{title}");
                    for (index, (label, about)) in items.iter().enumerate() {
                        println!("{:>3}. {label}  {about}", index + 1);
                    }
                }
            },
        }
        self.ask = Some((dialog, pending));
    }

    /// Does what was waiting for the answer to the console's own question.
    async fn answered(&mut self, answer: Answer) -> Result<()> {
        let Some((_, pending)) = self.ask.take() else {
            return Ok(());
        };
        if let Some(screen) = self.out.screen() {
            let _ = screen.send(ToUi::Ask(None));
        }
        match (pending, answer) {
            (Pending::RemoveSession(session), Answer::Yes) => {
                self.client.request(RequestBody::RemoveSession { session }).await?;
                self.session = None;
                self.renderer = Renderer::painted(self.lang, self.paint);
                self.listed.clear();
                self.clear();
                self.say(Msg::SessionRemoved);
            }
            (Pending::RemoteClose, Answer::Yes) => {
                self.client.request(RequestBody::RemoteClose).await?;
                let status = self.client.request(RequestBody::RemoteStatus).await?;
                for line in remote_lines(self.lang, &status, "/remote") {
                    self.out.line(&line);
                }
            }
            (Pending::RemoteRevoke(device), Answer::Yes) => {
                self.client.request(RequestBody::RemoteRevoke { device }).await?;
                self.say(Msg::RemoteRevoked);
            }
            (Pending::PairName, Answer::Text(name)) => self.pair(Some(name).filter(|n| !n.is_empty())).await?,
            (Pending::PickSession(sessions), Answer::Picked(at)) => match at.checked_sub(1).and_then(|at| sessions.get(at)).cloned() {
                Some(info) => self.load(info).await?,
                None => self.say(Msg::NewSession),
            },
            (Pending::PickNotification(from), Answer::Picked(at)) => {
                if let Some(id) = from.get(at).filter(|id| Some(*id) != self.session.as_ref()) {
                    match sessions(&self.client).await?.into_iter().find(|s| &s.id == id) {
                        Some(info) => self.load(info).await?,
                        None => self.say(Msg::SessionGone),
                    }
                }
            }
            (Pending::PickProject(projects), Answer::Picked(at)) => {
                if let Some(path) = projects.get(at).cloned() {
                    self.change_folder(path).await;
                }
            }
            (Pending::PickDevice(names), Answer::Picked(at)) => {
                if let Some(device) = names.get(at).cloned() {
                    self.ask(Dialog::Confirm { title: format!("{} {device} ?", t(self.lang, Msg::RevokeAsk)), detail: vec![t(self.lang, Msg::RevokeDetail).to_string()] }, Pending::RemoteRevoke(device));
                }
            }
            (Pending::AuthorizeAndSend(text), Answer::Yes) => {
                let reply = self.client.request(RequestBody::AuthorizeFolder { path: self.cwd.clone() }).await?;
                self.out.line(&format!("{} {}", t(self.lang, Msg::Authorized), reply["path"].as_str().unwrap_or("")));
                self.message(text).await?;
            }
            (Pending::AuthorizeAndSend(_), _) => self.say(Msg::NotAuthorized),
            (Pending::ProviderMenu(_), Answer::Picked(0)) => {
                let reply = self.client.request(RequestBody::ProviderList).await?;
                let kinds: Vec<String> = reply["kinds"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect();
                let items = kinds
                    .iter()
                    .map(|kind| {
                        let about = match kind.as_str() {
                            "anthropic" => self.both("Claude · clé de console.anthropic.com", "Claude · key from console.anthropic.com"),
                            "openai" => self.both("GPT · clé de platform.openai.com", "GPT · key from platform.openai.com"),
                            "mistral" => self.both("clé de console.mistral.ai", "key from console.mistral.ai"),
                            "openrouter" => self.both("beaucoup de modèles avec une seule clé", "many models with one key"),
                            "zai" => self.both("GLM · clé de z.ai", "GLM · key from z.ai"),
                            "ollama" => self.both("Ollama installé sur cette machine, sans clé", "Ollama installed on this machine, no key"),
                            "ollama-cloud" => self.both("Ollama en ligne, payé au jeton · clé de ollama.com/settings/keys", "Ollama online, paid by the token · key from ollama.com/settings/keys"),
                            _ => self.both("toute API au format d'OpenAI : il faudra son adresse", "any API in the OpenAI format: its address will be asked"),
                        };
                        (kind.clone(), about.to_string())
                    })
                    .collect();
                let title = self.both("Quel fournisseur ajouter ?", "Which provider to add?").to_string();
                self.ask(Dialog::Pick { title, items }, Pending::ProviderKind(kinds));
            }
            (Pending::ProviderMenu(providers), Answer::Picked(at)) => {
                if let Some((name, kind)) = providers.get(at - 1).cloned() {
                    let items = vec![
                        (self.both("Choisir ses modèles", "Choose its models").to_string(), self.both("ceux qu'on garde pour les rôles", "the ones kept for the roles").to_string()),
                        (self.both("Changer sa clé", "Change its key").to_string(), String::new()),
                        (self.both("Le retirer", "Remove it").to_string(), String::new()),
                    ];
                    self.ask(Dialog::Pick { title: name.clone(), items }, Pending::ProviderAction(name, kind));
                }
            }
            (Pending::ProviderAction(name, _), Answer::Picked(0)) => self.choose_models(name).await?,
            (Pending::ProviderAction(name, kind), Answer::Picked(1)) => self.ask_key(name, kind, None),
            (Pending::ProviderAction(name, _), Answer::Picked(_)) => {
                let title = format!("{} {name} ?", self.both("Retirer le fournisseur", "Remove the provider"));
                self.ask(Dialog::Confirm { title, detail: vec![self.both("Sa clé est effacée. Les rôles qui utilisaient ses modèles devront en choisir d'autres.", "Its key is erased. The roles that used its models will have to choose others.").to_string()] }, Pending::ProviderRemove(name));
            }
            (Pending::ProviderRemove(name), Answer::Yes) => {
                self.client.request(RequestBody::ProviderRemove { name }).await?;
                self.say(Msg::ProviderRemoved);
            }
            (Pending::ProviderKind(kinds), Answer::Picked(at)) => match kinds.get(at).cloned() {
                Some(kind) if kind == "openai-compatible" => {
                    let title = self.both("Adresse de l'API, jusqu'à /v1", "Address of the API, up to /v1").to_string();
                    self.ask(Dialog::Text { title, detail: vec!["https://api.example.org/v1".to_string()], secret: false }, Pending::ProviderAddress(kind));
                }
                // Local models: no key to ask for.
                Some(kind) if kind == "ollama" => self.add_provider(kind.clone(), kind, None, None).await?,
                Some(kind) => self.ask_key(kind.clone(), kind, None),
                None => {}
            },
            (Pending::ProviderAddress(kind), Answer::Text(address)) if !address.is_empty() => self.ask_key(kind.clone(), kind, Some(address)),
            (Pending::ProviderKey { name, kind, base_url }, Answer::Text(key)) if !key.is_empty() => self.add_provider(name, kind, Some(key), base_url).await?,
            (Pending::ProviderNewKey(name), Answer::Text(key)) if !key.is_empty() => {
                let reply = self.client.request(RequestBody::ProviderKey { name, key }).await?;
                let line = match reply["warning"].as_str() {
                    Some(warning) => format!("{} ({warning})", self.both("Clé enregistrée, sans avoir pu l'essayer", "Key saved, without a way to try it")),
                    None => self.both("Clé remplacée : le fournisseur l'accepte.", "Key replaced: the provider accepts it.").to_string(),
                };
                self.out.line(&line);
            }
            (Pending::McpToken(name), Answer::Text(token)) if !token.is_empty() => {
                let reply = self.client.request(RequestBody::McpSet { name, confirm: None, enabled: None, token: Some(token), trust: None, untrust: None }).await?;
                self.out.line(&crate::mcp::line(self.lang, &reply));
            }
            (Pending::ProviderModels { name, ids }, Answer::Chosen(chosen)) => {
                let kept: Vec<String> = chosen.into_iter().filter_map(|at| ids.get(at).cloned()).collect();
                let line = format!("{} {}", t(self.lang, Msg::ModelsKept), kept.join(", "));
                self.client.request(RequestBody::ModelsSet { provider: name, models: kept }).await?;
                self.out.line(&line);
                let next = self.both("Pour dire quel rôle utilise quel modèle : /model", "To say which role uses which model: /model").to_string();
                self.out.line(&format!("{}{next}", crate::tui::DIM));
            }
            (Pending::RoleRole(roles), Answer::Picked(at)) => {
                if let Some(role) = roles.get(at).cloned() {
                    let reply = self.client.request(RequestBody::ProviderList).await?;
                    let mut models = Vec::new();
                    let mut items = Vec::new();
                    for provider in reply["providers"].as_array().into_iter().flatten() {
                        for model in provider["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()) {
                            let full = format!("{}/{model}", provider["name"].as_str().unwrap_or(""));
                            let about = match serge_code_core::catalog::lookup(&full) {
                                Some(info) => format!("{} $ / {} $ {}", info.input, info.output, self.both("par million de jetons", "per million tokens")),
                                None => String::new(),
                            };
                            items.push((full.clone(), about));
                            models.push(full);
                        }
                    }
                    if models.is_empty() {
                        let none = self.both("Aucun modèle gardé : /providers pour en ajouter.", "No model kept: /providers to add some.").to_string();
                        self.out.line(&none);
                    } else {
                        let title = format!("{} {role}", self.both("Modèle du rôle", "Model of the role"));
                        self.ask(Dialog::Pick { title, items }, Pending::RoleModel { role, models });
                    }
                }
            }
            (Pending::RoleModel { role, models }, Answer::Picked(at)) => {
                if let Some(model) = models.get(at).cloned() {
                    let known: Vec<String> = serge_code_core::catalog::efforts(&model);
                    if known.is_empty() {
                        self.ask_scope(role, model, None);
                    } else {
                        // The developer's effort is picked by the lead, task by task: none chosen leaves it free.
                        let (mut efforts, mut items) = if matches!(role.as_str(), "developer" | "reviewer" | "integrator") {
                            (vec![Some("auto".to_string())], vec![(self.both("Automatique", "Automatic").to_string(), self.both("le chef choisit l'effort à chaque travail", "the lead picks the effort for each piece of work").to_string())])
                        } else {
                            (vec![None], vec![(self.both("Par défaut", "Default").to_string(), self.both("celui du modèle", "the model's own").to_string())])
                        };
                        for effort in known {
                            items.push((effort.clone(), String::new()));
                            efforts.push(Some(effort));
                        }
                        let title = format!("{} {role}", self.both("Effort de réflexion du rôle", "Reasoning effort of the role"));
                        self.ask(Dialog::Pick { title, items }, Pending::RoleEffort { role, model, efforts });
                    }
                }
            }
            (Pending::RoleEffort { role, model, efforts }, Answer::Picked(at)) => match efforts.get(at).cloned().flatten() {
                // An effort chosen for the developer: always that one, or a bound for the lead.
                Some(effort) if matches!(role.as_str(), "developer" | "reviewer" | "integrator") && effort != "auto" => {
                    let items = vec![
                        (self.both("Toujours cet effort", "Always this effort").to_string(), effort.clone()),
                        (self.both("Au plus cet effort", "At most this effort").to_string(), self.both("le chef peut en prendre un plus bas", "the lead may pick a lower one").to_string()),
                        (self.both("Au moins cet effort", "At least this effort").to_string(), self.both("le chef peut en prendre un plus haut", "the lead may pick a higher one").to_string()),
                    ];
                    let title = format!("{role} · {effort} : {}", self.both("comment le chef doit-il le prendre ?", "how is the lead to take it?"));
                    self.ask(Dialog::Pick { title, items }, Pending::RoleMode { role, model, effort });
                }
                effort => self.ask_scope(role, model, effort),
            },
            (Pending::RoleMode { role, model, effort }, Answer::Picked(at)) => {
                let effort = format!("{}{effort}", ["", "<=", ">="][at.min(2)]);
                self.ask_scope(role, model, Some(effort));
            }
            (Pending::RoleScope { role, model, effort }, Answer::Picked(at)) => {
                let scope = ["session", "project", "global"][at.min(2)];
                if scope == "session" && self.session.is_none() {
                    // No session yet: the choice waits for the one that starts with the next message.
                    self.pending_roles.push((role, Some(model), effort));
                    self.say(Msg::ModelForNext);
                } else {
                    let (level, effort_mode) = effort_parts(effort.clone());
                    self.client.request(RequestBody::RoleSet { role: role.clone(), model: Some(model.clone()), effort: level, effort_mode, session: self.session.clone(), scope: Some(scope.to_string()) }).await?;
                    let effort = effort.map(|e| format!(" ({})", e.replace("<=", "≤ ").replace(">=", "≥ "))).unwrap_or_default();
                    self.out.line(&format!("{role} → {model}{effort}"));
                }
            }
            // A choice of session left without choosing starts a new one, quietly.
            (Pending::PickSession(_), _) => {}
            // Anything else was refused or left: nothing is done, and it is said.
            _ => self.say(Msg::NothingDone),
        }
        Ok(())
    }

    /// Tells the screen where the session stands, when that changed.
    fn sync(&mut self, connected: bool) {
        let Some(screen) = self.out.screen() else {
            return;
        };
        let cost = if self.renderer.cost_unknown { t(self.lang, Msg::CostUnknown).to_string() } else { serge_code_core::i18n::dollars(self.lang, self.renderer.cost) };
        let status = Status {
            version: self.version.clone(),
            folder: self.cwd.clone(),
            // On a remote host the folder of the session is over there: files are read from here.
            base: if self.remote.is_some() { std::env::current_dir().unwrap_or_default() } else { self.cwd.clone() },
            session: self.session.clone(),
            model: self.renderer.model.clone().unwrap_or_else(|| self.model.clone()),
            plan: self.mode == Mode::Plan || (self.session.is_some() && self.renderer.mode == Mode::Plan),
            working: self.renderer.working || self.expecting,
            queued: self.renderer.queued.len(),
            cost,
            host: self.remote.clone(),
            connected,
            question: self.renderer.asked().map(|(text, options)| crate::tui::Question { text, options }),
            progress: self.renderer.progress.clone(),
            notice: match self.unread.as_slice() {
                [] => None,
                [one] => Some(format!("{} : {} · /notifications", told_title(one), told_word(self.lang, &one.what))),
                many => Some(format!("{} notifications · /notifications", many.len())),
            },
        };
        if self.shown.0 != status {
            let _ = screen.send(ToUi::Status(Box::new(status.clone())));
            self.shown.0 = status;
        }
        if self.shown.1 != self.renderer.partial() {
            self.shown.1 = self.renderer.partial().to_string();
            let _ = screen.send(ToUi::Partial(self.shown.1.clone()));
        }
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
        self.follow_news(false).await;
        if let Some(session) = self.session.clone() {
            let attached = self.client.request(RequestBody::Attach { session, after_seq: self.renderer.last_seq }).await;
            if matches!(&attached, Err(error) if error.to_string().starts_with("unknown_session")) {
                self.session = None;
                self.renderer = Renderer::painted(self.lang, self.paint);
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
        self.renderer = Renderer::painted(self.lang, self.paint);
        self.renderer.site = site;
        self.expecting = false;
    }

    async fn message(&mut self, text: String) -> Result<()> {
        if self.session.is_none() {
            let created = self.client.request(RequestBody::NewSession { cwd: self.cwd.clone(), mode: Some(self.mode) }).await;
            let reply = match created {
                Ok(reply) => reply,
                Err(error) if error.to_string().starts_with("folder_not_authorized") => {
                    let title = t(self.lang, Msg::AskAuthorize).to_string();
                    self.ask(Dialog::Confirm { title, detail: vec![self.cwd.display().to_string()] }, Pending::AuthorizeAndSend(text));
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let info: SessionInfo = serde_json::from_value(reply["session"].clone())?;
            self.client.request(RequestBody::Attach { session: info.id.clone(), after_seq: 0 }).await?;
            for (role, model, effort) in std::mem::take(&mut self.pending_roles) {
                let (effort, effort_mode) = effort_parts(effort);
                self.client.request(RequestBody::RoleSet { role, model, effort, effort_mode, session: Some(info.id.clone()), scope: None }).await?;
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
        // The line editor of a plain terminal leaves what was typed on the
        // screen; the full-screen console shows it in the conversation.
        if self.out.screen().is_some() {
            self.out.line("");
            for line in text.lines() {
                self.out.line(&format!("{USER}{line}"));
            }
        }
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
            "quit" | "exit" | "q" => return Ok(true),
            "help" | "?" => {
                self.title(Msg::HelpTitle);
                for line in crate::commands::help(self.lang) {
                    self.out.line(&line);
                }
            }
            "new" => {
                self.leave_session().await;
                self.clear();
                self.say(Msg::NewSession);
            }
            "sessions" => {
                self.listed = sessions(&self.client).await?;
                if self.listed.is_empty() {
                    self.say(Msg::NoSessions);
                } else if self.out.screen().is_some() {
                    self.pick_session(self.listed.clone(), Msg::SessionsPick);
                } else {
                    for index in 0..self.listed.len() {
                        let line = session_line(self.lang, index, &self.listed[index]);
                        self.out.line(&line);
                    }
                }
            }
            "load" => {
                if self.listed.is_empty() {
                    self.listed = sessions(&self.client).await?;
                }
                let chosen = argument
                    .and_then(|a| a.parse::<usize>().ok().and_then(|n| self.listed.get(n.wrapping_sub(1))).or_else(|| self.listed.iter().find(|s| s.id == a)))
                    .cloned();
                match chosen {
                    Some(info) => self.load(info).await?,
                    None => self.say(Msg::LoadUsage),
                }
            }
            "remove" => match self.session.clone() {
                // Deleting cannot be undone, and the name is one letter away from /remote.
                Some(session) => {
                    let detail = vec![format!("{session} · {}", self.cwd.display()), t(self.lang, Msg::RemoveDetail).to_string()];
                    self.ask(Dialog::Confirm { title: t(self.lang, Msg::RemoveAsk).to_string(), detail }, Pending::RemoveSession(session));
                }
                None => self.say(Msg::NoSession),
            },
            "go" => match self.session.clone() {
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
            "unqueue" => match (self.session.clone(), argument.and_then(|a| a.trim_start_matches('#').parse::<u64>().ok())) {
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
            "notifications" => {
                let reply = self.client.request(RequestBody::Notifications { after: None, follow: None }).await?;
                let mut all: Vec<Notification> = serde_json::from_value(reply["notifications"].clone()).unwrap_or_default();
                self.told = all.last().map(|n| n.number).unwrap_or(self.told);
                self.unread.clear();
                all.reverse();
                let now = now_ms();
                let lines: Vec<(String, String)> = all
                    .iter()
                    .map(|n| (format!("{} · {}", told_title(n), told_word(self.lang, &n.what)), format!("{} · {}", ago(self.lang, now.saturating_sub(n.time)), n.text)))
                    .collect();
                if lines.is_empty() {
                    self.out.line(if self.lang == Lang::Fr { "Aucune notification." } else { "No notification." });
                } else if self.out.screen().is_some() {
                    let title = if self.lang == Lang::Fr { "Notifications (Entrée ouvre la session, Échap ferme)" } else { "Notifications (Enter opens the session, Esc closes)" };
                    self.ask(Dialog::Pick { title: title.into(), items: lines }, Pending::PickNotification(all.iter().map(|n| n.session.clone()).collect()));
                } else {
                    for (label, about) in lines {
                        self.out.line(&format!("{label} · {about}"));
                    }
                }
            }
            "watch" => match (argument, parts.next().and_then(|n| n.parse::<usize>().ok())) {
                (Some("cancel"), Some(at)) => match self.watched.get(at.wrapping_sub(1)).cloned() {
                    Some((session, watch)) => {
                        let reply = self.client.request(RequestBody::WatchCancel { session, watch }).await?;
                        let gone = reply["cancelled"].as_bool().unwrap_or(false);
                        self.out.line(match (gone, self.lang) {
                            (true, Lang::Fr) => "Attente abandonnée.",
                            (true, Lang::En) => "Watch given up.",
                            (false, Lang::Fr) => "Cette attente n'existe plus.",
                            (false, Lang::En) => "This watch no longer exists.",
                        });
                    }
                    None => self.out.line(if self.lang == Lang::Fr { "Pas d'attente à ce numéro : /watch les liste." } else { "No watch with this number: /watch lists them." }),
                },
                (Some("cancel"), None) => self.out.line("/watch cancel N"),
                _ => {
                    let reply = self.client.request(RequestBody::WatchList).await?;
                    let now = reply["now"].as_u64().unwrap_or_else(now_ms);
                    let watches = reply["watches"].as_array().cloned().unwrap_or_default();
                    self.watched = watches.iter().map(|w| (w["session"].as_str().unwrap_or("").to_string(), w["number"].as_u64().unwrap_or(0))).collect();
                    if watches.is_empty() {
                        self.out.line(if self.lang == Lang::Fr { "Aucune session n'attend quoi que ce soit." } else { "No session is waiting for anything." });
                    }
                    for (index, watch) in watches.iter().enumerate() {
                        let title = watch["title"].as_str().filter(|t| !t.is_empty()).or(watch["session"].as_str()).unwrap_or("");
                        let next = crate::render::lasted(watch["due"].as_u64().unwrap_or(now).saturating_sub(now) / 1000);
                        let since = crate::render::lasted(now.saturating_sub(watch["since"].as_u64().unwrap_or(now)) / 1000);
                        let looks = watch["looks"].as_u64().unwrap_or(0);
                        let head = match self.lang {
                            Lang::Fr => format!("{}. {title} · prochain regard dans {next} · attend depuis {since} · {looks} regard(s)", index + 1),
                            Lang::En => format!("{}. {title} · next look in {next} · waiting for {since} · {looks} look(s)", index + 1),
                        };
                        self.out.line(&head);
                        self.out.line(&format!("{}   {}", if self.paint == Paint::Tags { crate::tui::DIM } else { "" }, watch["reason"].as_str().unwrap_or("")));
                        if let Some(command) = watch["command"].as_str() {
                            let last = watch["last"].as_str().map(|l| format!(" → {l}")).unwrap_or_default();
                            self.out.line(&format!("{}   $ {command}{last}", if self.paint == Paint::Tags { crate::tui::DIM } else { "" }));
                        }
                    }
                }
            },
            "test" => match self.session.clone() {
                Some(session) => {
                    let reply = self.client.request(RequestBody::Test { session }).await?;
                    if reply["asked"].as_bool() == Some(true) {
                        let line = self.both("Ce projet ne dit pas encore comment il se teste : un modèle cherche ses commandes et les note dans .serge-code/project.toml.", "This project does not say yet how it is tested: a model looks for its commands and writes them in .serge-code/project.toml.").to_string();
                        self.out.line(&line);
                    }
                    self.expecting = true;
                }
                // No session yet: the message opens one, and the service takes it for the command.
                None => self.message("/test".to_string()).await?,
            },
            "cost" | "usage" => {
                let line = self.renderer.cost_line();
                self.out.line(&line);
                for line in self.renderer.turn_cost_lines() {
                    self.out.line(&line);
                }
            }
            "copy" => match (self.out.screen(), self.renderer.last_answer.trim().is_empty()) {
                (Some(screen), false) => {
                    let _ = screen.send(ToUi::Copy(self.renderer.last_answer.clone()));
                    self.say(Msg::Copied);
                }
                _ => self.say(Msg::NothingToCopy),
            },
            "remote" => {
                let reply = match (argument, parts.next()) {
                    (None, _) | (Some("status"), _) => None,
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
                    (Some("close"), _) => {
                        let status = self.client.request(RequestBody::RemoteStatus).await?;
                        let connected: usize = status["devices"].as_array().into_iter().flatten().filter(|d| d["connections"].as_u64().unwrap_or(0) > 0).count();
                        let detail = vec![format!("{} {connected}", t(self.lang, Msg::RemoteCloseDetail))];
                        self.ask(Dialog::Confirm { title: t(self.lang, Msg::RemoteCloseAsk).to_string(), detail }, Pending::RemoteClose);
                        return Ok(false);
                    }
                    (Some("pair"), Some(name)) => {
                        self.pair(Some(name.to_string())).await?;
                        return Ok(false);
                    }
                    // Without a name, the screen asks for one: it is what the list of devices will show.
                    (Some("pair"), None) if self.out.screen().is_some() => {
                        self.ask(Dialog::Text { title: t(self.lang, Msg::PairNameAsk).to_string(), detail: vec![t(self.lang, Msg::PairNameDetail).to_string()], secret: false }, Pending::PairName);
                        return Ok(false);
                    }
                    (Some("pair"), None) => {
                        self.pair(None).await?;
                        return Ok(false);
                    }
                    (Some("revoke"), Some(device)) => {
                        self.ask(Dialog::Confirm { title: format!("{} {device} ?", t(self.lang, Msg::RevokeAsk)), detail: vec![t(self.lang, Msg::RevokeDetail).to_string()] }, Pending::RemoteRevoke(device.to_string()));
                        return Ok(false);
                    }
                    // Without a name: the devices, to choose from.
                    (Some("revoke"), None) => {
                        let status = self.client.request(RequestBody::RemoteStatus).await?;
                        let devices: Vec<(String, String)> = status["devices"].as_array().into_iter().flatten().map(|d| (d["name"].as_str().unwrap_or("").to_string(), d["fingerprint"].as_str().unwrap_or("").to_string())).collect();
                        if devices.is_empty() {
                            self.say(Msg::RemoteNoDevice);
                        } else {
                            let names = devices.iter().map(|(name, _)| name.clone()).collect();
                            self.ask(Dialog::Pick { title: t(self.lang, Msg::RevokePick).to_string(), items: devices }, Pending::PickDevice(names));
                        }
                        return Ok(false);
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
            "projects" => {
                let reply = self.client.request(RequestBody::ListProjects).await?;
                self.projects = reply["projects"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
                if self.projects.is_empty() {
                    self.say(Msg::NoProjects);
                } else if self.out.screen().is_some() {
                    let items = self.projects.iter().map(|p| (p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), p.display().to_string())).collect();
                    self.ask(Dialog::Pick { title: t(self.lang, Msg::ProjectsPick).to_string(), items }, Pending::PickProject(self.projects.clone()));
                } else {
                    for index in 0..self.projects.len() {
                        let line = format!("{:>3}. {}", index + 1, self.projects[index].display());
                        self.out.line(&line);
                    }
                }
            }
            "cd" => {
                let chosen = argument.and_then(|a| a.parse::<usize>().ok().and_then(|n| self.projects.get(n.wrapping_sub(1)).cloned()).or_else(|| Some(PathBuf::from(a))));
                match chosen {
                    Some(path) => self.change_folder(path).await,
                    None => self.say(Msg::CdUsage),
                }
            }
            "diff" => match self.session.clone() {
                Some(session) => {
                    let reply = self.client.request(RequestBody::Diff { session }).await?;
                    let (status, diff) = (reply["status"].as_str().unwrap_or(""), reply["diff"].as_str().unwrap_or(""));
                    if status.trim().is_empty() && diff.trim().is_empty() {
                        self.say(Msg::NoDiff);
                    }
                    for line in status.lines().chain(diff.lines()) {
                        let kind = match line.as_bytes().first() {
                            Some(b'+') if !line.starts_with("+++") => '+',
                            Some(b'-') if !line.starts_with("---") => '-',
                            Some(b'@') => '@',
                            _ => 'c',
                        };
                        let shown = match (self.paint, kind) {
                            (Paint::Tags, kind) => format!("{}{kind}{line}", crate::tui::TAG),
                            (Paint::Ansi, '+') => format!("\x1b[32m{line}\x1b[0m"),
                            (Paint::Ansi, '-') => format!("\x1b[31m{line}\x1b[0m"),
                            (Paint::Ansi, '@') => format!("\x1b[36m{line}\x1b[0m"),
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
            "report" => match self.session.clone() {
                Some(session) => {
                    // /report [N|all] [QUESTION]
                    let mut words: Vec<&str> = argument.into_iter().chain(parts.by_ref()).collect();
                    let exchanges = match words.first().copied() {
                        Some("all") => Some(0),
                        Some(word) => word.parse::<u32>().ok(),
                        None => None,
                    };
                    if exchanges.is_some() {
                        words.remove(0);
                    }
                    let question = Some(words.join(" ")).filter(|q| !q.is_empty());
                    self.client.request(RequestBody::Report { session, exchanges, question }).await?;
                }
                None => self.say(Msg::NoSession),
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
            "folders" => {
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
            "authorize" => {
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
            "mcp" | "connectors" => {
                let (name, third) = (parts.next(), parts.next());
                let set = |name: &str, confirm: Option<String>, enabled: Option<bool>, trust: Option<String>, untrust: Option<String>| RequestBody::McpSet { name: name.to_string(), confirm, enabled, token: None, trust, untrust };
                match (argument, name) {
                    (None, _) => {
                        let reply = self.client.request(RequestBody::McpList).await?;
                        let connectors = reply["connectors"].as_array().cloned().unwrap_or_default();
                        if connectors.is_empty() {
                            self.out.line(self.both("Aucun connecteur. Pour en ajouter un : /mcp add NOM ADRESSE", "No connector. To add one: /mcp add NAME ADDRESS"));
                        }
                        for connector in &connectors {
                            self.out.line(&crate::mcp::line(self.lang, connector));
                        }
                        self.out.line(&format!("{}{}", crate::tui::DIM, crate::commands::pick(self.lang, crate::mcp::HELP)));
                    }
                    (Some("add"), Some(name)) if third.is_some() => {
                        let reply = self.client.request(RequestBody::McpAdd { name: name.to_string(), url: third.unwrap_or("").to_string(), token: None, confirm: None }).await?;
                        self.out.line(&crate::mcp::line(self.lang, &reply));
                        if reply["state"] == "sign_in" {
                            self.out.line(&format!("{} /mcp signin {name} · /mcp token {name}", self.both("Ce serveur veut savoir qui l'appelle :", "This server wants to know who calls:")));
                        }
                    }
                    (Some("signin" | "login"), Some(name)) => {
                        let reply = self.client.request(RequestBody::McpSignIn { name: name.to_string(), redirect: third.map(str::to_string) }).await?;
                        for line in crate::mcp::sign_in(self.lang, &reply) {
                            self.out.line(&line);
                        }
                    }
                    (Some("finish"), Some(address)) => {
                        let reply = self.client.request(RequestBody::McpFinish { callback: address.to_string() }).await?;
                        self.out.line(&crate::mcp::line(self.lang, &reply["connector"]));
                    }
                    (Some("token"), Some(name)) => {
                        let title = format!("{} {name}", self.both("Jeton du connecteur", "Token of the connector"));
                        let detail = vec![self.both("Colle-le ici : il ne s'affiche pas. Il est envoyé tel quel au serveur.", "Paste it here: it is not shown. It is sent to the server as it is.").to_string()];
                        self.ask(Dialog::Text { title, detail, secret: true }, Pending::McpToken(name.to_string()));
                    }
                    (Some("tools"), Some(name)) => {
                        let reply = self.client.request(RequestBody::McpList).await?;
                        let found = reply["connectors"].as_array().into_iter().flatten().find(|c| c["name"] == name).cloned();
                        match found {
                            Some(connector) => {
                                self.out.line(&crate::mcp::line(self.lang, &connector));
                                for line in crate::mcp::tools(self.lang, &connector) {
                                    self.out.line(&line);
                                }
                            }
                            None => self.out.line(&format!("{} {name}", self.both("Connecteur inconnu :", "Unknown connector:"))),
                        }
                    }
                    (Some("confirm"), Some(name)) if third.is_some() => {
                        let reply = self.client.request(set(name, third.map(str::to_string), None, None, None)).await?;
                        self.out.line(&crate::mcp::line(self.lang, &reply));
                    }
                    (Some(word @ ("trust" | "untrust")), Some(name)) if third.is_some() => {
                        let tool = third.map(str::to_string);
                        let request = if word == "trust" { set(name, None, None, tool, None) } else { set(name, None, None, None, tool) };
                        let reply = self.client.request(request).await?;
                        for line in crate::mcp::tools(self.lang, &reply) {
                            self.out.line(&line);
                        }
                    }
                    (Some(word @ ("on" | "off")), Some(name)) => {
                        let reply = self.client.request(set(name, None, Some(word == "on"), None, None)).await?;
                        self.out.line(&crate::mcp::line(self.lang, &reply));
                    }
                    (Some("refresh"), Some(name)) => {
                        let reply = self.client.request(RequestBody::McpRefresh { name: name.to_string() }).await?;
                        self.out.line(&crate::mcp::line(self.lang, &reply));
                    }
                    (Some("signout" | "logout"), Some(name)) => {
                        self.client.request(RequestBody::McpSignOut { name: name.to_string() }).await?;
                        self.out.line(self.both("Connexion oubliée.", "Sign-in forgotten."));
                    }
                    (Some("remove"), Some(name)) => {
                        self.client.request(RequestBody::McpRemove { name: name.to_string() }).await?;
                        self.out.line(self.both("Connecteur retiré.", "Connector removed."));
                    }
                    _ => self.out.line(crate::commands::pick(self.lang, crate::mcp::HELP)),
                }
            }
            "provider" | "providers" => match (argument, parts.next()) {
                (Some("key"), Some(name)) => {
                    let title = format!("{} {name}", self.both("Nouvelle clé d'API de", "New API key of"));
                    let detail = vec![self.both("Colle-la ici : elle ne s'affiche pas. Elle remplace l'ancienne si le fournisseur l'accepte ; ses modèles et les rôles ne changent pas.", "Paste it here: it is not shown. It replaces the earlier one if the provider accepts it; its models and the roles do not change.").to_string()];
                    self.ask(Dialog::Text { title, detail, secret: true }, Pending::ProviderNewKey(name.to_string()));
                }
                (Some("remove"), Some(name)) => {
                    let title = format!("{} {name} ?", self.both("Retirer le fournisseur", "Remove the provider"));
                    self.ask(Dialog::Confirm { title, detail: vec![self.both("Sa clé est effacée. Les rôles qui utilisaient ses modèles devront en choisir d'autres.", "Its key is erased. The roles that used its models will have to choose others.").to_string()] }, Pending::ProviderRemove(name.to_string()));
                }
                // The providers, to choose from: add one, or change one.
                _ => {
                    let reply = self.client.request(RequestBody::ProviderList).await?;
                    let providers: Vec<(String, String, bool, usize)> = reply["providers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|p| (p["name"].as_str().unwrap_or("").to_string(), p["kind"].as_str().unwrap_or("").to_string(), p["has_key"].as_bool().unwrap_or(false), p["models"].as_array().map(Vec::len).unwrap_or(0)))
                        .collect();
                    let mut items = vec![(self.both("＋ Ajouter un fournisseur", "＋ Add a provider").to_string(), "Anthropic, OpenAI, Mistral, OpenRouter, Z.ai, Ollama…".to_string())];
                    for (name, kind, has_key, kept) in &providers {
                        let key = t(self.lang, if *has_key { Msg::ProviderKey } else { Msg::ProviderNoKey });
                        items.push((name.clone(), format!("{kind} · {key} · {} {kept}", t(self.lang, Msg::ModelsKept))));
                    }
                    let title = self.both("Fournisseurs de modèles", "Model providers").to_string();
                    self.ask(Dialog::Pick { title, items }, Pending::ProviderMenu(providers.into_iter().map(|(name, kind, _, _)| (name, kind)).collect()));
                    if argument == Some("add") {
                        self.answered(Answer::Picked(0)).await?;
                    }
                }
            },
            "models" => {
                let Some(name) = argument else {
                    self.say(Msg::ModelsHow);
                    return Ok(false);
                };
                let reply = self.client.request(RequestBody::ProviderModels { name: name.to_string() }).await?;
                let models: Vec<serde_json::Value> = reply["models"].as_array().cloned().unwrap_or_default();
                match parts.next() {
                    Some(choice) => {
                        let wanted: Vec<String> = if choice == "all" {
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
            "model" => {
                // `--project` records the choice for the project, `--global` for every session;
                // without either, it holds for this session.
                let words: Vec<&str> = argument.into_iter().chain(parts).collect();
                let scope = words.iter().find_map(|w| match *w {
                    "--project" => Some("project"),
                    "--global" => Some("global"),
                    _ => None,
                });
                // For the developer: how the effort given is meant for the lead, who picks one for each task.
                let bound = words.iter().find_map(|w| match *w {
                    "--at-most" => Some("<="),
                    "--at-least" => Some(">="),
                    _ => None,
                });
                let words: Vec<&str> = words.into_iter().filter(|w| !w.starts_with("--")).collect();
                let reply = match (words.first(), words.get(1)) {
                    (Some(role), Some(second)) => {
                        // `/model lead high` changes the effort alone.
                        let (model, effort) = if second.contains('/') { (Some(second.to_string()), words.get(2).map(|e| e.to_string())) } else { (None, Some(second.to_string())) };
                        let effort = effort.map(|effort| format!("{}{effort}", bound.filter(|_| effort != "auto").unwrap_or("")));
                        match (&self.session, scope) {
                            // No session yet: the choice waits for it, unless it is a general one.
                            (None, None) => {
                                self.pending_roles.push((role.to_string(), model, effort));
                                self.say(Msg::ModelForNext);
                                return Ok(false);
                            }
                            _ => {
                                let (effort, effort_mode) = effort_parts(effort);
                                self.client.request(RequestBody::RoleSet { role: role.to_string(), model, effort, effort_mode, session: self.session.clone(), scope: scope.map(str::to_string) }).await?
                            }
                        }
                    }
                    _ => self.client.request(RequestBody::RoleList { session: self.session.clone() }).await?,
                };
                if words.is_empty() && self.out.screen().is_some() {
                    let mut roles = Vec::new();
                    let mut items = Vec::new();
                    for role in ["lead", "developer", "reviewer", "integrator", "solo"] {
                        let value = &reply["roles"][role];
                        let model = match value["model"].as_str().filter(|m| !m.is_empty()) {
                            Some(model) => model.to_string(),
                            None => value["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect::<Vec<_>>().join(", "),
                        };
                        let effort = effort_shown(value);
                        let origin = match reply["origin"][role].as_str() {
                            Some("session") => format!("  ← {}", t(self.lang, Msg::LevelSession)),
                            Some("project") => format!("  ← {}", t(self.lang, Msg::LevelProject)),
                            _ => String::new(),
                        };
                        roles.push(role.to_string());
                        let model = if model.is_empty() { self.both("comme le chef d'équipe", "same as the lead").to_string() } else { model };
                        items.push((role.to_string(), format!("{model}{effort}{origin}")));
                    }
                    let title = self.both("Quel rôle veux-tu régler ?", "Which role do you want to set?").to_string();
                    self.ask(Dialog::Pick { title, items }, Pending::RoleRole(roles));
                    return Ok(false);
                }
                for (role, value) in reply["roles"].as_object().into_iter().flatten() {
                    let model = match value["model"].as_str().filter(|m| !m.is_empty()) {
                        Some(model) => model.to_string(),
                        None => value["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect::<Vec<_>>().join(", "),
                    };
                    if model.is_empty() {
                        continue;
                    }
                    let effort = effort_shown(value);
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
        if let Some((dialog, _)) = &self.ask {
            let yes = matches!(text.to_lowercase().as_str(), "o" | "oui" | "y" | "yes");
            let answer = match dialog {
                Dialog::Confirm { .. } => {
                    if yes {
                        Answer::Yes
                    } else {
                        Answer::No
                    }
                }
                Dialog::Text { .. } => Answer::Text(text.to_string()),
                Dialog::Pick { items, .. } => text.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|at| *at < items.len()).map(Answer::Picked).unwrap_or(Answer::Cancelled),
                // Numbers separated by commas; an empty line keeps what was ticked.
                Dialog::Choose { items, ticked, .. } => {
                    let typed: Vec<usize> = text.split(',').filter_map(|n| n.trim().parse::<usize>().ok()).filter_map(|n| n.checked_sub(1)).filter(|at| *at < items.len()).collect();
                    Answer::Chosen(if typed.is_empty() { ticked.iter().enumerate().filter(|(_, t)| **t).map(|(at, _)| at).collect() } else { typed })
                }
            };
            self.answered(answer).await?;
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
            // What was typed stays above what it produced.
            if self.out.screen().is_some() {
                self.out.line("");
                self.out.line(&format!("{}› {text}", crate::tui::DIM));
            }
            return self.command(command).await;
        }
        self.message(text.to_string()).await?;
        Ok(false)
    }

    /// Asks the service to tell this screen what happens in every session.
    /// `fresh`: a first connection, where what is already kept is the past;
    /// otherwise what was missed meanwhile counts as unread.
    async fn follow_news(&mut self, fresh: bool) {
        let after = if fresh { None } else { Some(self.told) };
        let Ok(reply) = self.client.request(RequestBody::Notifications { after, follow: Some(true) }).await else {
            return;
        };
        let kept: Vec<Notification> = serde_json::from_value(reply["notifications"].clone()).unwrap_or_default();
        if fresh {
            self.told = kept.last().map(|n| n.number).unwrap_or(0);
            self.unread.clear();
        } else {
            for notification in kept {
                self.notified(notification);
            }
        }
    }

    /// A session has something to tell. The one on the screen tells it there.
    fn notified(&mut self, notification: Notification) {
        if notification.number <= self.told {
            return;
        }
        self.told = notification.number;
        if Some(&notification.session) == self.session.as_ref() {
            return;
        }
        // Without a full screen there is no banner: the line itself tells.
        if self.out.screen().is_none() {
            self.out.line(&format!("● {} : {} · {}", told_title(&notification), told_word(self.lang, &notification.what), notification.text));
        }
        self.unread.push(notification);
    }

    fn render(&mut self, message: &ServerMessage) {
        let ours = match message {
            ServerMessage::Event { session, .. } | ServerMessage::Delta { session, .. } | ServerMessage::Progress { session, .. } => Some(session) == self.session.as_ref(),
            ServerMessage::Notification { notification } => {
                self.notified(notification.clone());
                false
            }
            ServerMessage::Reply { .. } => false,
        };
        if !ours {
            return;
        }
        for line in self.renderer.handle(message) {
            self.out.session(&line);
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
    // Whether the wheel scrolls is a choice of this machine, not of the service.
    let mouse = serge_code_core::config::Config::load(&paths).map(|config| config.console.mouse).unwrap_or(true);
    let (mut input, out, mut running) = start_input(lang, mouse)?;
    let paint = if out.screen().is_some() { Paint::Tags } else { Paint::Plain };
    let mut console = Console {
        client,
        out,
        lang,
        paint,
        renderer: Renderer::painted(lang, paint),
        ask: None,
        shown: Default::default(),
        version: String::new(),
        model: String::new(),
        cwd: std::env::current_dir()?,
        mode: if plan { Mode::Plan } else { Mode::Auto },
        session: None,
        listed: Vec::new(),
        expecting: false,
        paths,
        remote: None,
        projects: Vec::new(),
        pending_roles: Vec::new(),
        pending_worktree: false,
        swap: None,
        link,
        told: 0,
        unread: Vec::new(),
        watched: Vec::new(),
    };
    console.greet(&status, remote);
    console.follow_news(true).await;
    console.sessions_here().await;
    let (mut input_open, mut leaving) = (true, false);
    loop {
        if leaving && !console.renderer.working && !console.expecting {
            break;
        }
        console.sync(true);
        // The skills of the folder are proposed with the commands.
        if let (Some(screen), Ok(skills)) = (console.out.screen(), console.skills().await) {
            let _ = screen.send(ToUi::Skills(skills));
        }
        if let Some((client, fresh, host, address)) = console.swap.take() {
            console.leave_session().await;
            console.client = client;
            console.link = Link::Remote { address };
            events = fresh;
            match console.client.request(RequestBody::Status).await {
                Ok(status) => {
                    console.greet(&status, Some(host));
                    console.follow_news(true).await;
                    console.sessions_here().await;
                }
                Err(error) => console.failed(&error),
            }
        }
        tokio::select! {
            typed = input.recv(), if input_open => match typed {
                Some(Input::Line(line)) => match console.line(line).await {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) => console.failed(&error),
                },
                Some(Input::Answer(answer)) => {
                    if let Err(error) = console.answered(answer).await {
                        console.failed(&error);
                    }
                }
                Some(Input::Quit) => break,
                Some(Input::Interrupt) => {
                    if console.renderer.working {
                        if let Err(error) = console.stop().await {
                            console.failed(&error);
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
                    console.sync(false);
                    let mut wait = 1;
                    let mut quit = false;
                    events = loop {
                        if let Ok(fresh) = console.reconnect().await {
                            break fresh;
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
                            typed = input.recv(), if input_open => match typed {
                                Some(Input::Line(line)) if !matches!(line.trim(), "/quit" | "/q" | "/exit") => {}
                                Some(Input::Answer(_) | Input::Interrupt) => {}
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
    // The terminal is given back before anything else is printed in it.
    let lang = console.lang;
    drop(console);
    if let Some(running) = running.take() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), running).await;
    }
    if std::io::stdin().is_terminal() {
        println!("{}", t(lang, Msg::Bye));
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

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn the_path_of_an_image_pasted_alone_attaches_it() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("shot.png");
        let spaced = dir.path().join("Capture d'écran.PNG");
        let notes = dir.path().join("notes.txt");
        for file in [&plain, &spaced, &notes] {
            std::fs::write(file, b"x").unwrap();
        }
        let (plain, spaced, notes) = (plain.display().to_string(), spaced.display().to_string(), notes.display().to_string());
        assert_eq!(pasted_images(&plain), Some(format!("@{plain} ")));
        assert_eq!(pasted_images(&format!("'{spaced}'\n")), Some(format!("@\"{spaced}\" ")));
        assert_eq!(pasted_images(&spaced.replace(' ', "\\ ")), Some(format!("@\"{spaced}\" ")));
        let address = format!("file://{}", spaced.replace(' ', "%20").replace('é', "%C3%A9"));
        assert_eq!(pasted_images(&format!("{address}\n{plain}")), Some(format!("@\"{spaced}\" @{plain} ")));
        // Anything else is pasted as it is.
        assert_eq!(pasted_images(&notes), None);
        assert_eq!(pasted_images(&format!("look at {plain}")), None);
        assert_eq!(pasted_images("/nowhere/at/all.png"), None);
        assert_eq!(pasted_images("shot.png"), None);
        // What was written is read back as the same files, spaces included.
        let (uploads, missing) = uploads_in(&format!("compare @\"{spaced}\" and @{plain}, me@example.org"), dir.path());
        assert_eq!(uploads.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["Capture d'écran.PNG", "shot.png"]);
        assert!(missing.is_empty());
    }
}
