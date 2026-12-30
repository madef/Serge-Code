//! The follow-up site: what a console cannot show. The screenshots of the
//! pages, compared version by version, the documents of a project in a reader, its
//! mock-ups. Read-only, plain HTTP, local by default; whoever wants it
//! elsewhere puts what they want in front of it. It never shows a conversation.
//!
//! Pages are built here by hand. Their style sheet and their one script are
//! files of this folder, kept in the program and served from fixed addresses:
//! no page carries a style or a script of its own.

mod icons;
mod pages;
mod reader;
mod shots;

use crate::i18n::Lang;
use crate::protocol::SessionInfo;
use crate::service::Service;
use crate::session::Session;
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

type Site = State<Arc<Service>>;

const CSS: &str = include_str!("assets/site.css");
const JS: &str = include_str!("assets/site.js");
const ICON: &str = include_str!("assets/icon.svg");

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<String> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

fn pick(lang: Lang, fr: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Fr => fr,
        Lang::En => en,
    }
}

fn urlencode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

/// The last part of a folder's path: the name a project goes by.
fn name_of(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| dir.display().to_string())
}

/// A folder given in an address, if it is one the user authorized.
fn allowed(service: &Service, dir: &str) -> Option<PathBuf> {
    let path = Path::new(dir).canonicalize().ok()?;
    let shared = service.shared();
    // A session moved to a worktree of its own works there.
    let worktree = shared.paths.worktrees_dir().canonicalize().map(|w| path.starts_with(w)).unwrap_or(false);
    let known = worktree || shared.config.read().unwrap().is_allowed(&path);
    (path.is_dir() && known).then_some(path)
}

/// Year, month, day, hour and minute in UTC from milliseconds since 1970.
fn civil(ms: u64) -> (i64, usize, i64, u64, u64) {
    let seconds = ms / 1000;
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m as usize, d, rest / 3600, rest % 3600 / 60)
}

/// A day as it is read: `30 Dec 2026`.
fn day(ms: u64, lang: Lang) -> String {
    const FR: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, d, _, _) = civil(ms);
    let month = match lang {
        Lang::Fr => FR[m - 1],
        Lang::En => EN[m - 1],
    };
    format!("{d} {month} {y}")
}

/// A moment, written in UTC; the site's script, where it runs, rewrites it
/// in the time of whoever reads the page.
fn moment(ms: u64, lang: Lang) -> String {
    let (y, m, d, hour, minute) = civil(ms);
    format!("<time datetime=\"{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}Z\" data-ms=\"{ms}\">{}, {hour:02}:{minute:02} UTC</time>", day(ms, lang))
}

/// A session as the site knows it: never by its title, which comes from
/// what the user wrote, but by its project, its last activity and its id.
struct Seen {
    info: SessionInfo,
    /// The folder it started in: where it worked before any move into a worktree.
    origin: PathBuf,
    /// The project it belongs to: the repository it started in.
    home: PathBuf,
    /// It works in a worktree made for it.
    moved: bool,
    session: Arc<Session>,
}

/// What every page shows around its content: the projects and their sessions.
struct World {
    lang: Lang,
    projects: Vec<PathBuf>,
    sessions: Vec<Seen>,
}

/// The Git repositories of the authorized folders. Walking them is not
/// free and every page lists them: the answer is kept a few seconds.
fn repositories(roots: &[PathBuf]) -> Vec<PathBuf> {
    type Kept = Option<(Instant, Vec<PathBuf>, Vec<PathBuf>)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    if let Some((when, known, found)) = KEPT.lock().unwrap().as_ref() {
        if when.elapsed() < Duration::from_secs(5) && known == roots {
            return found.clone();
        }
    }
    let found = crate::remote::projects(roots);
    *KEPT.lock().unwrap() = Some((Instant::now(), roots.to_vec(), found.clone()));
    found
}

