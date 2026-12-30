//! The follow-up site: what a console cannot show. Before/after screenshots
//! of a session, the documents of a project, its mock-ups. Read-only, plain
//! HTTP, local by default; whoever wants it elsewhere puts what they want in
//! front of it. It never shows a conversation.

use crate::i18n::Lang;
use crate::project::Project;
use crate::service::Service;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

type Site = State<Arc<Service>>;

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

fn lang(service: &Service) -> Lang {
    Lang::detect(service.shared().config.read().unwrap().language.as_deref())
}

fn pick(lang: Lang, fr: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Fr => fr,
        Lang::En => en,
    }
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:1100px;margin:2rem auto;padding:0 1rem;color:#222;background:#fafafa}\
h1{font-size:1.6rem}h2{font-size:1.2rem;margin-top:2rem;border-bottom:1px solid #ddd;padding-bottom:.3rem}a{color:#0b57d0;text-decoration:none}a:hover{text-decoration:underline}\
.muted{color:#666;font-size:.9rem}ul.plain{list-style:none;padding:0}ul.plain li{padding:.3rem 0}.badge{background:#e8f0fe;border-radius:1rem;padding:.1rem .6rem;font-size:.8rem}\
.pair{display:grid;grid-template-columns:1fr 1fr;gap:1rem;margin:1rem 0 2rem}.pair figure{margin:0}.pair img{max-width:100%;border:1px solid #ccc;background:#fff}\
.pair figcaption{font-size:.85rem;color:#555;margin-bottom:.3rem}pre{background:#f0f0f0;padding:1rem;overflow:auto}code{background:#f0f0f0;padding:0 .2rem}\
table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:.3rem .6rem}nav{margin-bottom:1rem}";

fn page(title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{} · Serge Code</title><style>{STYLE}</style></head><body><nav><a href=\"/\">Serge Code</a></nav>{body}</body></html>",
        esc(title)
    );
    // Pages show files written by models and by projects: no script runs here.
    ([(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src * data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'")], Html(html)).into_response()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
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

/// How a session is named on the site: by its project and its last
/// activity. Its title comes from what the user wrote, and conversations
/// are not shown here.
fn label(info: &crate::protocol::SessionInfo) -> String {
    let project = info.cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| info.cwd.display().to_string());
    format!("{} · {} · {}", esc(&project), day(info.updated), esc(&info.id))
}

/// A date and time in UTC from milliseconds since 1970: `2026-12-30 14:05`.
fn day(ms: u64) -> String {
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
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60)
}

async fn home(State(service): Site) -> Response {
    let lang = lang(&service);
    let mut body = format!("<h1>Serge Code</h1><h2>{}</h2><ul class=\"plain\">", pick(lang, "Sessions", "Sessions"));
    let mut sessions: Vec<_> = service.sessions().iter().map(|s| s.info()).collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated));
    for info in &sessions {
        let state = if info.working {
            format!(" <span class=\"badge\">{}</span>", pick(lang, "au travail", "working"))
        } else if info.queued > 0 {
            format!(" <span class=\"badge\">{}</span>", pick(lang, "en attente", "queued"))
        } else {
            String::new()
        };
        let title = label(info);
        body.push_str(&format!("<li><a href=\"/s/{}\">{title}</a>{state}<br><span class=\"muted\">{}</span></li>", info.id, esc(&info.cwd.display().to_string())));
    }
    if sessions.is_empty() {
        body.push_str(&format!("<li class=\"muted\">{}</li>", pick(lang, "Aucune session.", "No session.")));
    }
    body.push_str(&format!("</ul><h2>{}</h2><ul class=\"plain\">", pick(lang, "Projets", "Projects")));
    let roots = service.shared().config.read().unwrap().allowed_roots();
    for project in crate::remote::projects(&roots) {
        let shown = project.display().to_string();
        body.push_str(&format!("<li><a href=\"/p?dir={}\">{}</a></li>", urlencode(&shown), esc(&shown)));
    }
    body.push_str("</ul>");
    page("Serge Code", &body)
}

fn urlencode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The screenshots of one set: for each file name, whether it exists before and after.
fn pairs(set: &Path) -> BTreeMap<String, (bool, bool)> {
    let mut found: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for (index, label) in ["before", "after"].iter().enumerate() {
        let Ok(entries) = std::fs::read_dir(set.join(label)) else {
            continue;
        };
        for name in entries.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| n.ends_with(".png")) {
            let entry = found.entry(name).or_default();
            if index == 0 {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
        }
    }
    found
}

async fn session(State(service): Site, UrlPath(id): UrlPath<String>) -> Response {
    let Some(session) = service.sessions().into_iter().find(|s| s.id == id) else {
        return not_found();
    };
    let lang = lang(&service);
    let info = session.info();
    let folder = info.cwd.display().to_string();
    let mut body = format!(
        "<h1>{}</h1><p class=\"muted\">{} · <a href=\"/p?dir={}\">{}</a></p>",
        label(&info),
        esc(&folder),
        urlencode(&folder),
        pick(lang, "documents et maquettes du projet", "documents and mock-ups of the project")
    );
    let base = session.dir().join("captures");
    let mut sets: Vec<u32> = std::fs::read_dir(&base).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).collect()).unwrap_or_default();
    sets.sort_by_key(|n| std::cmp::Reverse(*n));
    if sets.is_empty() {
        body.push_str(&format!("<p>{}</p>", pick(lang, "Pas encore de captures avant-après pour cette session.", "No before/after screenshots for this session yet.")));
    }
    for set in sets {
        body.push_str(&format!("<h2 id=\"set-{set}\">{} {set}</h2>", pick(lang, "Avant-après", "Before/after")));
        for (name, (before, after)) in pairs(&base.join(set.to_string())) {
            body.push_str(&format!("<p><strong>{}</strong></p><div class=\"pair\">", esc(name.trim_end_matches(".png"))));
            for (label, exists, caption) in [("before", before, pick(lang, "Avant", "Before")), ("after", after, pick(lang, "Après", "After"))] {
                if exists {
                    let address = format!("/s/{id}/captures/{set}/{label}/{name}");
                    body.push_str(&format!("<figure><figcaption>{caption}</figcaption><a href=\"{address}\"><img src=\"{address}\" alt=\"{caption}\" loading=\"lazy\"></a></figure>"));
                } else {
                    body.push_str(&format!("<figure><figcaption>{caption}</figcaption><span class=\"muted\">—</span></figure>"));
                }
            }
            body.push_str("</div>");
        }
    }
    page(&info.id, &body)
}

