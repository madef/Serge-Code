//! Screenshots of an application, taken with `playwright-cli`, kept as the
//! versions of a session: `captures/v0` is the project as the session found
//! it, `v1` what it looks like after the first change, `v2` after the next.

use crate::project::Preview;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

async fn playwright(session: &str, folder: &Path, args: &[&str]) -> Result<()> {
    let mut command = tokio::process::Command::new("playwright-cli");
    crate::secrets::keep_from(&mut command);
    // Dropped on timeout, the call is killed rather than left behind.
    let run = command.arg(format!("-s={session}")).args(args).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true).output();
    let output = tokio::time::timeout(Duration::from_secs(90), run).await.map_err(|_| anyhow::anyhow!("playwright-cli did not answer"))?.context("playwright-cli is not installed")?;
    if !output.status.success() {
        bail!("playwright-cli {}: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or(""));
    }
    Ok(())
}

/// The height of the window of a usual device of that width: a phone, a
/// tablet held upright, a laptop.
fn window_height(width: u32) -> u32 {
    match width {
        0..=599 => 844,
        600..=1099 => 1024,
        _ => 900,
    }
}

/// The name a page carries in its screenshots, different for different
/// pages: `/a/b` gives `a-b`, `/a-b` gives `a_2db`.
pub fn name_of(page: &str) -> String {
    let mut name = String::new();
    for c in page.trim_matches('/').chars() {
        match c {
            c if c.is_ascii_alphanumeric() => name.push(c),
            '/' => name.push('-'),
            other => name.push_str(&format!("_{:02x}", other as u32)),
        }
    }
    if name.is_empty() { "home".into() } else { name }
}

/// The file of one screenshot inside a version: `<page>-<width>.png`.
pub fn file_of(page: &str, width: u32) -> String {
    format!("{}-{width}.png", name_of(page))
}

/// The folder of a version of a session.
pub fn folder_of(session_dir: &Path, version: u32) -> PathBuf {
    session_dir.join("captures").join(format!("v{version}"))
}

/// The versions a session holds, oldest first.
pub fn versions(session_dir: &Path) -> Vec<u32> {
    let base = session_dir.join("captures");
    bring_forward(&base);
    let mut found: Vec<u32> = std::fs::read_dir(&base).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_prefix('v')).and_then(|n| n.parse().ok())).collect()).unwrap_or_default();
    found.sort_unstable();
    found
}

/// Sessions of before the versions kept sets, each with a `before` and an
/// `after`. The first `before` becomes v0 and every `after` the next
/// version; a later `before` showed what the `after` before it shows.
fn bring_forward(base: &Path) {
    let mut sets: Vec<u32> = std::fs::read_dir(base).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).collect()).unwrap_or_default();
    if sets.is_empty() {
        return;
    }
    sets.sort_unstable();
    let mut next = 0;
    for set in sets {
        let folder = base.join(set.to_string());
        for label in ["before", "after"] {
            let from = folder.join(label);
            if from.is_dir() && (label == "after" || next == 0) && std::fs::rename(&from, base.join(format!("v{next}"))).is_ok() {
                next += 1;
            }
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}

async fn answers(url: &str) -> bool {
    let Some(rest) = url.split("://").nth(1) else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    let address = if host.contains(':') { host.to_string() } else { format!("{host}:80") };
    tokio::net::TcpStream::connect(address).await.is_ok()
}

/// Screenshots every page at every width into `folder`. Shows the
/// application first: serves its pages itself when they are plain files,
/// else starts it when it is told how, and stops it afterwards. Returns the
/// number of screenshots taken.
/// The application is started like any command of a model: confined when
/// commands are, and without the keys. `cancel` gives up between two steps.
/// The part of a project's screenshots a change can alter, as the lead said:
/// the pages and the widths. `None` leaves every one of them in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    pub pages: Option<Vec<String>>,
    pub widths: Option<Vec<u32>>,
}

impl Scope {
    fn path(page: &str) -> String {
        if page.starts_with('/') { page.to_string() } else { format!("/{page}") }
    }

    /// A page the lead named that the project does not show means it did not
    /// name them as the project does: every page is then taken.
    fn understood(&self, preview: &Preview) -> bool {
        self.pages.as_ref().is_none_or(|pages| pages.iter().all(|page| preview.pages.iter().any(|known| Self::path(known) == Self::path(page))))
            && self.widths.as_ref().is_none_or(|widths| widths.iter().all(|width| preview.widths.contains(width)))
    }

    pub fn holds(&self, page: &str, width: u32) -> bool {
        self.pages.as_ref().is_none_or(|pages| pages.iter().any(|named| Self::path(named) == Self::path(page))) && self.widths.as_ref().is_none_or(|widths| widths.contains(&width))
    }

