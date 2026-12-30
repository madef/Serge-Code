//! The pages of the site: the projects, one project and its tabs, a session.

use super::icons::icon;
use super::reader::{self, Target};
use super::shots::{self, Version};
use super::{allowed, day, esc, hex, moment, name_of, not_found, unhex, urlencode, Frame, Seen, Site, World};
use crate::project::Project;
use crate::service::Service;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// A path as it is read: the user's own folder is `~`.
fn short(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn project_address(dir: &Path) -> String {
    format!("/p?dir={}", urlencode(&dir.display().to_string()))
}

fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "·".into())
}

impl World {
    /// `3 sessions`, `1 session`: a number and what it counts.
    fn count(&self, number: usize, fr: (&'static str, &'static str), en: (&'static str, &'static str)) -> String {
        let (one, many) = match self.lang {
            crate::i18n::Lang::Fr => fr,
            crate::i18n::Lang::En => en,
        };
        format!("{number} {}", if number > 1 { many } else { one })
    }

    fn sets(&self, number: usize) -> String {
        self.count(number, ("série de captures", "séries de captures"), ("set of screenshots", "sets of screenshots"))
    }

    /// What a session is doing, as a dot and a word. Nothing of what is said in it.
    fn state(&self, seen: &Seen) -> (&'static str, Option<&'static str>) {
        if seen.info.asking {
            ("dot is-working", Some(self.say("attend une réponse", "waiting for an answer")))
        } else if seen.info.working {
            ("dot is-working", Some(self.say("au travail", "working")))
        } else if seen.info.queued > 0 {
            ("dot is-waiting", Some(self.say("en attente", "queued")))
        } else {
            ("dot", None)
        }
    }

    /// Sessions as rows: their id, their project, their folder, their last activity.
    fn rows(&self, sessions: &[&Seen], with_project: bool) -> String {
        if sessions.is_empty() {
            return format!("<p class=\"none\">{}</p>", self.say("Aucune session pour l'instant.", "No session yet."));
        }
        let mut rows = format!("<ul class=\"rows{}\">", if with_project { " has-project" } else { "" });
        for seen in sessions {
            let (dot, word) = self.state(seen);
            let badge = word.map(|word| format!("<span class=\"badge is-accent\">{word}</span>")).unwrap_or_default();
            let project = if with_project { format!("<span class=\"row-project\">{}</span>", esc(&name_of(&seen.home))) } else { String::new() };
            let sets = shots::sets(&shots::of_session(&seen.session));
            let shots = if sets > 0 { format!("{}{sets}", icon("compare")) } else { String::new() };
            rows.push_str(&format!(
                "<li><a class=\"row\" href=\"/s/{id}\"><span class=\"row-id\"><span class=\"{dot}\"></span><code>{id}</code>{badge}</span>{project}<span class=\"row-path\" title=\"{full}\">{moved}{folder}</span><span class=\"row-count\" title=\"{sets_title}\">{shots}</span><span class=\"row-time\">{time}</span>{chevron}</a></li>",
                id = esc(&seen.info.id),
                full = esc(&seen.info.cwd.display().to_string()),
                moved = if seen.moved { icon("branch") } else { String::new() },
                folder = if seen.moved { self.say("worktree de la session", "worktree of the session").to_string() } else { esc(&short(&seen.info.cwd)) },
                sets_title = self.sets(sets),
                time = moment(seen.info.updated, self.lang),
                chevron = icon("chevron"),
            ));
        }
        rows.push_str("</ul>");
        rows
    }
}