impl World {
    fn of(service: &Service) -> Self {
        let shared = service.shared();
        let (lang, roots) = {
            let config = shared.config.read().unwrap();
            (Lang::detect(config.language.as_deref()), config.allowed_roots())
        };
        let mut projects = repositories(&roots);
        let worktrees = shared.paths.worktrees_dir();
        let worktrees = worktrees.canonicalize().unwrap_or(worktrees);
        let mut sessions = Vec::new();
        for session in service.sessions() {
            let info = session.info();
            let origin = session.origin();
            // The project is the repository the session started in; a
            // session started outside any repository makes its folder one.
            let home = projects.iter().filter(|project| origin.starts_with(project)).max_by_key(|project| project.as_os_str().len()).cloned().unwrap_or_else(|| origin.clone());
            let moved = info.cwd.starts_with(&worktrees);
            sessions.push(Seen { info, origin, home, moved, session });
        }
        sessions.sort_by_key(|seen| std::cmp::Reverse(seen.info.updated));
        for seen in &sessions {
            if !projects.contains(&seen.home) && allowed(service, &seen.home.to_string_lossy()).is_some() {
                projects.push(seen.home.clone());
            }
        }
        projects.sort_by_key(|project| (name_of(project).to_lowercase(), project.clone()));
        Self { lang, projects, sessions }
    }

    fn say(&self, fr: &'static str, en: &'static str) -> &'static str {
        pick(self.lang, fr, en)
    }

    /// The sessions of a project: those that work in it, and those that
    /// started in it before moving into a worktree.
    fn sessions_of<'a>(&'a self, dir: &'a Path) -> impl Iterator<Item = &'a Seen> + 'a {
        self.sessions.iter().filter(move |seen| seen.info.cwd.starts_with(dir) || seen.origin.starts_with(dir))
    }

    /// The session a folder is the worktree of, when it is one.
    fn worktree_of(&self, dir: &Path) -> Option<&Seen> {
        self.sessions.iter().find(|seen| seen.moved && (seen.info.cwd.starts_with(dir) || dir.starts_with(&seen.info.cwd)))
    }

    /// The project of the list a folder belongs to.
    fn project_of(&self, dir: &Path) -> Option<&PathBuf> {
        self.projects.iter().filter(|project| dir.starts_with(project)).max_by_key(|project| project.as_os_str().len())
    }
}

/// What a page asks of the frame around it.
#[derive(Default)]
struct Frame<'a> {
    title: &'a str,
    /// The project the page is about, lit in the list of projects.
    project: Option<&'a Path>,
    /// The page runs the site's script: the viewer of screenshots, local times.
    script: bool,
    /// The page shows mock-ups, each shut in a frame.
    frames: bool,
}

/// A value no one can guess, new for each page: only the style sheet and
/// the script that carry it are accepted by the browser. Mock-ups are served
/// by this site too, and a page must never be made to load one as its own.
fn nonce() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        use sha2::{Digest, Sha256};
        static TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let turn = TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let digest = Sha256::digest(format!("{}-{}-{turn}", crate::journal::now_ms(), std::process::id()).as_bytes());
        bytes.copy_from_slice(&digest[..16]);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A mark that changes when a file kept in the program changes: its address
