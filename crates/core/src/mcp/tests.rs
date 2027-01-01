use super::*;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::Router;
use std::sync::atomic::AtomicBool;

/// A server as the tests need it: what token it wants, and what it saw.
#[derive(Default)]
struct Fake {
    /// Empty: anybody may call.
    wanted: Mutex<String>,
    /// The address of the server, for its own cards.
    base: Mutex<String>,
    calls: Mutex<Vec<Value>>,
    registered: Mutex<Vec<String>>,
    /// Set: the first token no longer holds, only the renewed one does.
    renewed: AtomicBool,
}

async fn rpc(State(fake): State<Arc<Fake>>, headers: HeaderMap, body: String) -> axum::response::Response {
    let wanted = fake.wanted.lock().unwrap().clone();
    let given = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !wanted.is_empty() && given != format!("Bearer {wanted}") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let message: Value = serde_json::from_str(&body).unwrap();
    let id = message["id"].clone();
    match message["method"].as_str().unwrap_or("") {
        "initialize" => ([("Mcp-Session-Id", "s1")], axum::Json(json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2025-06-18", "capabilities": {}}}))).into_response(),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "tools/list" => {
            assert_eq!(headers.get("mcp-session-id").and_then(|v| v.to_str().ok()), Some("s1"));
            axum::Json(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [
                {"name": "state", "description": "Says how the server is.", "inputSchema": {"type": "object", "properties": {}}, "annotations": {"readOnlyHint": true}},
                {"name": "publish", "title": "Publish", "description": "Publishes a service.\nSecond line.", "inputSchema": {"type": "object", "properties": {"service": {"type": "string"}}, "required": ["service"]}}
            ]}}))
            .into_response()
        }
        "tools/call" => {
            fake.calls.lock().unwrap().push(message["params"].clone());
            let failed = message["params"]["arguments"]["service"] == "broken";
            let result = json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": format!("done: {}", message["params"]["arguments"])}], "isError": failed}});
            // As a stream of events, with a word of the server before the answer.
            let stream = format!("event: message\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\n\nevent: message\ndata: {result}\n\n");
            ([("Content-Type", "text/event-stream")], stream).into_response()
        }
        _ => axum::Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown method"}})).into_response(),
    }
}

async fn resource_card(State(fake): State<Arc<Fake>>) -> axum::Json<Value> {
    let base = fake.base.lock().unwrap().clone();
    axum::Json(json!({"resource": format!("{base}/mcp"), "authorization_servers": [base], "scopes_supported": ["admin"]}))
}

async fn server_card(State(fake): State<Arc<Fake>>) -> axum::Json<Value> {
    let base = fake.base.lock().unwrap().clone();
    axum::Json(json!({"issuer": base, "authorization_endpoint": format!("{base}/authorize"), "token_endpoint": format!("{base}/token"), "registration_endpoint": format!("{base}/register")}))
}

async fn register(State(fake): State<Arc<Fake>>, axum::Json(body): axum::Json<Value>) -> axum::response::Response {
    let redirect = body["redirect_uris"][0].as_str().unwrap_or("").to_string();
    if redirect.contains("refused") {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({"error": "invalid_redirect_uri", "error_description": "not on the list"}))).into_response();
    }
    fake.registered.lock().unwrap().push(redirect);
    (StatusCode::CREATED, axum::Json(json!({"client_id": "client-1"}))).into_response()
}

async fn token(State(fake): State<Arc<Fake>>, body: String) -> axum::response::Response {
    let given = parameters(&body);
    let field = |name: &str| given.get(name).cloned().unwrap_or_default();
    match field("grant_type").as_str() {
        "authorization_code" => {
            // The code was issued for the challenge of this verifier.
            let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(field("code_verifier").as_bytes()));
            if field("code") != format!("code-for-{challenge}") || field("client_id") != "client-1" {
                return (StatusCode::BAD_REQUEST, axum::Json(json!({"error": "invalid_grant"}))).into_response();
            }
            *fake.wanted.lock().unwrap() = "access-token-first".into();
            axum::Json(json!({"access_token": "access-token-first", "refresh_token": "refresh-token-first", "expires_in": 3600})).into_response()
        }
        "refresh_token" if field("refresh_token") == "refresh-token-first" => {
            fake.renewed.store(true, Ordering::SeqCst);
            *fake.wanted.lock().unwrap() = "access-token-second".into();
            axum::Json(json!({"access_token": "access-token-second", "refresh_token": "refresh-token-second", "expires_in": 3600})).into_response()
        }
        _ => (StatusCode::BAD_REQUEST, axum::Json(json!({"error": "invalid_grant"}))).into_response(),
    }
}