pub(super) async fn home(State(service): Site) -> Response {
    let world = World::of(&service);
    let mut body = format!(
        "<header class=\"page-head\"><h1>{}</h1><p class=\"lead\">{}</p></header>",
        world.say("Projets", "Projects"),
        world.say("Ce que la console ne montre pas : les captures avant et après chaque changement, les documents, les maquettes.", "What a console cannot show: screenshots before and after each change, documents, mock-ups.")
    );
    // Projects that have screenshots come first, with what they last looked like.
    let mut cards = String::new();
    let mut tiles: Vec<(u64, String)> = Vec::new();
    for project in &world.projects {
        let sessions: Vec<&Seen> = world.sessions.iter().filter(|seen| seen.home == *project).collect();
        let mut versions: Vec<Version> = sessions.iter().flat_map(|seen| shots::of_session(&seen.session)).collect();
        shots::in_order(&mut versions);
        let name = name_of(project);
        let active = sessions.iter().map(|seen| seen.info.updated).max().unwrap_or(0);
        let working = sessions.iter().any(|seen| seen.info.working);
        let dot = if working { format!("<span class=\"dot is-working\" title=\"{}\"></span>", world.say("au travail", "working")) } else { String::new() };
        let sessions_title = world.count(sessions.len(), ("session", "sessions"), ("session", "sessions"));
        let cover = versions.last().and_then(|version| shots::cover(version, &shots::pages_of(&Project::load(project))).map(|file| version.address(file)));
        let Some(cover) = cover else {
            let sessions = if sessions.is_empty() { String::new() } else { format!("<span class=\"tile-meta\" title=\"{sessions_title}\">{dot}{}{}</span>", icon("terminal"), sessions.len()) };
            tiles.push((
                active,
                format!(
                    "<a class=\"tile\" href=\"{}\" title=\"{}\"><span class=\"avatar\" aria-hidden=\"true\">{}</span><span class=\"tile-text\"><strong>{}</strong><span class=\"tile-path\">{}</span></span>{sessions}</a>",
                    project_address(project),
                    esc(&project.display().to_string()),
                    esc(&initial(&name)),
                    esc(&name),
                    esc(&short(project))
                ),
            ));
            continue;
        };
        cards.push_str(&format!(
            "<a class=\"card\" href=\"{address}\"><span class=\"card-cover\"><img src=\"{cover}\" alt=\"\" loading=\"lazy\"></span><span class=\"card-body\"><span class=\"card-title\"><span class=\"avatar\" aria-hidden=\"true\">{letter}</span><strong>{name}</strong>{dot}</span><span class=\"card-path\" title=\"{full}\">{path}</span><span class=\"card-meta\"><span title=\"{sessions_title}\">{terminal}{sessions}</span><span title=\"{sets_title}\">{compare}{sets}</span><span class=\"card-time\">{time}</span></span></span></a>",
            address = project_address(project),
            cover = esc(&cover),
            letter = esc(&initial(&name)),
            name = esc(&name),
            full = esc(&project.display().to_string()),
            path = esc(&short(project)),
            terminal = icon("terminal"),
            sessions = sessions.len(),
            sets_title = world.sets(shots::sets(&versions)),
            compare = icon("compare"),
            sets = shots::sets(&versions),
            time = moment(active, world.lang),
        ));
    }
    if !cards.is_empty() {
        body.push_str(&format!("<div class=\"cards\">{cards}</div>"));
    }
    if !tiles.is_empty() {
        if !cards.is_empty() {
            body.push_str(&format!("<div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div>", world.say("Autres projets", "Other projects"), tiles.len()));
        }
        // Those a session worked in come first; the list keeps its order otherwise.
        tiles.sort_by_key(|(active, _)| std::cmp::Reverse(*active));
        body.push_str("<div class=\"tiles\">");
        for (_, tile) in &tiles {
            body.push_str(tile);
        }
        body.push_str("</div>");
    }
    if world.projects.is_empty() {
        body.push_str(&format!(
            "<div class=\"empty\">{}<h3>{}</h3><p>{}</p></div>",
            icon("folder"),
            world.say("Aucun projet", "No project"),
            world.say("Les dépôts Git des dossiers autorisés apparaissent ici. <code>/autoriser CHEMIN</code> en ajoute un depuis la console.", "The Git repositories of the authorized folders appear here. <code>/authorize PATH</code> adds one from the console.")
        ));
    }
    let sessions: Vec<&Seen> = world.sessions.iter().collect();
    body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div>{}</section>", world.say("Sessions", "Sessions"), sessions.len(), world.rows(&sessions, true)));
    world.page(Frame { title: world.say("Projets", "Projects"), script: true, ..Frame::default() }, &body)
}

/// A project as its pages need it: what it declares, what it holds.
struct Shown {
    dir: PathBuf,
    declared: Project,
    documents: Vec<PathBuf>,
    mockups: Vec<PathBuf>,
    /// Every screenshot of its sessions, in the order of time.
    versions: Vec<Version>,
    pages: Vec<(String, String)>,
}

impl Shown {
    fn of(service: &Service, world: &World, query: &HashMap<String, String>) -> Option<Self> {
        let dir = query.get("dir").and_then(|dir| allowed(service, dir))?;
        let declared = Project::load(&dir);
        let mut versions: Vec<Version> = world.sessions_of(&dir).flat_map(|seen| shots::of_session(&seen.session)).collect();
        shots::in_order(&mut versions);
        Some(Self { documents: declared.documents(&dir), mockups: declared.mockups(&dir), pages: shots::pages_of(&declared), versions, declared, dir })
    }

