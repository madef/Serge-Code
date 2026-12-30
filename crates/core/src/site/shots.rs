//! The screenshots of sessions, as the viewer compares them. A version is
//! what one set shows before or after a change; a scene is one page at one
//! width. The page lists them, the site's script lets the reader choose.

use super::{esc, icons, moment, pick, urlencode};
use crate::i18n::Lang;
use crate::project::Project;
use crate::session::Session;
use serde_json::json;
use std::collections::BTreeMap;

/// The screenshots of one set under one label.
pub(super) struct Version {
    pub session: String,
    pub set: u32,
    pub label: &'static str,
    /// When the last of its screenshots was written, in milliseconds since 1970.
    pub time: u64,
    pub files: Vec<String>,
}

impl Version {
    pub fn address(&self, file: &str) -> String {
        format!("/s/{}/captures/{}/{}/{}", urlencode(&self.session), self.set, self.label, urlencode(file))
    }

    /// The name of the group of its set on a page: what `#set-3` points at.
    pub fn anchor(&self, across_sessions: bool) -> String {
        if across_sessions { format!("set-{}-{}", self.session, self.set) } else { format!("set-{}", self.set) }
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
    let base = session.dir().join("captures");
    let mut sets: Vec<u32> = std::fs::read_dir(&base).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).collect()).unwrap_or_default();
    sets.sort_unstable();
    let mut found = Vec::new();
    for set in sets {
        for label in ["before", "after"] {
            let Ok(entries) = std::fs::read_dir(base.join(set.to_string()).join(label)) else {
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
                found.push(Version { session: session.id.clone(), set, label, time, files });
            }
        }
    }
    found
}

/// Puts versions in the order of time: sets by the moment they began, and
/// in a set what was before the change, then what is after it.
pub(super) fn in_order(versions: &mut [Version]) {
    let mut began: BTreeMap<(String, u32), u64> = BTreeMap::new();
    for version in versions.iter() {
        let first = began.entry((version.session.clone(), version.set)).or_insert(version.time);
        *first = (*first).min(version.time);
    }
    versions.sort_by_cached_key(|v| (began[&(v.session.clone(), v.set)], v.session.clone(), v.set, v.label != "before"));
}

/// The pages a project follows, by the name their screenshots carry.
pub(super) fn pages_of(project: &Project) -> Vec<(String, String)> {
    let Some(preview) = &project.preview else {
        return Vec::new();
    };
    // The name is the one `captures::file_of` gives the file, without its width.
    let named = |page: &str| crate::captures::file_of("", page, 0).to_string_lossy().strip_suffix("-0.png").unwrap_or_default().to_string();
    preview.pages.iter().map(|page| (named(page), if page.starts_with('/') { page.clone() } else { format!("/{page}") })).collect()
}

/// The number of sets among versions.
pub(super) fn sets(versions: &[Version]) -> usize {
    let mut seen: Vec<(&str, u32)> = versions.iter().map(|v| (v.session.as_str(), v.set)).collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

/// The screenshot that stands for a version on a card: the first page
/// followed, at its largest width.
pub(super) fn cover<'a>(version: &'a Version, pages: &[(String, String)]) -> Option<&'a String> {
    let rank = |file: &str| {
        let (page, width) = scene(file);
        let place = pages.iter().position(|(name, _)| name == page).unwrap_or(pages.len());
        (place, std::cmp::Reverse(width), file.to_string())
    };
    version.files.iter().min_by_key(|file| rank(file))
}

fn label_of(lang: Lang, label: &str) -> &'static str {
    if label == "before" { pick(lang, "Avant", "Before") } else { pick(lang, "Après", "After") }
}

