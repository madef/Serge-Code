//! How a project is shown, so that its pages can be photographed. Nothing
//! has to be added to the project: Serge Code finds plain pages by itself
//! and serves them, and for a project that must be started a model says
//! how, once; that is kept with Serge Code's own data. A `[preview]` section
//! written by hand in `.serge-code/project.toml` wins over both.

use crate::project::{inside, Preview, Project};
use anyhow::{bail, Context, Result};
use axum::extract::State;
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The project a folder belongs to: for a Git worktree, the repository it
/// was made from. What is known of a project is known in its worktrees.
pub fn home(cwd: &Path) -> PathBuf {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    // In a worktree `.git` is a file: "gitdir: <repository>/.git/worktrees/<name>".
    let pointed = std::fs::read_to_string(cwd.join(".git")).ok().and_then(|text| text.trim().strip_prefix("gitdir:").map(|dir| PathBuf::from(dir.trim())));
    match pointed.as_deref().and_then(|dir| dir.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".git"))).and_then(Path::parent) {
        Some(repository) if repository.is_dir() => repository.to_path_buf(),
        _ => cwd,
    }
}

fn file_in(store: &Path, cwd: &Path) -> PathBuf {
    let digest = Sha256::digest(home(cwd).to_string_lossy().as_bytes());
    let name: String = digest.iter().take(12).map(|byte| format!("{byte:02x}")).collect();
    store.join(format!("{name}.toml"))
}

/// Where the way a project is shown comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Written in the project's own file.
    Project,
    /// Said by a model, kept by Serge Code.
    Told,
    /// Plain pages Serge Code found.
    Found,
}

/// How the project in `cwd` is shown, when it is known.
pub fn of(store: &Path, cwd: &Path) -> Option<Preview> {
    known(store, cwd).map(|(preview, _)| preview)
}

pub fn known(store: &Path, cwd: &Path) -> Option<(Preview, Source)> {
    if let Some(preview) = Project::load(cwd).preview {
        return Some((preview, Source::Project));
    }
    let told = std::fs::read_to_string(file_in(store, cwd)).ok().and_then(|text| toml::from_str::<Preview>(&text).ok());
    if let Some(preview) = told {
        return Some((preview, Source::Told));
    }
    found(cwd).map(|preview| (preview, Source::Found))
}

/// Keeps how a project is shown, outside the project.
pub fn tell(store: &Path, cwd: &Path, preview: &Preview) -> Result<()> {
    check(cwd, preview)?;
    crate::config::write_whole(&file_in(store, cwd), toml::to_string(preview)?.as_bytes(), true)
}

fn check(cwd: &Path, preview: &Preview) -> Result<()> {
    match &preview.serve {
        Some(inner) => {
            let base = cwd.canonicalize()?;
            let folder = inside(&base, &base.join(inner)).filter(|f| f.is_dir());
            folder.with_context(|| format!("{inner} is not a folder of the project"))?;
        }
        None => {
            if !(preview.url.starts_with("http://") || preview.url.starts_with("https://")) {
                bail!("give either \"serve\", a folder of plain pages, or \"url\", the http address where the started project answers");
            }
        }
    }
    if preview.pages.is_empty() || preview.widths.is_empty() {
        bail!("at least one page and one width are needed");
    }
    Ok(())
}

/// Plain pages: a folder with an `index.html` that nothing has to build.
/// A project with a `package.json` is started, not served as it is.
fn found(cwd: &Path) -> Option<Preview> {
    if cwd.join("package.json").exists() {
        return None;
    }
    let base = cwd.canonicalize().ok()?;
    let serve = [".", "public", "site", "www"].into_iter().find(|folder| base.join(folder).join("index.html").is_file())?;
    let folder = inside(&base, &base.join(serve))?;
    // Mock-ups have their own place on the site: they are not pages of the project.
    let apart = Project::load(cwd).mockups_dir(cwd);
    let mut files = Vec::new();
    crate::project::collect(&folder, &folder, &["html", "htm"], 2, &mut files);
    let mut pages: Vec<String> = files
        .iter()
        .filter(|file| !file.components().any(|part| part.as_os_str() == "node_modules") && !apart.as_ref().is_some_and(|apart| folder.join(file).starts_with(apart)))
        .filter_map(|file| {
            let path = file.to_str()?;
            let page = match path.strip_suffix("index.html") {
                Some(folder) => format!("/{folder}"),
                None => format!("/{path}"),
            };
            Some(page)
        })
        .collect();
    // The home page first, then pages before the pages of sub-folders.
    pages.sort_by_key(|page| (page.matches('/').count() - usize::from(page.ends_with('/')), page.clone()));
    Some(Preview { start: None, url: String::new(), serve: Some(serve.into()), pages, widths: crate::project::usual_widths(), frame: None })
}

/// One line that says how a project is shown.
pub fn describe(preview: &Preview) -> String {
    let how = match (&preview.serve, &preview.start) {
        (Some(folder), _) if folder == "." => "its plain pages, served by Serge Code".to_string(),
        (Some(folder), _) => format!("the plain pages of {folder}/, served by Serge Code"),
        (None, Some(start)) => format!("{}, started with `{start}`", preview.url),
        (None, None) => format!("{}, which must already be running", preview.url),
    };
    let widths: Vec<String> = preview.widths.iter().map(u32::to_string).collect();
    let frame = if preview.screen() { "one screen of each page (what a window shows)" } else { "each page whole, from top to bottom" };
    format!("{how}; pages {}; widths {} px; {frame}", preview.pages.join(", "), widths.join(", "))
}