    fn query(&self) -> String {
        format!("dir={}", urlencode(&self.dir.display().to_string()))
    }

    fn document_address(&self, file: &str) -> String {
        format!("/doc?{}&file={}", self.query(), urlencode(file))
    }

    /// The address of a mock-up as a file, served shut in.
    fn file_address(&self, file: &str) -> String {
        format!("/files/{}/{}", hex(&self.dir.display().to_string()), urlencode(file))
    }

    /// Where a mock-up is looked at: pages and images on a page of the site, anything else as the file itself.
    fn mockup_address(&self, file: &str) -> String {
        match kind(file) {
            Kind::Page | Kind::Image => format!("/mockup?{}&file={}", self.query(), urlencode(file)),
            Kind::Other => self.file_address(file),
        }
    }

    /// The top of every page of the project: where it is, and its tabs.
    fn head(&self, world: &World, tab: &str, trail: &[(String, Option<String>)]) -> String {
        let name = name_of(&self.dir);
        let mut crumbs = format!("<nav class=\"crumbs\"><a href=\"/\">{}</a>", world.say("Projets", "Projects"));
        if tab == "overview" && trail.is_empty() {
            crumbs.push_str(&format!("{}<span>{}</span>", icon("chevron"), esc(&name)));
        } else {
            crumbs.push_str(&format!("{}<a href=\"{}\">{}</a>", icon("chevron"), project_address(&self.dir), esc(&name)));
        }
        for (text, address) in trail {
            match address {
                Some(address) => crumbs.push_str(&format!("{}<a href=\"{}\">{}</a>", icon("chevron"), esc(address), esc(text))),
                None => crumbs.push_str(&format!("{}<span>{}</span>", icon("chevron"), esc(text))),
            }
        }
        crumbs.push_str("</nav>");
        let tabs = [
            ("overview", project_address(&self.dir), "grid", world.say("Aperçu", "Overview"), None),
            ("compare", format!("/p/compare?{}", self.query()), "compare", world.say("Avant-après", "Before/after"), Some(shots::sets(&self.versions))),
            ("documents", format!("/doc?{}", self.query()), "file", world.say("Documents", "Documents"), Some(self.documents.len())),
            ("mockups", format!("/p/mockups?{}", self.query()), "layout", world.say("Maquettes", "Mock-ups"), Some(self.mockups.len())),
        ];
        let mut bar = String::from("<nav class=\"tabs\">");
        for (key, address, symbol, text, number) in tabs {
            bar.push_str(&format!(
                "<a class=\"tab{}\" href=\"{address}\">{}<span>{text}</span>{}</a>",
                if key == tab { " is-active\" aria-current=\"page" } else { "" },
                icon(symbol),
                number.map(|n| format!("<span class=\"count\">{n}</span>")).unwrap_or_default()
            ));
        }
        bar.push_str("</nav>");
        // The worktree of a session is told from the project it comes from.
        let worktree = world.worktree_of(&self.dir).map(|seen| format!("<span class=\"badge\">{}{} {}</span>", icon("branch"), world.say("worktree de", "worktree of"), esc(&name_of(&seen.home)))).unwrap_or_default();
        format!(
            "<header class=\"page-head has-tabs\">{crumbs}<div class=\"title-row\"><span class=\"avatar is-large\" aria-hidden=\"true\">{}</span><div class=\"title-text\"><h1>{}{worktree}</h1><p class=\"path\">{}</p></div></div>{bar}</header>",
            esc(&initial(&name)),
            esc(&name),
            esc(&self.dir.display().to_string())
        )
    }
}

enum Kind {
    Page,
    Image,
    Other,
}

fn kind(file: &str) -> Kind {
    match Path::new(file).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => Kind::Page,
        "png" | "jpg" | "jpeg" | "webp" | "svg" => Kind::Image,
        _ => Kind::Other,
    }
}

/// A file of a list: its name, and the folder it is in.
fn file_row(address: &str, symbol: &str, file: &Path, outside: bool) -> String {
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let folder = file.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| format!("<span class=\"file-folder\">{}/</span>", esc(&p.display().to_string()))).unwrap_or_default();
    format!("<li><a class=\"file\" href=\"{}\"{}>{}<span class=\"file-name\">{}</span>{folder}</a></li>", esc(address), if outside { " target=\"_blank\" rel=\"noreferrer noopener\"" } else { "" }, icon(symbol), esc(&name))
}