async fn capture(State(service): Site, UrlPath((id, set, label, file)): UrlPath<(String, u32, String, String)>) -> Response {
    let Some(session) = service.sessions().into_iter().find(|s| s.id == id) else {
        return not_found();
    };
    if !matches!(label.as_str(), "before" | "after") || !file.ends_with(".png") || file.contains('/') || file.contains("..") {
        return not_found();
    }
    match tokio::fs::read(session.dir().join("captures").join(set.to_string()).join(label).join(file)).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
        Err(_) => not_found(),
    }
}

async fn project(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let Some(dir) = query.get("dir").and_then(|dir| allowed(&service, dir)) else {
        return not_found();
    };
    let lang = lang(&service);
    let declared = Project::load(&dir);
    let shown = dir.display().to_string();
    let mut body = format!("<h1>{}</h1><p class=\"muted\">{}</p>", esc(dir.file_name().and_then(|n| n.to_str()).unwrap_or(&shown)), esc(&shown));
    if !declared.site.links.is_empty() {
        body.push_str(&format!("<h2>{}</h2><ul class=\"plain\">", pick(lang, "Liens", "Links")));
        for link in &declared.site.links {
            body.push_str(&format!("<li><a href=\"{}\" rel=\"noreferrer\">{}</a></li>", esc(&link.url), esc(&link.title)));
        }
        body.push_str("</ul>");
    }
    body.push_str(&format!("<h2>{}</h2><ul class=\"plain\">", pick(lang, "Documents", "Documents")));
    let documents = declared.documents(&dir);
    for document in &documents {
        let name = document.display().to_string();
        body.push_str(&format!("<li><a href=\"/doc?dir={}&file={}\">{}</a></li>", urlencode(&shown), urlencode(&name), esc(&name)));
    }
    if documents.is_empty() {
        body.push_str(&format!("<li class=\"muted\">{}</li>", pick(lang, "Aucun document.", "No document.")));
    }
    body.push_str(&format!("</ul><h2>{}</h2><ul class=\"plain\">", pick(lang, "Maquettes", "Mock-ups")));
    let mockups = declared.mockups(&dir);
    for mockup in &mockups {
        let name = mockup.display().to_string();
        body.push_str(&format!("<li><a href=\"/files/{}/{}\">{}</a></li>", hex(&shown), urlencode(&name), esc(&name)));
    }
    if mockups.is_empty() {
        body.push_str(&format!("<li class=\"muted\">{}</li>", pick(lang, "Aucune maquette (dossier maquettes/ ou mockups/).", "No mock-up (folder maquettes/ or mockups/).")));
    }
    body.push_str(&format!("</ul><h2>{}</h2><ul class=\"plain\">", pick(lang, "Sessions de ce projet", "Sessions of this project")));
    for info in service.sessions().iter().map(|s| s.info()).filter(|i| i.cwd.starts_with(&dir)) {
        body.push_str(&format!("<li><a href=\"/s/{}\">{}</a></li>", info.id, label(&info)));
    }
    body.push_str("</ul>");
    page(&shown, &body)
}