async fn serve(fake: Arc<Fake>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    *fake.base.lock().unwrap() = base.clone();
    let app = Router::new()
        .route("/mcp", post(rpc))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource_card))
        .route("/.well-known/oauth-authorization-server", get(server_card))
        .route("/register", post(register))
        .route("/token", post(token))
        .with_state(fake);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn hub(dir: &std::path::Path) -> Arc<Hub> {
    Hub::load(&Paths::under(dir))
}

/// The code the fake server would issue for the page a sign-in opens.
fn code_of(page: &str) -> (String, String) {
    let asked = parameters(page);
    (format!("code-for-{}", asked["code_challenge"]), asked["state"].clone())
}

#[tokio::test]
async fn a_server_lists_its_tools_and_runs_them() {
    let fake = Arc::new(Fake::default());
    let base = serve(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let added = hub.add("bud", &format!("{base}/mcp"), None, None).await.unwrap();
    assert_eq!(added["state"], "ready", "{added}");
    assert_eq!(added["auth"], "none");
    assert_eq!(added["tools"].as_array().unwrap().len(), 2);
    assert_eq!(added["tools"][1]["description"], "Publishes a service.");
    let offered = hub.offered();
    assert_eq!(offered.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["mcp__bud__state", "mcp__bud__publish"]);
    // Asked before what may change something, not before what only reads.
    assert!(!hub.asks(&offered[0]) && hub.asks(&offered[1]));
    let (text, failed) = hub.call(&offered[1], &json!({"service": "mail"})).await.unwrap();
    assert!(!failed && text.contains("\"service\":\"mail\""), "{text}");
    assert_eq!(fake.calls.lock().unwrap()[0]["name"], "publish");
    // An error of the tool itself is told as one.
    assert!(hub.call(&offered[1], &json!({"service": "broken"})).await.unwrap().1);
    // What was listed is there again after a restart, and so is what the user chose.
    hub.trust("bud", "publish", true).unwrap();
    hub.set("bud", Some("always".into()), None, None).await.unwrap();
    let again = self::hub(dir.path());
    assert_eq!(again.offered().len(), 2);
    assert!(!again.asks(&again.offered()[1]) && again.asks(&again.offered()[0]));
    again.set("bud", None, Some(false), None).await.unwrap();
    assert!(again.offered().is_empty());
    again.remove("bud").unwrap();
    assert!(self::hub(dir.path()).list().is_empty());
}

#[tokio::test]
async fn a_bad_address_or_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    assert!(hub.add("bud", "http://example.org/mcp", None, None).await.unwrap_err().starts_with("bad_url"));
    assert!(hub.add("my bud", "https://example.org/mcp", None, None).await.unwrap_err().starts_with("bad_name"));
    assert!(hub.add("bud", "https://example.org/mcp", None, Some("sometimes".into())).await.unwrap_err().starts_with("bad_confirm"));
    assert!(hub.list().is_empty());
}

#[tokio::test]
async fn a_token_given_by_the_user_opens_the_server() {
    let fake = Arc::new(Fake::default());
    *fake.wanted.lock().unwrap() = "token-of-the-user".into();
    let base = serve(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let added = hub.add("bud", &format!("{base}/mcp"), None, None).await.unwrap();
    assert_eq!(added["state"], "sign_in");
    assert!(hub.offered().is_empty());
    let set = hub.set("bud", None, None, Some("token-of-the-user".into())).await.unwrap();
    assert_eq!((set["state"].as_str(), set["auth"].as_str()), (Some("ready"), Some("token")));
    // The token is a key: it is never shown, and its file is the owner's only.
    assert!(!set.to_string().contains("token-of-the-user"));
    assert_eq!(crate::secrets::redact("Bearer token-of-the-user"), "Bearer [key hidden]");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(dir.path().join("config/connectors.json")).unwrap().permissions().mode() & 0o777, 0o600);
}

