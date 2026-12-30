//! The follow-up site: what it shows, and above all what it must never show.

use serge_code_core::config::{Config, Paths};
use serge_code_core::protocol::RequestBody;
use serge_code_core::provider::scripted::Scripted;
use serge_code_core::provider::{ChatResponse, Providers};
use serge_code_core::service::{bind, Service};
use std::path::Path;
use std::sync::Arc;

struct Site {
    _home: tempfile::TempDir,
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
    Site { _home: home, project, outside, address, client }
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