/// An address of the web a page may link to.
fn web(address: &str) -> bool {
    let lower = address.to_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

pub(super) async fn project(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = World::of(&service);
    let Some(shown) = Shown::of(&service, &world, &query) else {
        return not_found();
    };
    let mut body = shown.head(&world, "overview", &[]);
    body.push_str("<div class=\"overview\"><div class=\"overview-main\">");

    // The last set of screenshots, as a way into the viewer.
    let compare = format!("/p/compare?{}", shown.query());
    body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2>", world.say("Dernières captures", "Latest screenshots")));
    match shown.versions.last() {
        Some(last) => {
            body.push_str(&format!("<a class=\"more\" href=\"{compare}\">{}{}</a></div>", world.say("Comparer les versions", "Compare the versions"), icon("right")));
            let anchor = last.anchor(true);
            body.push_str(&format!("<a class=\"latest\" href=\"{compare}#{}\">", esc(&anchor)));
            for version in shown.versions.iter().filter(|v| v.session == last.session && v.set == last.set) {
                let Some(file) = shots::cover(version, &shown.pages) else {
                    continue;
                };
                let label = if version.label == "before" { world.say("Avant", "Before") } else { world.say("Après", "After") };
                body.push_str(&format!("<figure class=\"latest-shot\"><figcaption><span class=\"badge{}\">{label}</span></figcaption><img src=\"{}\" alt=\"{label}\" loading=\"lazy\"></figure>", if version.label == "after" { " is-accent" } else { "" }, esc(&version.address(file))));
            }
            body.push_str(&format!(
                "</a><p class=\"block-note\">{} {} · <code>{}</code> · {} · {}</p>",
                world.say("Série", "Set"),
                last.set,
                esc(&last.session),
                moment(last.time, world.lang),
                world.sets(shots::sets(&shown.versions))
            ));
        }
        None => body.push_str(&format!("</div>{}", shots::viewer(world.lang, &[], &shown.pages, true))),
    }
    body.push_str("</section>");

    let sessions: Vec<&Seen> = world.sessions_of(&shown.dir).collect();
    body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div>{}</section>", world.say("Sessions", "Sessions"), sessions.len(), world.rows(&sessions, false)));
    body.push_str("</div><div class=\"overview-side\">");

    body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div>", world.say("Documents", "Documents"), shown.documents.len()));
    if shown.documents.is_empty() {
        body.push_str(&format!("<p class=\"none\">{}</p>", world.say("Aucun document (README.md, dossier docs/).", "No document (README.md, folder docs/).")));
    } else {
        body.push_str("<ul class=\"files\">");
        for document in &shown.documents {
            body.push_str(&file_row(&shown.document_address(&document.display().to_string()), "file", document, false));
        }
        body.push_str("</ul>");
    }
    body.push_str("</section>");

    body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div>", world.say("Maquettes", "Mock-ups"), shown.mockups.len()));
    if shown.mockups.is_empty() {
        body.push_str(&format!("<p class=\"none\">{}</p>", world.say("Aucune maquette (dossier maquettes/ ou mockups/).", "No mock-up (folder maquettes/ or mockups/).")));
    } else {
        body.push_str("<ul class=\"files\">");
        for mockup in &shown.mockups {
            let name = mockup.display().to_string();
            let (symbol, outside) = match kind(&name) {
                Kind::Page => ("layout", false),
                Kind::Image => ("image", false),
                Kind::Other => ("file", true),
            };
            body.push_str(&file_row(&shown.mockup_address(&name), symbol, mockup, outside));
        }
        body.push_str("</ul>");
    }
    body.push_str("</section>");

    let links: Vec<_> = shown.declared.site.links.iter().filter(|link| web(&link.url)).collect();
    if !links.is_empty() {
        body.push_str(&format!("<section class=\"block\"><div class=\"block-head\"><h2>{}</h2><span class=\"count\">{}</span></div><ul class=\"files\">", world.say("Liens", "Links"), links.len()));
        for link in links {
            let host = link.url.split("://").nth(1).unwrap_or(&link.url).split('/').next().unwrap_or("");
            body.push_str(&format!("<li><a class=\"file\" href=\"{}\" target=\"_blank\" rel=\"noreferrer noopener\">{}<span class=\"file-name\">{}</span><span class=\"file-folder\">{}</span>{}</a></li>", esc(&link.url), icon("link"), esc(&link.title), esc(host), icon("external")));
        }
        body.push_str("</ul></section>");
    }
    body.push_str("</div></div>");
    world.page(Frame { title: &name_of(&shown.dir), project: Some(&shown.dir), script: true, ..Frame::default() }, &body)
}

/// Every screenshot of a project, compared version by version.
pub(super) async fn compare(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = World::of(&service);
    let Some(shown) = Shown::of(&service, &world, &query) else {
        return not_found();
    };
    let body = format!("{}{}", shown.head(&world, "compare", &[]), shots::viewer(world.lang, &shown.versions, &shown.pages, true));
    let title = format!("{} · {}", world.say("Avant-après", "Before/after"), name_of(&shown.dir));
    world.page(Frame { title: &title, project: Some(&shown.dir), script: true, ..Frame::default() }, &body)
}

pub(super) async fn session(State(service): Site, UrlPath(id): UrlPath<String>) -> Response {
    let world = World::of(&service);
    let Some(seen) = world.sessions.iter().find(|seen| seen.info.id == id) else {
        return not_found();
    };
    let (dot, word) = world.state(seen);
    let project = name_of(&seen.home);
    let home = allowed(&service, &seen.home.to_string_lossy()).map(|dir| project_address(&dir));
    let linked = |text: &str| match &home {
        Some(address) => format!("<a href=\"{address}\">{}</a>", esc(text)),
        None => esc(text),
    };
    let versions = shots::of_session(&seen.session);
    let folder = seen.info.cwd.display().to_string();
    let mut body = format!(
        "<header class=\"page-head\"><nav class=\"crumbs\"><a href=\"/\">{projects}</a>{chevron}{project_link}{chevron}<span>{session} {id}</span></nav>\
<div class=\"title-row\"><span class=\"avatar is-large\" aria-hidden=\"true\">{terminal}</span><div class=\"title-text\"><h1>{session} <code>{id}</code>{badge}</h1><p class=\"path\">{folder}</p></div></div><dl class=\"facts\">",
        projects = world.say("Projets", "Projects"),
        chevron = icon("chevron"),
        project_link = linked(&project),
        session = world.say("Session", "Session"),
        id = esc(&seen.info.id),
        terminal = icon("terminal"),
        badge = word.map(|word| format!("<span class=\"badge is-accent\"><span class=\"{dot}\"></span>{word}</span>")).unwrap_or_default(),
        folder = esc(&folder),
    );
    let mut fact = |term: &str, value: String| body.push_str(&format!("<div><dt>{term}</dt><dd>{value}</dd></div>"));
    fact(world.say("Projet", "Project"), linked(&project));
    if seen.moved {
        fact(
            world.say("Dossier de travail", "Working folder"),
            format!("{}<a href=\"/p?dir={}\">{}</a>", icon("branch"), urlencode(&folder), world.say("son worktree : documents et maquettes tels qu'elle les a modifiés", "its worktree: documents and mock-ups as it changed them")),
        );
    }
    fact(world.say("Dernière activité", "Last activity"), moment(seen.info.updated, world.lang));
    fact(world.say("Captures", "Screenshots"), world.sets(shots::sets(&versions)));
    body.push_str("</dl></header>");
    body.push_str(&format!("<div class=\"block-head\"><h2>{}</h2></div>{}", world.say("Avant-après", "Before/after"), shots::viewer(world.lang, &versions, &shots::pages_of(&Project::load(&seen.info.cwd)), false)));
    let title = format!("{} {}", world.say("Session", "Session"), seen.info.id);
    world.page(Frame { title: &title, project: Some(&seen.home), script: true, ..Frame::default() }, &body)
}

pub(super) async fn capture(State(service): Site, UrlPath((id, set, label, file)): UrlPath<(String, u32, String, String)>) -> Response {
    let Some(session) = service.sessions().into_iter().find(|s| s.id == id) else {
        return not_found();
    };
    if !matches!(label.as_str(), "before" | "after") || !file.ends_with(".png") || file.contains('/') || file.contains("..") {
        return not_found();
    }
    match tokio::fs::read(session.dir().join("captures").join(set.to_string()).join(label).join(file)).await {
        // A screenshot is written once: the viewer may go back to it without asking again.
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=600")], bytes).into_response(),
        Err(_) => not_found(),
    }
}

/// A path written in a document, from the folder of that document, as a
/// path of the project. `None` when it leaves the project.
fn within(folder: &Path, written: &str) -> Option<String> {
    let start = if written.starts_with('/') { PathBuf::new() } else { folder.to_path_buf() };
    let mut parts: Vec<String> = start.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    for part in Path::new(written.trim_start_matches('/')).components() {
        match part {
            Component::Normal(name) => parts.push(name.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

pub(super) async fn document(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = World::of(&service);
    let Some(shown) = Shown::of(&service, &world, &query) else {
        return not_found();
    };
    let names: Vec<String> = shown.documents.iter().map(|d| d.display().to_string()).collect();
    // Without a name, the first document: the README when there is one.
    let Some(file) = query.get("file").cloned().or_else(|| names.first().cloned()) else {
        let body = format!(
            "{}<div class=\"empty\">{}<h3>{}</h3><p>{}</p></div>",
            shown.head(&world, "documents", &[]),
            icon("file"),
            world.say("Aucun document", "No document"),
            world.say("Le site montre <code>README.md</code> et le dossier <code>docs/</code>, ou ce que le projet nomme sous <code>[site] docs</code> dans <code>.serge-code/project.toml</code>.", "The site shows <code>README.md</code> and the folder <code>docs/</code>, or what the project names under <code>[site] docs</code> in <code>.serge-code/project.toml</code>.")
        );
        return world.page(Frame { title: world.say("Documents", "Documents"), project: Some(&shown.dir), ..Frame::default() }, &body);
    };
    // Only the files the project page lists can be read: no path is trusted.
    let Some(position) = names.iter().position(|name| *name == file) else {
        return not_found();
    };
    // Checked again where it is read: the file must be in the project for real.
    let Some(real) = crate::project::inside(&shown.dir, &shown.dir.join(&shown.documents[position])) else {
        return not_found();
    };
    let Ok(text) = tokio::fs::read_to_string(&real).await else {
        return not_found();
    };
    let folder = shown.documents[position].parent().map(Path::to_path_buf).unwrap_or_default();
    let mockups: Vec<String> = shown.mockups.iter().map(|m| m.display().to_string()).collect();
    // Where what the document points at is on the site: another document,
    // a mock-up, the web. Anything else in the project is not served.
    let local = |address: &str, documents: bool| -> Target {
        if web(address) {
            return Target::To(address.to_string());
        }
        if address.contains(':') || address.starts_with("//") {
            return Target::Nowhere;
        }
        let (path, part) = address.split_once('#').map(|(path, part)| (path, format!("#{part}"))).unwrap_or((address, String::new()));
        let path = path.split('?').next().unwrap_or("");
        if path.is_empty() {
            return if documents { Target::To(part) } else { Target::Nowhere };
        }
        match within(&folder, &path.replace("%20", " ")) {
            Some(path) if documents && names.contains(&path) => Target::To(format!("{}{part}", shown.document_address(&path))),
            Some(path) if mockups.contains(&path) => Target::To(if documents { shown.mockup_address(&path) } else { shown.file_address(&path) }),
            _ => Target::Nowhere,
        }
    };
    let image = |address: &str| if address.to_lowercase().starts_with("data:image/") { Target::To(address.to_string()) } else { local(address, false) };
    let rendered = if file.to_lowercase().ends_with(".txt") { reader::plain(&text) } else { reader::markdown(&text, &|address| local(address, true), &image) };

    // The documents of the project, folder by folder.
    let mut folders: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, document) in shown.documents.iter().enumerate() {
        let parent = document.parent().map(|p| p.display().to_string()).unwrap_or_default();
        match folders.iter_mut().find(|(name, _)| *name == parent) {
            Some((_, files)) => files.push(index),
            None => folders.push((parent, vec![index])),
        }
    }
    let mut tree = String::new();
    for (parent, files) in &folders {
        if !parent.is_empty() {
            tree.push_str(&format!("<p class=\"tree-folder\">{}<span>{}</span></p>", icon("folder"), esc(parent)));
        }
        tree.push_str("<ul>");
        for index in files {
            let name = &names[*index];
            let stem = shown.documents[*index].file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            tree.push_str(&format!("<li><a class=\"tree-link{}\" href=\"{}\" title=\"{}\">{}<span>{}</span></a></li>", if *index == position { " is-active\" aria-current=\"page" } else { "" }, shown.document_address(name), esc(name), icon("file"), esc(&stem)));
        }
        tree.push_str("</ul>");
    }

    let contents = reader::contents(&rendered.headings);
    let top = contents.iter().map(|h| h.level).min().unwrap_or(1);
    let mut toc = String::new();
    if contents.len() > 1 {
        toc.push_str(&format!(
            "<input type=\"checkbox\" id=\"sc-contents\" class=\"fold-state\"><label class=\"fold\" for=\"sc-contents\">{}<span>{}</span>{}</label><nav class=\"toc\" aria-label=\"{title}\"><p class=\"toc-title\">{title}</p><ul>",
            icon("list"),
            world.say("Sur cette page", "On this page"),
            icon("down"),
            title = world.say("Sur cette page", "On this page")
        ));
        for heading in &contents {
            toc.push_str(&format!("<li{}><a href=\"#{}\">{}</a></li>", if heading.level > top { " class=\"is-sub\"" } else { "" }, esc(&heading.id), esc(&heading.text)));
        }
        toc.push_str("</ul></nav>");
    }

    let changed = std::fs::metadata(&real).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
    let minutes = rendered.words.div_ceil(220).max(1);
    let mut facts = Vec::new();
    if let Some(changed) = changed {
        facts.push(format!("{} {}", world.say("Modifié le", "Changed on"), day(changed, world.lang)));
    }
    facts.push(format!("{minutes} {}", world.say("min de lecture", "min read")));
    let trail: String = file.split('/').map(esc).collect::<Vec<_>>().join("<span class=\"slash\">/</span>");
    let neighbour = |index: Option<usize>, class: &str, word: &str, symbol: &str| match index.and_then(|i| names.get(i)) {
        Some(name) => format!("<a class=\"neighbour {class}\" href=\"{}\"><span class=\"neighbour-word\">{}{word}</span><span class=\"neighbour-name\">{}</span></a>", shown.document_address(name), icon(symbol), esc(name)),
        None => "<span></span>".to_string(),
    };
    let body = format!(
        "{head}<div class=\"reader\"><div class=\"reader-side\"><input type=\"checkbox\" id=\"sc-documents\" class=\"fold-state\"><label class=\"fold\" for=\"sc-documents\">{file_icon}<span>{documents} · {count}</span>{down}</label><nav class=\"tree\" aria-label=\"{documents}\">{tree}</nav></div>\
<article class=\"doc\"><header class=\"doc-head\"><p class=\"doc-file\">{trail}</p><p class=\"doc-facts\">{facts}</p></header><div class=\"prose\">{html}</div><footer class=\"doc-foot\">{previous}{next}</footer></article>\
<div class=\"reader-contents\">{toc}</div></div>",
        head = shown.head(&world, "documents", &[]),
        file_icon = icon("file"),
        documents = world.say("Documents", "Documents"),
        count = names.len(),
        down = icon("down"),
        facts = facts.join(" · "),
        html = rendered.html,
        previous = neighbour(position.checked_sub(1), "is-previous", world.say("Précédent", "Previous"), "left"),
        next = neighbour(Some(position + 1), "is-next", world.say("Suivant", "Next"), "right"),
    );
    let title = rendered.title.unwrap_or(file);
    // No script on a page that shows a document: what the document holds stays text.
    world.page(Frame { title: &title, project: Some(&shown.dir), ..Frame::default() }, &body)
}

/// The mock-ups of a project, each seen small.
pub(super) async fn mockups(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = World::of(&service);
    let Some(shown) = Shown::of(&service, &world, &query) else {
        return not_found();
    };
    let mut body = shown.head(&world, "mockups", &[]);
    if shown.mockups.is_empty() {
        body.push_str(&format!(
            "<div class=\"empty\">{}<h3>{}</h3><p>{}</p></div>",
            icon("layout"),
            world.say("Aucune maquette", "No mock-up"),
            world.say("Les pages HTML et les images du dossier <code>maquettes/</code> ou <code>mockups/</code> du projet apparaissent ici.", "The HTML pages and the images of the project's folder <code>maquettes/</code> or <code>mockups/</code> appear here.")
        ));
    } else {
        let folder = shown.declared.mockups_dir(&shown.dir).and_then(|f| f.strip_prefix(&shown.dir).ok().map(Path::to_path_buf)).unwrap_or_default();
        body.push_str("<div class=\"gallery\">");
        for mockup in &shown.mockups {
            let name = mockup.display().to_string();
            let inside = mockup.strip_prefix(&folder).unwrap_or(mockup).display().to_string();
            let file = esc(&shown.file_address(&name));
            let (cover, word, outside) = match kind(&name) {
                // The page itself, small: shut in its frame, it cannot reach the site around it.
                Kind::Page => (format!("<span class=\"shot-frame\"><iframe src=\"{file}\" sandbox=\"allow-scripts\" loading=\"lazy\" tabindex=\"-1\" scrolling=\"no\" title=\"{}\"></iframe></span>", esc(&inside)), "HTML".to_string(), false),
                Kind::Image => (format!("<img src=\"{file}\" alt=\"\" loading=\"lazy\">"), Path::new(&name).extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default(), false),
                Kind::Other => (icon("file"), Path::new(&name).extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default(), true),
            };
            body.push_str(&format!(
                "<a class=\"shot\" href=\"{}\"{}><span class=\"shot-cover\">{cover}</span><span class=\"shot-name\"><span>{}</span><span class=\"badge\">{}</span></span></a>",
                esc(&shown.mockup_address(&name)),
                if outside { " target=\"_blank\" rel=\"noreferrer noopener\"" } else { "" },
                esc(&inside),
                esc(&word)
            ));
        }
        body.push_str("</div>");
    }
    let title = format!("{} · {}", world.say("Maquettes", "Mock-ups"), name_of(&shown.dir));
    world.page(Frame { title: &title, project: Some(&shown.dir), frames: true, ..Frame::default() }, &body)
}

/// One mock-up on a page of the site: a page at the width of a phone, of
/// a tablet or of a desktop, or an image.
pub(super) async fn mockup_view(State(service): Site, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = World::of(&service);
    let Some(shown) = Shown::of(&service, &world, &query) else {
        return not_found();
    };
    // Only the mock-ups the project page lists are shown.
    let Some(name) = query.get("file").filter(|file| shown.mockups.iter().any(|m| m.display().to_string() == **file)) else {
        return not_found();
    };
    let file = esc(&shown.file_address(name));
    let trail = [(world.say("Maquettes", "Mock-ups").to_string(), Some(format!("/p/mockups?{}", shown.query()))), (name.clone(), None)];
    let alone = format!("<a class=\"button\" href=\"{file}\" target=\"_blank\" rel=\"noreferrer noopener\">{}<span>{}</span></a>", icon("external"), world.say("Ouvrir seule", "Open alone"));
    let mut body = shown.head(&world, "mockups", &trail);
    match kind(name) {
        Kind::Page => {
            let widths = [("phone", world.say("Téléphone", "Phone"), "390"), ("tablet", world.say("Tablette", "Tablet"), "768"), ("desktop", world.say("Ordinateur", "Desktop"), "1280"), ("expand", world.say("Toute la largeur", "Full width"), "")];
            body.push_str("<div class=\"stage\">");
            for (key, _, _) in widths {
                body.push_str(&format!("<input type=\"radio\" name=\"sc-width\" id=\"sc-width-{key}\" class=\"stage-state\"{}>", if key == "expand" { " checked" } else { "" }));
            }
            body.push_str(&format!("<div class=\"stage-bar\"><div class=\"segments\" role=\"group\" aria-label=\"{}\">", world.say("Largeur d'écran", "Screen width")));
            for (key, word, width) in widths {
                body.push_str(&format!("<label class=\"segment\" for=\"sc-width-{key}\" title=\"{word}\">{}<span>{}</span></label>", icon(key), if width.is_empty() { word } else { width }));
            }
            body.push_str(&format!("</div>{alone}</div><div class=\"stage-view\"><iframe src=\"{file}\" sandbox=\"allow-scripts\" title=\"{}\"></iframe></div></div>", esc(name)));
        }
        Kind::Image => body.push_str(&format!("<div class=\"stage\"><div class=\"stage-bar\"><span></span>{alone}</div><div class=\"stage-view is-image\"><img src=\"{file}\" alt=\"{}\"></div></div>", esc(name))),
        Kind::Other => return not_found(),
    }
    world.page(Frame { title: name, project: Some(&shown.dir), frames: true, ..Frame::default() }, &body)
}

/// A file of the mock-ups, as it is.
pub(super) async fn mockup(State(service): Site, UrlPath((project, rest)): UrlPath<(String, String)>) -> Response {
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