    /// Nothing the project shows can have changed.
    pub fn nothing(&self) -> bool {
        self.pages.as_ref().is_some_and(Vec::is_empty) || self.widths.as_ref().is_some_and(Vec::is_empty)
    }

    /// Whether this screenshot, by its file name, is one the change can alter.
    pub fn holds_file(&self, preview: &Preview, file: &str) -> bool {
        preview.pages.iter().any(|page| preview.widths.iter().any(|width| file_of(page, *width) == file && self.holds(page, *width)))
    }
}

async fn take(tools: &crate::tools::ToolContext, preview: &Preview, folder: &Path, only: Option<&Scope>, cancel: &tokio_util::sync::CancellationToken) -> Result<usize> {
    let project_dir = tools.cwd.as_path();
    tokio::fs::create_dir_all(folder).await?;
    let mut started = None;
    let mut served = None;
    let url = match &preview.serve {
        Some(inner) => {
            let pages = crate::preview::serve(project_dir, inner).await?;
            let url = pages.url.clone();
            served = Some(pages);
            url
        }
        None => preview.url.clone(),
    };
    if served.is_none() && !answers(&url).await {
        let Some(command) = &preview.start else {
            bail!("nothing answers at {url} and nothing says how to start the project");
        };
        let mut child = crate::tools::shell::launcher(tools).arg("-c").arg(command).current_dir(project_dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().context("the application could not be started")?;
        started = child.id();
        // Waited for, so that it does not stay as a dead entry once stopped.
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        let mut waited = 0;
        while !answers(&url).await {
            waited += 1;
            if waited > 60 || cancel.is_cancelled() {
                stop(started);
                bail!("the application did not answer at {url} after its start");
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    // A browser of its own for each version: two sessions never share one.
    static TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let session = format!("serge-code-{}-{}", std::process::id(), TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let result = async {
        let mut taken = 0;
        let mut opened = false;
        for page in &preview.pages {
            anyhow::ensure!(!cancel.is_cancelled(), "stopped");
            if only.is_some_and(|scope| !preview.widths.iter().any(|width| scope.holds(page, *width))) {
                continue;
            }
            let address = format!("{}{}", url.trim_end_matches('/'), if page.starts_with('/') { page.clone() } else { format!("/{page}") });
            playwright(&session, folder, &[if opened { "goto" } else { "open" }, &address]).await?;
            opened = true;
            for width in &preview.widths {
                if only.is_some_and(|scope| !scope.holds(page, *width)) {
                    continue;
                }
                let file = folder.join(file_of(page, *width));
                let filename = format!("--filename={}", file.display());
                if preview.screen() {
                    // One screen: the window of a device of that width, and the page
                    // opened again in it, as a visitor arriving would see it.
                    playwright(&session, folder, &["resize", &width.to_string(), &window_height(*width).to_string()]).await?;
                    playwright(&session, folder, &["goto", &address]).await?;
                    playwright(&session, folder, &["screenshot", &filename]).await?;
                } else {
                    playwright(&session, folder, &["resize", &width.to_string(), "900"]).await?;
                    playwright(&session, folder, &["screenshot", "--full-page", &filename]).await?;
                }
                taken += 1;
            }
        }
        Ok(taken)
    }
    .await;
    let _ = playwright(&session, folder, &["close"]).await;
    stop(started);
    drop(served);
    result
}

fn stop(pid: Option<u32>) {
    if let Some(pid) = pid {
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// What taking the screenshots of a session gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    /// The version the pages are in now.
    pub version: u32,
    /// The number of screenshots of that version.
    pub shots: usize,
    /// False when every page looks exactly as in the version before: no
    /// version was added, `version` is that earlier one.
    pub new: bool,
}

/// What is written next to the screenshots of a version when they are taken.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Index {
    /// Its pages: the name their screenshots carry, and their path.
    pub pages: Vec<(String, String)>,
    /// A print of each screenshot: two screenshots with the same print are
    /// the same image. It tells which pages a version changed.
    #[serde(default)]
    pub prints: std::collections::BTreeMap<String, String>,
}

pub fn index_of(folder: &Path) -> Index {
    std::fs::read_to_string(folder.join("index.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn images(folder: &Path) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(folder).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().filter(|n| n.ends_with(".png")).map(str::to_string)).collect()).unwrap_or_default();
    files.sort();
    files
}

fn same(one: &Path, other: &Path) -> bool {
    let files = images(one);
    files == images(other) && files.iter().all(|file| matches!((std::fs::read(one.join(file)), std::fs::read(other.join(file))), (Ok(a), Ok(b)) if a == b))
}

/// Takes the screenshots of the project as it is now, as the next version
/// of the session. Pages that look exactly as in the last version add none.
/// A version is whole or is not there: one that fails leaves nothing.
///
/// With `only`, the screenshots the change cannot alter are not taken again:
/// they are those of the last version, copied. The version is whole all the
/// same, and only what was named can differ in it.
pub async fn record(tools: &crate::tools::ToolContext, preview: &Preview, session_dir: &Path, only: Option<&Scope>, cancel: &tokio_util::sync::CancellationToken) -> Result<Taken> {
    static DRAFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = session_dir.join("captures");
    let draft = base.join(format!(".draft-{}-{}", std::process::id(), DRAFT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    // The rest can only be copied from a version that has every one of them.
    let earlier = versions(session_dir).last().map(|last| folder_of(session_dir, *last));
    let kept: Vec<String> = match (only, &earlier) {
        (Some(scope), Some(earlier)) if scope.understood(preview) => {
            let kept: Vec<String> = preview.pages.iter().flat_map(|page| preview.widths.iter().filter(|width| !scope.holds(page, **width)).map(|width| file_of(page, *width))).collect();
            if kept.iter().all(|file| earlier.join(file).is_file()) { kept } else { Vec::new() }
        }
        _ => Vec::new(),
    };
    let only = only.filter(|_| !kept.is_empty());
    let shots = match take(tools, preview, &draft, only, cancel).await {
        Ok(shots) => shots,
        Err(error) => {
            let _ = tokio::fs::remove_dir_all(&draft).await;
            return Err(error);
        }
    };
    // What the browser leaves next to the screenshots is not part of a version.
    if let Ok(entries) = std::fs::read_dir(&draft) {
        for entry in entries.flatten().filter(|e| !e.file_name().to_string_lossy().ends_with(".png")) {
            let path = entry.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
    if let Some(earlier) = &earlier {
        for file in &kept {
            std::fs::copy(earlier.join(file), draft.join(file)).with_context(|| format!("the screenshot {file} of the last version could not be kept"))?;
        }
    }
    let pages = preview.pages.iter().map(|page| (name_of(page), if page.starts_with('/') { page.clone() } else { format!("/{page}") })).collect();
    let mut prints = std::collections::BTreeMap::new();
    for file in images(&draft) {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(std::fs::read(draft.join(&file))?);
        prints.insert(file, digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect());
    }
    std::fs::write(draft.join("index.json"), serde_json::to_string(&Index { pages, prints })?)?;
    loop {
        let last = versions(session_dir).last().copied();
        if let Some(last) = last.filter(|last| same(&folder_of(session_dir, *last), &draft)) {
            let _ = tokio::fs::remove_dir_all(&draft).await;
            return Ok(Taken { version: last, shots, new: false });
        }
        let version = last.map(|last| last + 1).unwrap_or(0);
        // Two takes of one session never share a number: the second one finds the place taken.
        match std::fs::rename(&draft, folder_of(session_dir, version)) {
            Ok(()) => return Ok(Taken { version, shots, new: true }),
            Err(_) if folder_of(session_dir, version).exists() => continue,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&draft).await;
                return Err(error.into());
            }
        }
    }
}

/// What a turn needs to keep the versions of its session: taken by itself
/// before the first thing that may change the project, and after.
#[derive(Clone)]
pub struct Watch {
    pub session_dir: PathBuf,
    /// Where Serge Code keeps how projects are shown.
    pub store: PathBuf,
    /// Tells the screens.
    pub tell: std::sync::Arc<dyn Fn(crate::protocol::EventKind) + Send + Sync>,
    /// Whether this turn already reached a tool that may change the project.
    began: std::sync::Arc<tokio::sync::Mutex<bool>>,
    /// Whether such a tool ran since the last version.
    dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Watch({})", self.session_dir.display())
    }
}

impl Watch {
    pub fn new(session_dir: PathBuf, store: PathBuf, tell: std::sync::Arc<dyn Fn(crate::protocol::EventKind) + Send + Sync>) -> Self {
        Self { session_dir, store, tell, began: Default::default(), dirty: Default::default() }
    }

    fn address(&self, version: u32) -> String {
        format!("/s/{}#v{version}", self.session_dir.file_name().and_then(|n| n.to_str()).unwrap_or(""))
    }

    fn told(&self, taken: &Taken) {
        (self.tell)(crate::protocol::EventKind::Captures { path: self.address(taken.version), pages: taken.shots, version: taken.version });
    }

    /// Version 0, when the session has none: the project as it was found.
    async fn origin(&self, tools: &crate::tools::ToolContext, cancel: &tokio_util::sync::CancellationToken) {
        if !versions(&self.session_dir).is_empty() {
            return;
        }
        let Some(preview) = crate::preview::of(&self.store, &tools.cwd) else {
            return;
        };
        match record(tools, &preview, &self.session_dir, None, cancel).await {
            Ok(taken) => self.told(&taken),
            Err(error) => (self.tell)(crate::protocol::EventKind::Notice { text: format!("no screenshots of the project as it was: {error:#}") }),
        }
    }

    /// Called before a tool that may change the project. The first one of the
    /// turn waits for version 0; the tools of the other roles wait with it.
    pub async fn before_change(&self, tools: &crate::tools::ToolContext, cancel: &tokio_util::sync::CancellationToken) {
        let mut began = self.began.lock().await;
        if !*began {
            self.origin(tools, cancel).await;
            *began = true;
        }
        // A role that may not write (the lead checking with a command) changes
        // nothing that would be worth a new version.
        if tools.access == crate::tools::Access::Full {
            self.dirty.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Called when a model has just said how the project is shown: version 0
    /// is taken at once, unless the turn already changed something.
    pub async fn declared(&self, tools: &crate::tools::ToolContext, cancel: &tokio_util::sync::CancellationToken) {
        let began = self.began.lock().await;
        if !*began {
            self.origin(tools, cancel).await;
        }
    }

    /// Called after a change, and at the end of a turn: the next version,
    /// when something may have changed since the last one. Returns it when
    /// the pages do look different.
    /// `only`: what the change can alter, when the lead said so; the rest is
    /// kept from the last version, and nothing is taken when it is nothing.
    pub async fn after_change(&self, tools: &crate::tools::ToolContext, only: Option<&Scope>, cancel: &tokio_util::sync::CancellationToken) -> Option<Taken> {
        if !self.dirty.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        if only.is_some_and(Scope::nothing) {
            return None;
        }
        let preview = crate::preview::of(&self.store, &tools.cwd)?;
        match record(tools, &preview, &self.session_dir, only, cancel).await {
            Ok(taken) if taken.new => {
                self.told(&taken);
                Some(taken)
            }
            Ok(_) => None,
            Err(error) => {
                (self.tell)(crate::protocol::EventKind::Notice { text: format!("no screenshots after the change: {error:#}") });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_are_named_after_their_page_and_width() {
        assert_eq!(file_of("/", 390), "home-390.png");
        assert_eq!(file_of("/shop/cart.html?x=1", 1440), "shop-cart_2ehtml_3fx_3d1-1440.png");
        // Two pages never share a file.
        assert_ne!(file_of("/a-b", 390), file_of("/a/b", 390));
    }

    #[test]
    fn the_sets_of_earlier_sessions_become_versions() {
        let dir = tempfile::tempdir().unwrap();
        let shot = |set: &str, label: &str, content: &str| {
            let folder = dir.path().join("captures").join(set).join(label);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("home-390.png"), content).unwrap();
        };
        assert!(versions(dir.path()).is_empty());
        shot("1", "before", "a");
        shot("1", "after", "b");
        shot("2", "before", "b");
        shot("2", "after", "c");
        assert_eq!(versions(dir.path()), vec![0, 1, 2]);
        let read = |version| std::fs::read_to_string(folder_of(dir.path(), version).join("home-390.png")).unwrap();
        assert_eq!((read(0), read(1), read(2)), ("a".to_string(), "b".to_string(), "c".to_string()));
        assert!(!dir.path().join("captures/1").exists() && !dir.path().join("captures/2").exists());
        // A set that only had an after is a version like another.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("captures/1/after")).unwrap();
        assert_eq!(versions(other.path()), vec![0]);
    }

    #[test]
    fn what_the_lead_names_is_what_is_taken_again() {
        let preview: Preview = toml::from_str("serve = \".\"\npages = [\"/\", \"/?at=anatomie\"]\nwidths = [390, 1440]").unwrap();
        let mobile = Scope { pages: Some(vec!["/?at=anatomie".into()]), widths: Some(vec![390]) };
        assert!(mobile.understood(&preview));
        assert!(mobile.holds("/?at=anatomie", 390) && !mobile.holds("/?at=anatomie", 1440) && !mobile.holds("/", 390));
        assert!(mobile.holds_file(&preview, &file_of("/?at=anatomie", 390)) && !mobile.holds_file(&preview, &file_of("/", 390)));
        // A page the project does not show: the lead did not name them as it does, so all are taken.
        assert!(!Scope { pages: Some(vec!["/anatomie".into()]), widths: None }.understood(&preview));
        // No page at all: nothing to photograph.
        assert!(Scope { pages: Some(Vec::new()), widths: None }.nothing());
        assert!(!Scope::default().nothing() && Scope::default().holds("/", 390));
    }
}