/// The viewer of a page: what it compares, given to the site's script, and
/// the same screenshots as a plain list for a browser that runs none.
/// `across_sessions` is the viewer of a project, where sets are told apart
/// by their session.
pub(super) fn viewer(lang: Lang, versions: &[Version], pages: &[(String, String)], across_sessions: bool) -> String {
    if versions.is_empty() {
        return format!(
            "<div class=\"empty\">{}<h3>{}</h3><p>{}</p><pre class=\"empty-code\"><code>[preview]\nurl = \"http://127.0.0.1:3000\"\npages = [\"/\", \"/contact\"]\nwidths = [390, 768, 1440]</code></pre></div>",
            icons::icon("compare"),
            pick(lang, "Pas encore de captures", "No screenshots yet"),
            pick(
                lang,
                "Quand le projet dit comment se montrer dans <code>.serge-code/project.toml</code>, Serge Code prend des captures de ses pages avant et après chaque changement. <code>/captures</code> en prend une série à la demande.",
                "Once the project says how to show itself in <code>.serge-code/project.toml</code>, Serge Code takes screenshots of its pages before and after each change. <code>/captures</code> takes a set on request."
            )
        );
    }
    let listed: Vec<_> = versions
        .iter()
        .map(|v| json!({"session": v.session, "set": v.set, "label": v.label, "time": v.time, "anchor": v.anchor(across_sessions), "base": v.address(""), "files": v.files}))
        .collect();
    let texts = json!({
        "before": label_of(lang, "before"),
        "after": label_of(lang, "after"),
        "set": pick(lang, "Série", "Set"),
        "pages": pick(lang, "Pages", "Pages"),
        "widths": pick(lang, "Largeur d'écran", "Screen width"),
        "phone": pick(lang, "Téléphone", "Phone"),
        "tablet": pick(lang, "Tablette", "Tablet"),
        "desktop": pick(lang, "Ordinateur", "Desktop"),
        "view": pick(lang, "Affichage", "View"),
        "grid": pick(lang, "Côte à côte", "Side by side"),
        "slider": pick(lang, "Curseur", "Slider"),
        "versions": pick(lang, "Versions", "Versions"),
        "all": pick(lang, "Tout afficher", "Show all"),
        "shown": pick(lang, "affichées", "shown"),
        "missing": pick(lang, "Cette page n'a pas de capture dans cette version.", "This page has no screenshot in this version."),
        "open": pick(lang, "Ouvrir l'image seule", "Open the image alone"),
        "divider": pick(lang, "Partage entre les deux versions", "Split between the two versions"),
        "hint": pick(lang, "Glissez le curseur, ou utilisez les touches ← et →.", "Drag the divider, or use the ← and → keys."),
        "pickTwo": pick(lang, "Le curseur compare deux versions : choisissez-en une autre, elle remplace celle choisie en premier.", "The slider compares two versions: pick another one, it replaces the one chosen first."),
        "needTwo": pick(lang, "Le curseur demande deux versions de cette page à cette largeur.", "The slider needs two versions of this page at this width."),
    });
    let data = json!({"across": across_sessions, "pages": pages.iter().map(|(name, page)| json!([name, page])).collect::<Vec<_>>(), "versions": listed, "t": texts});
    // Without the script: every set, newest first, each screenshot a link to its image.
    let mut plain = String::new();
    let mut groups: Vec<Vec<&Version>> = Vec::new();
    for version in versions {
        match groups.last_mut().filter(|group| group[0].session == version.session && group[0].set == version.set) {
            Some(group) => group.push(version),
            None => groups.push(vec![version]),
        }
    }
    for group in groups.iter().rev() {
        let first = group[0];
        let session = if across_sessions { format!(" · <code>{}</code>", esc(&first.session)) } else { String::new() };
        plain.push_str(&format!("<section class=\"plain-set\" id=\"{}\"><h3>{} {}{session} <span class=\"muted\">{}</span></h3><div class=\"plain-shots\">", esc(&first.anchor(across_sessions)), pick(lang, "Série", "Set"), first.set, moment(first.time, lang)));
        for version in group {
            for file in &version.files {
                let (page, width) = scene(file);
                let caption = format!("{} · {} · {}", label_of(lang, version.label), esc(page), width);
                let address = esc(&version.address(file));
                plain.push_str(&format!("<figure><a href=\"{address}\"><img src=\"{address}\" alt=\"{caption}\" loading=\"lazy\"></a><figcaption>{caption}</figcaption></figure>"));
            }
        }
        plain.push_str("</div></section>");
    }
    format!("<section class=\"viewer\" data-viewer=\"{}\"><noscript>{plain}</noscript></section>", esc(&data.to_string()))
}
