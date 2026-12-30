//! The screenshots of sessions, as the viewer compares them. A session has
//! versions: V0 is the project as the session found it, V1 what its pages
//! look like after the first change, V2 after the next. A screen is one
//! page at one width. The page lists them, the site's script lets the
//! reader choose which versions and which pages to put next to each other.

use super::{esc, icons, moment, pick, urlencode};
use crate::i18n::Lang;
use crate::session::Session;
use serde_json::json;

/// One version of a session's screenshots.
pub(super) struct Version {
    pub session: String,
    pub number: u32,
    /// When the last of its screenshots was written, in milliseconds since 1970.
    pub time: u64,
    pub files: Vec<String>,
    /// Its pages, by the name their screenshots carry, in the order they are followed.
    pub pages: Vec<(String, String)>,
    /// A print of each screenshot: the same print is the same image.
    pub prints: std::collections::BTreeMap<String, String>,
}

impl Version {
    pub fn address(&self, file: &str) -> String {
        format!("/s/{}/captures/v{}/{}", urlencode(&self.session), self.number, urlencode(file))
    }

    /// What `#…` opens this version in the viewer, next to the one before it.
    pub fn anchor(&self, across_sessions: bool) -> String {
        if across_sessions { format!("s={}&v={}", self.session, self.number) } else { format!("v{}", self.number) }
    }
}

/// The page and the width a screenshot shows, from its name: `<page>-<width>.png`.
pub(super) fn scene(file: &str) -> (&str, u32) {
    let name = file.strip_suffix(".png").unwrap_or(file);
    match name.rsplit_once('-').and_then(|(page, width)| Some((page, width.parse().ok()?))) {
        Some((page, width)) if !page.is_empty() => (page, width),
        _ => (name, 0),
    }
}

/// The versions a session holds, oldest first.
pub(super) fn of_session(session: &Session) -> Vec<Version> {
    let mut found = Vec::new();
    for number in crate::captures::versions(session.dir()) {
        let folder = crate::captures::folder_of(session.dir(), number);
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let (mut files, mut time) = (Vec::new(), 0u64);
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().filter(|n| n.ends_with(".png")).map(str::to_string) else {
                continue;
            };
            let written = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            time = time.max(written.map(|d| d.as_millis() as u64).unwrap_or(0));
            files.push(name);
        }
        files.sort();
        if !files.is_empty() {
            let index = crate::captures::index_of(&folder);
            found.push(Version { session: session.id.clone(), number, time, files, pages: index.pages, prints: index.prints });
        }
    }
    found
}

/// Puts the versions of several sessions in the order of time.
pub(super) fn in_order(versions: &mut [Version]) {
    versions.sort_by(|a, b| (a.time, &a.session, a.number).cmp(&(b.time, &b.session, b.number)));
}

/// The version shown before `version` in its session, when there is one.
pub(super) fn earlier<'a>(versions: &'a [Version], version: &Version) -> Option<&'a Version> {
    versions.iter().filter(|v| v.session == version.session && v.number < version.number).max_by_key(|v| v.number)
}

/// The screenshot that stands for a version on a card: the first page
/// followed, at its largest width.
pub(super) fn cover(version: &Version) -> Option<&String> {
    let rank = |file: &str| {
        let (page, width) = scene(file);
        let place = version.pages.iter().position(|(name, _)| name == page).unwrap_or(version.pages.len());
        (place, std::cmp::Reverse(width), file.to_string())
    };
    version.files.iter().min_by_key(|file| rank(file))
}

