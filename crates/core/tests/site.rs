//! The follow-up site: what it shows, and above all what it must never show.

use serge_code_core::config::{Config, Paths};
use serge_code_core::protocol::RequestBody;
use serge_code_core::provider::scripted::Scripted;
use serge_code_core::provider::{ChatResponse, Providers};
use serge_code_core::service::{bind, Service};
use std::path::Path;
use std::sync::Arc;

struct Site {
    home: tempfile::TempDir,
    project: tempfile::TempDir,
    outside: tempfile::TempDir,
    address: String,
    client: serge_code_core::client::Client,
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

async fn site(prepare: impl FnOnce(&Path, &Path), public_url: Option<&str>) -> Site {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    prepare(project.path(), outside.path());
    let paths = Paths::under(home.path());
    let mut config = Config::default();
    config.roles.lead.model = "test/model".into();
    config.chain.team = false;
    config.site.enabled = false;
    config.site.public_url = public_url.map(str::to_string);
    config.authorize(&project.path().canonicalize().unwrap());
    let answers = vec![ChatResponse { content: "done".into(), ..ChatResponse::default() }];
    let service = Service::new(paths.clone(), config, Providers::single("test", Arc::new(Scripted::new(answers)))).unwrap();
    tokio::spawn(service.clone().serve(bind(&paths).unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let app = serge_code_core::site::router(service);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (client, _events) = serge_code_core::client::Client::connect(&paths.socket).await.unwrap();
    Site { home, project, outside, address, client }
}

async fn get(url: &str) -> (u16, String) {
    let answer = reqwest::get(url).await.unwrap();
    (answer.status().as_u16(), answer.text().await.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_site_never_leaves_the_project() {
    let site = site(
        |project, outside| {
            std::fs::write(outside.join("secret.md"), "TOP-SECRET-KEY").unwrap();
            std::fs::create_dir_all(project.join("docs")).unwrap();
            std::fs::create_dir_all(project.join(".serge-code")).unwrap();
            std::fs::write(project.join("README.md"), "# Hello\n\n<script src=\"/x.js\"></script>\n").unwrap();
            std::fs::write(project.join("docs/guide.md"), "A guide").unwrap();
            // A link in the project that points outside, a path that climbs out,
            // an absolute path, and mock-ups declared to be the whole machine.
            std::os::unix::fs::symlink(outside.join("secret.md"), project.join("docs/linked.md")).unwrap();
            std::os::unix::fs::symlink(outside, project.join("docs/folder")).unwrap();
            let declared = format!("[site]\ndocs = [\"README.md\", \"docs\", \"{}\", \"../{}/secret.md\"]\nmockups = \"/\"\n", outside.join("secret.md").display(), outside.file_name().unwrap().to_string_lossy());
            std::fs::write(project.join(".serge-code/project.toml"), declared).unwrap();
        },
        None,
    )
    .await;
    let dir = site.project.path().canonicalize().unwrap().display().to_string();
    let secret = site.outside.path().join("secret.md").display().to_string();

    let (status, page) = get(&format!("{}/p?dir={dir}", site.address)).await;
    assert_eq!(status, 200);
    assert!(page.contains("README.md") && page.contains("guide.md"), "{page}");
    assert!(!page.contains("secret") && !page.contains("linked"), "{page}");

    // What the page does not list cannot be asked for either.
    for file in [secret.as_str(), "docs/linked.md", "docs/folder/secret.md", "../secret.md"] {
        let (status, body) = get(&format!("{}/doc?dir={dir}&file={file}", site.address)).await;
        assert_eq!(status, 404, "{file}");
        assert!(!body.contains("TOP-SECRET"));
    }
    let (status, _) = get(&format!("{}/files/{}/etc/passwd", site.address, hex(&dir))).await;
    assert_eq!(status, 404);
    let (status, _) = get(&format!("{}/files/{}/{}", site.address, hex(&dir), secret.trim_start_matches('/'))).await;
    assert_eq!(status, 404);

    // HTML written in a document is text on the page, and no script may run there.
    let answer = reqwest::get(format!("{}/doc?dir={dir}&file=README.md", site.address)).await.unwrap();
    let policy = answer.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let page = answer.text().await.unwrap();
    assert!(policy.contains("default-src 'none'"), "{policy}");
    assert!(page.contains("&lt;script") && !page.contains("<script"), "{page}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_site_shows_no_word_of_a_conversation() {
    let site = site(|_, _| {}, None).await;
    let cwd = site.project.path().canonicalize().unwrap();
    let created = site.client.request(RequestBody::NewSession { cwd, mode: None }).await.unwrap();
    let session = created["session"]["id"].as_str().unwrap().to_string();
    site.client.request(RequestBody::Send { session: session.clone(), text: "mot-de-la-conversation please".into(), go: Some(true), attachments: Vec::new() }).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    for path in ["/".to_string(), format!("/s/{session}"), format!("/p?dir={}", site.project.path().canonicalize().unwrap().display())] {
        let (status, page) = get(&format!("{}{path}", site.address)).await;
        assert_eq!(status, 200, "{path}");
        assert!(page.contains(&session), "{path}");
        assert!(!page.contains("mot-de-la-conversation") && !page.contains("done"), "{path}: {page}");
    }
    // The other pages of the project say nothing of it either.
    let dir = site.project.path().canonicalize().unwrap().display().to_string();
    for path in [format!("/p/compare?dir={dir}"), format!("/p/mockups?dir={dir}"), format!("/doc?dir={dir}")] {
        let (status, page) = get(&format!("{}{path}", site.address)).await;
        assert_eq!(status, 200, "{path}");
        assert!(!page.contains("mot-de-la-conversation") && !page.contains("done"), "{path}: {page}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_site_answers_at_its_own_address_only() {
    let site = site(|_, _| {}, Some("https://suivi.example.org/")).await;
    let client = reqwest::Client::new();
    let ask = |host: &'static str| {
        let (client, address) = (client.clone(), site.address.clone());
        async move { client.get(address).header("host", host).send().await.unwrap().status().as_u16() }
    };
    assert_eq!(ask("127.0.0.1:4781").await, 200);
    assert_eq!(ask("localhost").await, 200);
    assert_eq!(ask("suivi.example.org").await, 200);
    // A name someone else pointed at this machine.
    assert_eq!(ask("attacker.example.net").await, 403);
}

/// The policy a page is served with, and the page.
async fn served(url: &str) -> (String, String) {
    let answer = reqwest::get(url).await.unwrap();
    assert_eq!(answer.status().as_u16(), 200, "{url}");
    let policy = answer.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    (policy, answer.text().await.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_runs_only_the_script_the_site_serves_for_it() {
    let site = site(
        |project, _| {
            std::fs::create_dir_all(project.join("maquettes")).unwrap();
            std::fs::write(project.join("README.md"), "# Hello\n").unwrap();
            std::fs::write(project.join("maquettes/page.html"), "<script src=\"app.js\"></script>").unwrap();
            std::fs::write(project.join("maquettes/app.js"), "document.title = 'mock-up'").unwrap();
        },
        None,
    )
    .await;
    let dir = site.project.path().canonicalize().unwrap().display().to_string();

    // A page of the site: its style sheet and its script are files of the
    // site, accepted under a mark made for this page and no other.
    let (policy, page) = served(&format!("{}/p?dir={dir}", site.address)).await;
    let mark = policy.split("script-src 'nonce-").nth(1).unwrap().split('\'').next().unwrap().to_string();
    assert!(mark.len() >= 32, "{policy}");
    assert!(policy.contains("default-src 'none'") && policy.contains(&format!("style-src 'nonce-{mark}'")), "{policy}");
    // Nothing written in a page runs, and a mock-up, served by the site too, is never accepted as its script.
    assert!(!policy.contains("unsafe") && !policy.contains("'self'"), "{policy}");
    assert_eq!(page.matches("<script").count(), 1, "{page}");
    assert!(page.contains(&format!("<script nonce=\"{mark}\" src=\"/assets/site.js")), "{page}");
    assert!(page.contains(&format!("<link rel=\"stylesheet\" nonce=\"{mark}\" href=\"/assets/site.css")), "{page}");
    for written in ["<style", " style=", " onclick=", " onload=", " onerror=", "javascript:"] {
        assert!(!page.contains(written), "{written}: {page}");
    }
    let (again, _) = served(&format!("{}/p?dir={dir}", site.address)).await;
    assert!(!again.contains(&mark), "{again}");

    // The files of the site, at fixed addresses. The script builds the page
    // piece by piece: it never turns text into HTML or into code.
    for (path, kind) in [("/assets/site.css", "text/css"), ("/assets/site.js", "text/javascript"), ("/assets/icon.svg", "image/svg+xml")] {
        let answer = reqwest::get(format!("{}{path}", site.address)).await.unwrap();
        assert_eq!(answer.status().as_u16(), 200, "{path}");
        assert!(answer.headers().get("content-type").unwrap().to_str().unwrap().starts_with(kind), "{path}");
    }
    let (_, script) = get(&format!("{}/assets/site.js", site.address)).await;
    for written in ["eval(", "innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "new Function", "setAttribute('style'"] {
        assert!(!script.contains(written), "{written}");
    }

    // The pages that show a document or mock-ups run no script at all, and
    // a mock-up runs shut in, in a frame or alone.
    let (policy, page) = served(&format!("{}/doc?dir={dir}", site.address)).await;
    assert!(!policy.contains("script-src") && !policy.contains("unsafe") && !page.contains("<script"), "{policy}");
    for path in [format!("/p/mockups?dir={dir}"), format!("/mockup?dir={dir}&file=maquettes/page.html")] {
        let (policy, page) = served(&format!("{}{path}", site.address)).await;
        assert!(policy.contains("frame-src 'self'") && !policy.contains("script-src") && !policy.contains("unsafe"), "{policy}");
        assert!(page.contains("sandbox=\"allow-scripts\"") && !page.contains("<script") && !page.contains("allow-same-origin"), "{page}");
    }
    let (policy, _) = served(&format!("{}/files/{}/maquettes/page.html", site.address, hex(&dir))).await;
    assert_eq!(policy, "sandbox allow-scripts");
    // Only the mock-ups the project page lists are shown on a page.
    for file in ["maquettes/app.js", "README.md", "maquettes/../README.md", "/etc/passwd"] {
        let (status, _) = get(&format!("{}/mockup?dir={dir}&file={file}", site.address)).await;
        assert_eq!(status, 404, "{file}");
    }

    // The site is read, never written to.
    let client = reqwest::Client::new();
    for path in ["/".to_string(), format!("/p?dir={dir}"), "/assets/site.js".to_string()] {
        assert_eq!(client.post(format!("{}{path}", site.address)).send().await.unwrap().status().as_u16(), 405, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn screenshots_are_compared_across_the_sessions_of_a_project() {
    let site = site(
        |project, _| {
            std::fs::create_dir_all(project.join(".serge-code")).unwrap();
            std::fs::write(project.join(".serge-code/project.toml"), "[preview]\nurl = \"http://127.0.0.1:1\"\npages = [\"/\", \"/contact\"]\n").unwrap();
            for args in [vec!["init", "-q"], vec!["add", "-A"], vec!["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-qm", "start"]] {
                assert!(std::process::Command::new("git").args(&args).current_dir(project).status().unwrap().success());
            }
        },
        None,
    )
    .await;
    let cwd = site.project.path().canonicalize().unwrap();
    let dir = cwd.display().to_string();
    let mut sessions = Vec::new();
    for _ in 0..2 {
        let created = site.client.request(RequestBody::NewSession { cwd: cwd.clone(), mode: None }).await.unwrap();
        sessions.push(created["session"]["id"].as_str().unwrap().to_string());
    }
    let (first, second) = (sessions[0].clone(), sessions[1].clone());
    // The second session leaves the folder of the project for a worktree of its own.
    let moved = site.client.request(RequestBody::Worktree { session: second.clone() }).await.unwrap();
    assert!(!Path::new(moved["cwd"].as_str().unwrap()).starts_with(&cwd));
    let shot = |session: &str, set: u32, label: &str, file: &str| {
        let folder = site.home.path().join("data/sessions").join(session).join("captures").join(set.to_string()).join(label);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(file), b"\x89PNG").unwrap();
    };
    shot(&first, 1, "before", "home-390.png");
    shot(&first, 1, "after", "home-390.png");
    shot(&first, 2, "after", "contact-1440.png");
    shot(&second, 1, "after", "home-390.png");

    // The page of a session: its versions. Sets kept by earlier releases
    // became versions: the first before is V0, each after the next one.
    let (status, page) = get(&format!("{}/s/{first}", site.address)).await;
    assert_eq!(status, 200);
    assert!(page.contains("data-viewer=") && page.contains("id=\"v0\"") && page.contains("id=\"v2\"") && !page.contains("id=\"v3\""), "{page}");
    assert!(page.contains(&format!("/s/{first}/captures/v0/home-390.png")) && page.contains(&format!("/s/{first}/captures/v2/contact-1440.png")), "{page}");
    assert!(!page.contains(&second), "{page}");

    // The page of the project: the versions of each of its sessions, the one in a worktree included.
    let (status, page) = get(&format!("{}/p/compare?dir={dir}", site.address)).await;
    assert_eq!(status, 200);
    for version in [format!("id=\"v0-{first}\""), format!("id=\"v2-{first}\""), format!("id=\"v0-{second}\"")] {
        assert!(page.contains(&version), "{version}: {page}");
    }
    let (_, page) = get(&format!("{}/p?dir={dir}", site.address)).await;
    assert!(page.contains(&first) && page.contains(&second), "{page}");

    // A screenshot is an image of a version, and nothing else in the session's folder.
    let answer = reqwest::get(format!("{}/s/{first}/captures/v0/home-390.png", site.address)).await.unwrap();
    assert_eq!((answer.status().as_u16(), answer.headers().get("content-type").unwrap().to_str().unwrap()), (200, "image/png"));
    for path in [
        format!("/s/{first}/captures/0/home-390.png"),
        format!("/s/{first}/captures/v0/index.json"),
        format!("/s/{first}/captures/v0/..%2F..%2Fjournal.jsonl"),
        format!("/s/{first}/captures/v0/..%2Fv2%2Fcontact-1440.png"),
        format!("/s/{first}/captures/..%2Fcaptures%2Fv0/home-390.png"),
        format!("/s/{first}/captures/v3/home-390.png"),
        "/s/nobody/captures/v0/home-390.png".to_string(),
    ] {
        let (status, _) = get(&format!("{}{path}", site.address)).await;
        assert_eq!(status, 404, "{path}");
    }

    // The new pages answer for the authorized folders only.
    let outside = site.outside.path().canonicalize().unwrap().display().to_string();
    for path in [format!("/p/compare?dir={outside}"), format!("/p/mockups?dir={outside}"), format!("/mockup?dir={outside}&file=x.html"), format!("/doc?dir={outside}")] {
        let (status, _) = get(&format!("{}{path}", site.address)).await;
        assert_eq!(status, 404, "{path}");
    }
}