/// can then be kept by browsers for good.
fn mark(content: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(content.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

fn marks() -> &'static (String, String) {
    static MARKS: OnceLock<(String, String)> = OnceLock::new();
    MARKS.get_or_init(|| (mark(CSS), mark(JS)))
}

impl World {
    fn page(&self, frame: Frame, body: &str) -> Response {
        let nonce = nonce();
        let (css, js) = marks();
        let lang = match self.lang {
            Lang::Fr => "fr",
            Lang::En => "en",
        };
        let script = if frame.script { format!("<script nonce=\"{nonce}\" src=\"/assets/site.js?v={js}\" defer></script>") } else { String::new() };
        // A worktree is lit as the project its session started in.
        let lit = frame.project.and_then(|dir| self.project_of(dir).or_else(|| self.worktree_of(dir).map(|seen| &seen.home)));
        let mut list = String::new();
        for project in &self.projects {
            let shown = project.display().to_string();
            let name = name_of(project);
            let working = self.sessions.iter().any(|seen| seen.info.working && seen.home == *project);
            let initial: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "·".into());
            list.push_str(&format!(
                "<li><a class=\"side-link{}\" href=\"/p?dir={}\" title=\"{}\"><span class=\"avatar\" aria-hidden=\"true\">{}</span><span class=\"side-name\">{}</span>{}</a></li>",
                if lit == Some(project) { " is-active\" aria-current=\"true" } else { "" },
                urlencode(&shown),
                esc(&shown),
                esc(&initial),
                esc(&name),
                if working { format!("<span class=\"dot is-working\" title=\"{}\"></span>", self.say("au travail", "working")) } else { String::new() }
            ));
        }
        if self.projects.is_empty() {
            list.push_str(&format!("<li class=\"side-empty\">{}</li>", self.say("Aucun projet dans les dossiers autorisés.", "No project in the authorized folders.")));
        }
        let home_lit = if frame.project.is_none() { " is-active\" aria-current=\"page" } else { "" };
        let html = format!(
            "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"dark\"><meta name=\"theme-color\" content=\"#0d0e10\">\
<title>{title} · Serge Code</title><link rel=\"icon\" type=\"image/svg+xml\" href=\"/assets/icon.svg\"><link rel=\"stylesheet\" nonce=\"{nonce}\" href=\"/assets/site.css?v={css}\">{script}</head><body>{sprite}\
<input type=\"checkbox\" id=\"sc-menu\" class=\"menu-state\" aria-label=\"{menu}\">\
<header class=\"topbar\"><a class=\"brand\" href=\"/\">{logo}<span>Serge Code</span></a><label class=\"icon-button menu-button\" for=\"sc-menu\" title=\"{menu}\">{menu_icon}{close_icon}</label></header>\
<aside class=\"side\"><a class=\"brand\" href=\"/\">{logo}<span>Serge Code</span></a>\
<nav class=\"side-nav\" aria-label=\"{projects}\"><a class=\"side-link{home_lit}\" href=\"/\">{home_icon}<span class=\"side-name\">{overview}</span></a>\
<div class=\"side-title\"><span>{projects}</span><span class=\"count\">{count}</span></div><ul class=\"side-list\">{list}</ul></nav>\
<p class=\"side-foot\">{foot} · {version}</p></aside>\
<main class=\"main\">{body}</main></body></html>",
            title = esc(frame.title),
            sprite = icons::SPRITE,
            menu = self.say("Menu", "Menu"),
            logo = icons::LOGO,
            menu_icon = icons::icon("menu"),
            close_icon = icons::icon("close"),
            home_icon = icons::icon("grid"),
            overview = self.say("Vue d'ensemble", "Overview"),
            projects = self.say("Projets", "Projects"),
            count = self.projects.len(),
            foot = self.say("Site de suivi", "Follow-up site"),
            version = env!("CARGO_PKG_VERSION"),
        );
        // Pages show files written by models and by projects. Nothing is
        // loaded but what this site serves under the page's own mark, and
        // the pages that show a document load no script at all.
        let mut policy = format!("default-src 'none'; img-src * data:; style-src 'nonce-{nonce}'; ");
        if frame.script {
            policy.push_str(&format!("script-src 'nonce-{nonce}'; "));
        }
        if frame.frames {
            policy.push_str("frame-src 'self'; ");
        }
        policy.push_str("base-uri 'none'; form-action 'none'");
        let mut answer = Html(html).into_response();
        let headers = answer.headers_mut();
        if let Ok(policy) = HeaderValue::from_str(&policy) {
            headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        }
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        answer
    }
}

/// A file kept in the program. Asked for with its mark, it never changes.
fn asset(kind: &'static str, content: &'static str, marked: bool) -> Response {
    let keep = if marked { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, keep), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], content).into_response()
}

async fn style(query: axum::extract::RawQuery) -> Response {
    asset("text/css; charset=utf-8", CSS, query.0.is_some())
}

async fn script(query: axum::extract::RawQuery) -> Response {
    asset("text/javascript; charset=utf-8", JS, query.0.is_some())
}

async fn icon() -> Response {
    asset("image/svg+xml", ICON, false)
}

pub fn router(service: Arc<Service>) -> Router {
    Router::new()
        .route("/", get(pages::home))
        .route("/s/{id}", get(pages::session))
        .route("/s/{id}/captures/{version}/{file}", get(pages::capture))
        .route("/p", get(pages::project))
        .route("/p/compare", get(pages::compare))
        .route("/p/mockups", get(pages::mockups))
        .route("/doc", get(pages::document))
        .route("/mockup", get(pages::mockup_view))
        .route("/files/{project}/{*rest}", get(pages::mockup))
        .route("/assets/site.css", get(style))
        .route("/assets/site.js", get(script))
        .route("/assets/icon.svg", get(icon))
        .layer(axum::middleware::from_fn_with_state(service.clone(), own_address))
        .with_state(service)
}