async fn document(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let (Some(dir), Some(file)) = (query.get("dir").and_then(|dir| allowed(&service, dir)), query.get("file")) else {
        return not_found();
    };
    // Only the files the project page lists can be read: no path is trusted.
    let declared = Project::load(&dir);
    let Some(relative) = declared.documents(&dir).into_iter().find(|d| d.display().to_string() == *file) else {
        return not_found();
    };
    // Checked again where it is read: the file must be in the project for real.
    let Some(real) = crate::project::inside(&dir, &dir.join(&relative)) else {
        return not_found();
    };
    let Ok(text) = tokio::fs::read_to_string(real).await else {
        return not_found();
    };
    let mut rendered = String::new();
    if file.ends_with(".txt") {
        rendered = format!("<pre>{}</pre>", esc(&text));
    } else {
        // HTML written in a document is shown as text, not run as part of the site.
        use pulldown_cmark::Event;
        let parser = pulldown_cmark::Parser::new_ext(&text, pulldown_cmark::Options::ENABLE_TABLES | pulldown_cmark::Options::ENABLE_STRIKETHROUGH).map(|event| match event {
            Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
            other => other,
        });
        pulldown_cmark::html::push_html(&mut rendered, parser);
    }
    let back = format!("<p class=\"muted\"><a href=\"/p?dir={}\">{}</a> / {}</p>", urlencode(&dir.display().to_string()), esc(&dir.display().to_string()), esc(file));
    page(file, &format!("{back}{rendered}"))
}

async fn mockup(State(service): Site, UrlPath((project, rest)): UrlPath<(String, String)>) -> Response {
    let Some(dir) = unhex(&project).and_then(|dir| allowed(&service, &dir)) else {
        return not_found();
    };
    let Some(folder) = Project::load(&dir).mockups_dir(&dir).and_then(|f| f.canonicalize().ok()) else {
        return not_found();
    };
    let Ok(path) = dir.join(&rest).canonicalize() else {
        return not_found();
    };
    if !path.starts_with(&folder) || !path.is_file() {
        return not_found();
    }
    let kind = match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        _ => "application/octet-stream",
    };
    match tokio::fs::read(&path).await {
        // A mock-up is a page written for the project, often by a model: it
        // runs shut in, without access to the rest of the site.
        Ok(bytes) => ([(header::CONTENT_TYPE, kind), (header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts")], bytes).into_response(),
        Err(_) => not_found(),
    }
}

pub fn router(service: Arc<Service>) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/s/{id}", get(session))
        .route("/s/{id}/captures/{set}/{label}/{file}", get(capture))
        .route("/p", get(project))
        .route("/doc", get(document))
        .route("/files/{project}/{*rest}", get(mockup))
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
    let networks = wanted.bind.parse::<std::net::IpAddr>().map(|ip| !ip.is_loopback()).unwrap_or(false);
    Ok(serde_json::json!({"enabled": wanted.enabled, "listening": running.is_some(), "bind": wanted.bind, "port": wanted.port, "public_url": wanted.public_url, "local_only": !networks}))
}