#[tokio::test]
async fn signing_in_from_another_device_then_renewing_the_token() {
    let fake = Arc::new(Fake::default());
    *fake.wanted.lock().unwrap() = "nobody-yet".into();
    let base = serve(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    assert_eq!(hub.add("bud", &format!("{base}/mcp"), None, None).await.unwrap()["state"], "sign_in");
    // A return address the server does not accept is said so.
    assert!(hub.sign_in("bud", "https://refused.example/oauth").await.unwrap_err().starts_with("registration_refused"));
    // The browser is elsewhere: whoever has it hands back where it ended.
    let page = hub.sign_in("bud", "https://phone.example/oauth").await.unwrap();
    assert!(page.starts_with(&format!("{base}/authorize?response_type=code&client_id=client-1&redirect_uri=https%3A%2F%2Fphone.example%2Foauth")), "{page}");
    assert!(page.contains("scope=admin") && page.contains("code_challenge_method=S256"));
    let (code, state) = code_of(&page);
    assert!(hub.finish(&format!("https://phone.example/oauth?code=wrong&state={state}")).await.unwrap_err().starts_with("sign_in_refused"));
    // A sign-in is ended once: the page is asked for again.
    assert!(hub.finish(&format!("?code={code}&state={state}")).await.unwrap_err().starts_with("unknown_sign_in"));
    let page = hub.sign_in("bud", "https://phone.example/oauth").await.unwrap();
    let (code, state) = code_of(&page);
    assert_eq!(hub.finish(&format!("https://phone.example/oauth?code={code}&state={state}")).await.unwrap(), "bud");
    // Registered once for that address, not again at the second try.
    assert_eq!(*fake.registered.lock().unwrap(), ["https://phone.example/oauth"]);
    let connector = &hub.list()[0];
    assert_eq!((connector.state(), connector.tools.len()), ("ready", 2));
    assert_eq!(connector.described()["auth"], "oauth");
    // The server stops taking the first token: it is renewed, and the call goes through.
    *fake.wanted.lock().unwrap() = "access-token-second".into();
    let offered = hub.offered();
    assert!(hub.call(&offered[0], &json!({})).await.is_ok());
    assert!(fake.renewed.load(Ordering::SeqCst));
    assert_eq!(hub.list()[0].signed.as_ref().unwrap().refresh_token, "refresh-token-second");
    // Nothing can renew it any more: the connector waits for a new sign-in.
    *fake.wanted.lock().unwrap() = "another-one".into();
    assert!(hub.call(&offered[0], &json!({})).await.unwrap_err().contains("sign in"));
    assert_eq!(hub.list()[0].state(), "sign_in");
    assert!(hub.offered().is_empty());
}

#[tokio::test]
async fn signing_in_with_a_browser_of_this_machine() {
    let fake = Arc::new(Fake::default());
    *fake.wanted.lock().unwrap() = "nobody-yet".into();
    let base = serve(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    hub.add("bud", &format!("{base}/mcp"), None, None).await.unwrap();
    let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let page = hub.sign_in("bud", &redirect).await.unwrap();
    let (code, state) = code_of(&page);
    // The browser comes back to the page Serge Code serves.
    let shown = reqwest::get(format!("{redirect}?code={code}&state={state}")).await.unwrap().text().await.unwrap();
    assert!(shown.contains("signed in to bud"), "{shown}");
    assert_eq!(hub.list()[0].state(), "ready");
}

#[test]
fn names_and_addresses() {
    assert_eq!(full_name("bud", "mettre_a_jour_code"), "mcp__bud__mettre_a_jour_code");
    assert_eq!(full_name("my.bud", "do it"), "mcp__my_bud__do_it");
    let long = full_name("a-connector-with-a-long-name", &"tool".repeat(20));
    assert_eq!(long.len(), LONGEST_NAME);
    assert_ne!(long, full_name("a-connector-with-a-long-name", &format!("{}x", "tool".repeat(20))));
    assert_eq!(well_known("https://bud.example/mcp", "oauth-protected-resource"), "https://bud.example/.well-known/oauth-protected-resource/mcp");
    assert_eq!(well_known("https://bud.example", "oauth-authorization-server"), "https://bud.example/.well-known/oauth-authorization-server");
    let given = parameters("https://x.example/cb?code=a%2Fb+c&state=s1#top");
    assert_eq!((given["code"].as_str(), given["state"].as_str()), ("a/b c", "s1"));
    assert_eq!(decode(&encode("é & ü/?")), "é & ü/?");
    assert_eq!(local_port("http://127.0.0.1:4783/callback"), Some(4783));
    assert_eq!(local_port("https://example.org/callback"), None);
}

/// A user who gives the same answer to every question, and keeps them.
struct Answers(&'static str, Mutex<Vec<String>>);

#[async_trait::async_trait]
impl crate::tools::Asker for Answers {
    async fn authorize(&self, _folder: &std::path::Path, _path: &std::path::Path) -> bool {
        false
    }
    async fn ask(&self, question: &str, options: &[String]) -> Option<String> {
        self.1.lock().unwrap().push(question.to_string());
        Some(options.iter().find(|o| o.starts_with(self.0)).cloned().unwrap_or_else(|| self.0.to_string()))
    }
}

#[tokio::test]
async fn the_lead_is_offered_the_tools_and_the_user_is_asked() {
    use crate::tools::{run, specs, Access, ToolContext};
    use tokio_util::sync::CancellationToken;
    let fake = Arc::new(Fake::default());
    let base = serve(fake.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    hub.add("bud", &format!("{base}/mcp"), None, None).await.unwrap();
    let cancel = CancellationToken::new();
    let names = |ctx: &ToolContext| specs(ctx).iter().map(|s| s.name).filter(|n| n.starts_with("mcp__")).collect::<Vec<_>>();
    let mut ctx = ToolContext { mcp: Some(hub.clone()), asks: true, ..ToolContext::new(dir.path().to_path_buf(), vec![dir.path().to_path_buf()], Access::ReadAndRun) };
    assert_eq!(names(&ctx), ["mcp__bud__state", "mcp__bud__publish"]);
    let spec = specs(&ctx).into_iter().find(|s| s.name == "mcp__bud__publish").unwrap();
    assert!(spec.description.starts_with("[connector bud] Publishes a service."));
    assert_eq!(spec.parameters["required"][0], "service");
    // A developer, who does not talk to the user, is offered none and can call none.
    let developer = ToolContext { asks: false, access: Access::Full, ..ctx.clone() };
    assert!(names(&developer).is_empty());
    assert!(!run(&developer, "mcp__bud__state", "{}", &cancel).await.ok);
    // In plan mode: only what reads.
    let plan = ToolContext { access: Access::Read, ..ctx.clone() };
    assert_eq!(names(&plan), ["mcp__bud__state"]);
    assert!(run(&plan, "mcp__bud__state", "{}", &cancel).await.ok);
    assert!(!run(&plan, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await.ok);
    // What reads is called without a question; what changes is asked, and nobody to ask is a refusal.
    assert!(run(&ctx, "mcp__bud__state", "{}", &cancel).await.ok);
    assert!(run(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await.content.contains("nobody to ask"));
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    let refusing = Arc::new(Answers("No", Mutex::default()));
    ctx.asker = Some(refusing.clone());
    let refused = run(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await;
    assert!(!refused.ok && refused.content.contains("refused"), "{}", refused.content);
    assert!(refusing.1.lock().unwrap()[0].contains("\"publish\"") && refusing.1.lock().unwrap()[0].contains("\"service\":\"mail\""));
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    // The user's own words stop the call and reach the model.
    ctx.asker = Some(Arc::new(Answers("not that service", Mutex::default())));
    assert!(run(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await.content.contains("not that service"));
    // "Do not ask again": called, and the next call is not asked.
    let agreeing = Arc::new(Answers("Yes, and", Mutex::default()));
    ctx.asker = Some(agreeing.clone());
    let done = run(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await;
    assert!(done.ok && done.content.contains("done:"), "{}", done.content);
    assert!(run(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#, &cancel).await.ok);
    assert_eq!(agreeing.1.lock().unwrap().len(), 1);
    assert_eq!(hub.list()[0].trusted, ["publish"]);
    // An error of the tool is one for the model too; a tool that is gone is said so.
    assert!(!run(&ctx, "mcp__bud__publish", r#"{"service":"broken"}"#, &cancel).await.ok);
    assert!(run(&ctx, "mcp__bud__gone", "{}", &cancel).await.content.contains("unknown tool"));
    assert_eq!(crate::tools::call_summary(&ctx, "mcp__bud__publish", r#"{"service":"mail"}"#), "bud: publish {\"service\":\"mail\"}");
}