/// The viewer of a page: what it compares, given to the site's script, and
/// the same screenshots as a plain list for a browser that runs none.
/// `across_sessions` is the viewer of a project, where the reader first
/// chooses the session whose versions are shown.
pub(super) fn viewer(lang: Lang, versions: &[Version], across_sessions: bool) -> String {
    if versions.is_empty() {
        return format!(
            "<div class=\"empty\">{}<h3>{}</h3><p>{}</p><p>{}</p></div>",
            icons::icon("compare"),
            pick(lang, "Pas encore de captures", "No screenshots yet"),
            pick(
                lang,
                "Serge Code prend les captures tout seul, sans rien ajouter au projet : la version 0 montre le projet avant le premier changement d'une session, puis chaque changement qui modifie une page ajoute une version (V1, V2…).",
                "Serge Code takes the screenshots by itself, adding nothing to the project: version 0 shows the project before the first change of a session, then each change that alters a page adds a version (V1, V2…)."
            ),
            pick(
                lang,
                "Rien ici pour l'instant : aucune session n'a encore modifié ce projet, ou bien il doit être lancé pour être vu et aucun modèle n'a encore dit comment. <code>/captures</code>, dans une session, prend une version à la demande.",
                "Nothing here yet: no session has changed this project so far, or it has to be started to be seen and no model has said how yet. <code>/captures</code>, in a session, takes a version on request."
            )
        );
    }
    let listed: Vec<_> = versions.iter().map(|v| json!({"session": v.session, "number": v.number, "time": v.time, "base": v.address(""), "files": v.files, "pages": v.pages, "prints": v.prints})).collect();
    let texts = json!({
        "session": pick(lang, "Session", "Session"),
        "pages": pick(lang, "Écrans", "Screens"),
        "widths": pick(lang, "Largeur d'écran", "Screen width"),
        "phone": pick(lang, "Téléphone", "Phone"),
        "tablet": pick(lang, "Tablette", "Tablet"),
        "desktop": pick(lang, "Ordinateur", "Desktop"),
        "view": pick(lang, "Affichage", "View"),
        "grid": pick(lang, "Côte à côte", "Side by side"),
        "slider": pick(lang, "Curseur", "Slider"),
        "versions": pick(lang, "Versions", "Versions"),
        "all": pick(lang, "Toutes", "All"),
        "origin": pick(lang, "avant tout changement", "before any change"),
        "missing": pick(lang, "Cet écran n'a pas de capture dans cette version.", "This screen has no screenshot in this version."),
        "open": pick(lang, "Ouvrir l'image seule", "Open the image alone"),
        "divider": pick(lang, "Partage entre les deux versions", "Split between the two versions"),
        "hint": pick(lang, "Glissez le curseur, ou utilisez les touches ← et →.", "Drag the divider, or use the ← and → keys."),
        "pickTwo": pick(lang, "Le curseur compare deux versions : choisissez-en une autre, elle remplace celle choisie en premier.", "The slider compares two versions: pick another one, it replaces the one chosen first."),
        "needTwo": pick(lang, "Le curseur demande deux versions.", "The slider needs two versions."),
    });
    let data = json!({"across": across_sessions, "versions": listed, "t": texts});
    // Without the script: every version, newest first, each screenshot a link to its image.
    let mut plain = String::new();
    for version in versions.iter().rev() {
        let session = if across_sessions { format!(" · <code>{}</code>", esc(&version.session)) } else { String::new() };
        let id = if across_sessions { format!("v{}-{}", version.number, version.session) } else { format!("v{}", version.number) };
        plain.push_str(&format!("<section class=\"plain-set\" id=\"{}\"><h3>V{}{session} <span class=\"muted\">{}</span></h3><div class=\"plain-shots\">", esc(&id), version.number, moment(version.time, lang)));
        for file in &version.files {
            let (page, width) = scene(file);
            let caption = format!("V{} · {} · {}", version.number, esc(page), width);
            let address = esc(&version.address(file));
            plain.push_str(&format!("<figure><a href=\"{address}\"><img src=\"{address}\" alt=\"{caption}\" loading=\"lazy\"></a><figcaption>{caption}</figcaption></figure>"));
        }
        plain.push_str("</div></section>");
    }
    format!("<section class=\"viewer\" data-viewer=\"{}\"><noscript>{plain}</noscript></section>", esc(&data.to_string()))
}
