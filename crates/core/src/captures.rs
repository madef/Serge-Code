//! Before/after screenshots of an application, taken with `playwright-cli`.

use crate::project::Preview;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

async fn playwright(session: &str, folder: &Path, args: &[&str]) -> Result<()> {
    let run = tokio::process::Command::new("playwright-cli").arg(format!("-s={session}")).args(args).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output();
    let output = tokio::time::timeout(Duration::from_secs(90), run).await.map_err(|_| anyhow::anyhow!("playwright-cli did not answer"))?.context("playwright-cli is not installed")?;
    if !output.status.success() {
        bail!("playwright-cli {}: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or(""));
    }
    Ok(())
}

fn slug(page: &str) -> String {
    let cleaned: String = page.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() { "home".into() } else { trimmed.to_string() }
}

/// The file of one screenshot inside a set: `<label>/<page>-<width>.png`.
pub fn file_of(label: &str, page: &str, width: u32) -> PathBuf {
    PathBuf::from(label).join(format!("{}-{width}.png", slug(page)))
}

async fn answers(url: &str) -> bool {
    let Some(rest) = url.split("://").nth(1) else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    let address = if host.contains(':') { host.to_string() } else { format!("{host}:80") };
    tokio::net::TcpStream::connect(address).await.is_ok()
}

/// Screenshots every page at every width into `set/<label>/`. Starts the
/// application first when the project says how, and stops it afterwards.
/// Returns the number of screenshots taken.
pub async fn take(project_dir: &Path, preview: &Preview, set: &Path, label: &str) -> Result<usize> {
    let folder = set.join(label);
    tokio::fs::create_dir_all(&folder).await?;
    let mut started = None;
    if !answers(&preview.url).await {
        let Some(command) = &preview.start else {
            bail!("nothing answers at {} and the project does not say how to start it", preview.url);
        };
        let child = tokio::process::Command::new("bash").arg("-c").arg(command).current_dir(project_dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().context("the application could not be started")?;
        started = child.id();
        std::mem::forget(child);
        let mut waited = 0;
        while !answers(&preview.url).await {
            waited += 1;
            if waited > 60 {
                stop(started);
                bail!("the application did not answer at {} after its start", preview.url);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    let session = format!("serge-code-{}", std::process::id());
    let result = async {
        let mut taken = 0;
        let mut opened = false;
        for page in &preview.pages {
            let address = format!("{}{}", preview.url.trim_end_matches('/'), if page.starts_with('/') { page.clone() } else { format!("/{page}") });
            playwright(&session, set, &[if opened { "goto" } else { "open" }, &address]).await?;
            opened = true;
            for width in &preview.widths {
                playwright(&session, set, &["resize", &width.to_string(), "900"]).await?;
                let file = set.join(file_of(label, page, *width));
                playwright(&session, set, &["screenshot", "--full-page", &format!("--filename={}", file.display())]).await?;
                taken += 1;
            }
        }
        Ok(taken)
    }
    .await;
    let _ = playwright(&session, set, &["close"]).await;
    stop(started);
    result
}

fn stop(pid: Option<u32>) {
    if let Some(pid) = pid {
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// The next set of screenshots of a session: `captures/1`, `captures/2`…
pub fn next_set(session_dir: &Path) -> PathBuf {
    let base = session_dir.join("captures");
    let last = std::fs::read_dir(&base).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0)).unwrap_or(0);
    base.join((last + 1).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_are_named_after_their_page_and_width() {
        assert_eq!(file_of("before", "/", 390), PathBuf::from("before/home-390.png"));
        assert_eq!(file_of("after", "/shop/cart.html?x=1", 1440), PathBuf::from("after/shop-cart-html-x-1-1440.png"));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(next_set(dir.path()), dir.path().join("captures/1"));
        std::fs::create_dir_all(dir.path().join("captures/3")).unwrap();
        assert_eq!(next_set(dir.path()), dir.path().join("captures/4"));
    }
}