/// Answers only when it is asked for by an address of its own: an IP
/// address, `localhost`, or the public address of the configuration. A page
/// on another site that points a name of its own at this machine would
/// otherwise read the site through the visitor's browser.
async fn own_address(State(service): Site, request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let asked = request.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_lowercase();
    let host = asked.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map(|(host, _)| host).unwrap_or(&asked).trim_matches(['[', ']']);
    let public = service.shared().config.read().unwrap().site.public_url.clone().unwrap_or_default().to_lowercase();
    let public = public.split("://").nth(1).unwrap_or("").split(['/', ':']).next().unwrap_or("").to_string();
    if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() || (!public.is_empty() && host == public) {
        return next.run(request).await;
    }
    (StatusCode::FORBIDDEN, "This site answers at its own address only. To publish it under a name, set [site] public_url to that address.").into_response()
}

/// The site while it listens: cancelling stops it, the task ends once the port is free.
pub struct Listening {
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

fn listen(service: &Arc<Service>, config: &crate::config::Site) -> anyhow::Result<Listening> {
    let ip: std::net::IpAddr = config.bind.parse().map_err(|_| anyhow::anyhow!("not an IP address to listen on: {}", config.bind))?;
    let address = std::net::SocketAddr::new(ip, config.port);
    let listener = std::net::TcpListener::bind(address).and_then(|l| l.set_nonblocking(true).map(|_| l)).and_then(tokio::net::TcpListener::from_std).map_err(|error| anyhow::anyhow!("cannot listen on {address}: {error}"))?;
    let stop = CancellationToken::new();
    let (app, stopped, shutdown) = (router(service.clone()), stop.clone(), service.shutdown.clone());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = stopped.cancelled() => {}
                    _ = shutdown.cancelled() => {}
                }
            })
            .await;
    });
    Ok(Listening { stop, task })
}

/// Starts the site when the configuration enables it. A port already taken
/// is logged and leaves the rest of the service running.
pub async fn start(service: &Arc<Service>) {
    let config = service.shared().config.read().unwrap().site.clone();
    tell_models(&config);
    if !config.enabled {
        return;
    }
    match listen(service, &config) {
        Ok(listening) => *service.site.lock().await = Some(listening),
        Err(error) => tracing::warn!("the follow-up site is not started: {error:#}"),
    }
}

/// Changes where the site listens and the address it is published at, keeps
/// that in the configuration, and tells where the site is. An address that
/// cannot be listened on changes nothing.
pub async fn set(service: &Arc<Service>, bind: Option<String>, port: Option<u16>, public_url: Option<String>) -> anyhow::Result<serde_json::Value> {
    let mut running = service.site.lock().await;
    let current = service.shared().config.read().unwrap().site.clone();
    let mut wanted = current.clone();
    if let Some(bind) = bind {
        wanted.bind = bind.trim().to_string();
    }
    if let Some(port) = port {
        wanted.port = port;
    }
    if let Some(public_url) = public_url {
        let public_url = public_url.trim().trim_end_matches('/').to_string();
        wanted.public_url = (!public_url.is_empty()).then_some(public_url);
    }
    let moved = wanted.bind != current.bind || wanted.port != current.port;
    if moved && wanted.enabled {
        // The former port is released first: the new address may overlap it.
        if let Some(former) = running.take() {
            former.stop.cancel();
            let _ = former.task.await;
        }
        match listen(service, &wanted) {
            Ok(listening) => *running = Some(listening),
            Err(error) => {
                *running = listen(service, &current).ok();
                return Err(error);
            }
        }
    }
    if moved || wanted.public_url != current.public_url {
        let mut config = service.shared().config.write().unwrap();
        config.site = wanted.clone();
        config.save(&service.shared().paths)?;
    }
    tell_models(&wanted);
    let networks = wanted.bind.parse::<std::net::IpAddr>().map(|ip| !ip.is_loopback()).unwrap_or(false);
    Ok(serde_json::json!({"enabled": wanted.enabled, "listening": running.is_some(), "bind": wanted.bind, "port": wanted.port, "public_url": wanted.public_url, "local_only": !networks}))
}

/// The address of the site as the user reaches it: the public one when there
/// is one, the local one otherwise; none when the site is off.
fn tell_models(config: &crate::config::Site) {
    let local = format!("http://{}:{}", if config.bind == "0.0.0.0" { "127.0.0.1" } else { &config.bind }, config.port);
    crate::prompt::set_site(config.enabled.then(|| config.public_url.clone().unwrap_or(local)));
}