/// Plain pages being served. Dropped, the server stops.
pub struct Served {
    pub url: String,
    stop: tokio_util::sync::CancellationToken,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// Serves a folder of the project on a port of this machine, for the time
/// of the screenshots. Nothing outside the folder is given.
pub async fn serve(project_dir: &Path, inner: &str) -> Result<Served> {
    let base = project_dir.canonicalize()?;
    let folder = inside(&base, &base.join(inner)).filter(|f| f.is_dir()).with_context(|| format!("{inner} is not a folder of the project"))?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let stop = tokio_util::sync::CancellationToken::new();
    let app = axum::Router::new().fallback(file).with_state(std::sync::Arc::new(folder));
    let until = stop.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).with_graceful_shutdown(async move { until.cancelled().await }).await;
    });
    Ok(Served { url, stop })
}

fn decoded(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

async fn file(State(folder): State<std::sync::Arc<PathBuf>>, uri: Uri) -> Response {
    let missing = || StatusCode::NOT_FOUND.into_response();
    let Some(asked) = decoded(uri.path()) else {
        return missing();
    };
    let mut path = folder.join(asked.trim_start_matches('/'));
    if path.is_dir() {
        path.push("index.html");
    }
    // The real place of the file, links followed, must be in the folder.
    let Some(path) = inside(&folder, &path).filter(|p| p.is_file()) else {
        return missing();
    };
    let kind = match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-store")], bytes).into_response(),
        Err(_) => missing(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_pages_are_found_without_anything_written_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        // Nothing to look at: nothing is guessed.
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();
        assert!(of(store.path(), dir.path()).is_none());
        for file in ["index.html", "contact.html", "blog/index.html", "blog/first.html", "maquettes/idea.html", ".hidden/x.html"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "<h1>page</h1>").unwrap();
        }
        let (preview, source) = known(store.path(), dir.path()).unwrap();
        assert_eq!(source, Source::Found);
        assert_eq!(preview.serve.as_deref(), Some("."));
        assert_eq!(preview.pages, vec!["/", "/blog/", "/contact.html", "/blog/first.html"]);
        assert!(!dir.path().join(".serge-code").exists());

        // What a model says is kept outside the project, and wins over what was found.
        let told = Preview { start: Some("npm run dev".into()), url: "http://127.0.0.1:5173".into(), serve: None, pages: vec!["/".into()], widths: vec![390], frame: None };
        tell(store.path(), dir.path(), &told).unwrap();
        assert_eq!(known(store.path(), dir.path()).unwrap(), (told, Source::Told));
        assert!(!dir.path().join(".serge-code").exists());
        // What the project writes itself wins over everything.
        std::fs::create_dir_all(dir.path().join(".serge-code")).unwrap();
        std::fs::write(dir.path().join(".serge-code/project.toml"), "[preview]\nurl = \"http://127.0.0.1:8000\"\n").unwrap();
        assert_eq!(known(store.path(), dir.path()).unwrap().1, Source::Project);

        // A project that is built is not served as it is.
        let built = tempfile::tempdir().unwrap();
        std::fs::write(built.path().join("index.html"), "<script src=/src/main.ts>").unwrap();
        std::fs::write(built.path().join("package.json"), "{}").unwrap();
        assert!(of(store.path(), built.path()).is_none());
        // Neither an address that is none nor a folder outside the project is kept.
        assert!(tell(store.path(), built.path(), &Preview { start: None, url: "localhost".into(), serve: None, pages: vec!["/".into()], widths: vec![390], frame: None }).is_err());
        assert!(tell(store.path(), built.path(), &Preview { start: None, url: String::new(), serve: Some("..".into()), pages: vec!["/".into()], widths: vec![390], frame: None }).is_err());
    }

    #[tokio::test]
    async fn plain_pages_are_served_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("site/css")).unwrap();
        std::fs::write(dir.path().join("site/index.html"), "<h1>home</h1>").unwrap();
        std::fs::write(dir.path().join("site/css/a b.css"), "h1{}").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "no").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), dir.path().join("site/link.txt")).unwrap();
        let served = serve(dir.path(), "site").await.unwrap();
        let get = |path: &str| {
            let address = format!("{}{path}", served.url);
            async move {
                let answer = reqwest::get(address).await.unwrap();
                (answer.status().as_u16(), answer.headers().get("content-type").map(|v| v.to_str().unwrap().to_string()), answer.text().await.unwrap())
            }
        };
        assert_eq!(get("/").await, (200, Some("text/html; charset=utf-8".into()), "<h1>home</h1>".into()));
        assert_eq!(get("/css/a%20b.css").await.0, 200);
        for path in ["/link.txt", "/..%2Fsecret.txt", "/%2e%2e/secret.txt", "/missing.html"] {
            assert_eq!(get(path).await.0, 404, "{path}");
        }
        let url = served.url.clone();
        drop(served);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(reqwest::get(url).await.is_err());
    }

    #[test]
    fn a_project_may_ask_for_one_screen_instead_of_the_whole_page() {
        let whole: Preview = toml::from_str("serve = \".\"\npages = [\"/\"]").unwrap();
        assert!(!whole.screen() && describe(&whole).contains("each page whole"));
        let screen: Preview = toml::from_str("serve = \".\"\npages = [\"/?scene=night\"]\nframe = \"screen\"").unwrap();
        assert!(screen.screen() && describe(&screen).contains("one screen of each page"));
        // What is kept says it again when read back.
        assert!(toml::to_string(&screen).unwrap().contains("frame = \"screen\""));
    }
}
