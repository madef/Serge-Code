//! The service seen from its screens, with a provider that plays a script.

use serde_json::Value;
use serge_code_core::client::{Client, Events};
use serge_code_core::config::{Config, Paths, SendMode};
use serge_code_core::protocol::{EndReason, EventKind, Notification, RequestBody, ServerMessage, Upload, Usage};
use serge_code_core::provider::scripted::Scripted;
use serge_code_core::provider::{ChatResponse, Message, Providers, ToolCall};
use serge_code_core::service::{bind, Service};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn say(text: &str) -> ChatResponse {
    ChatResponse { content: text.into(), usage: Usage { input_tokens: 10, cached_tokens: 0, output_tokens: 2, requests: 1, ..Usage::default() }, ..ChatResponse::default() }
}

fn call(name: &str, arguments: &str) -> ChatResponse {
    ChatResponse {
        tool_calls: vec![ToolCall { id: "c1".into(), name: name.into(), arguments: arguments.into() }],
        usage: Usage { input_tokens: 5, cached_tokens: 0, output_tokens: 1, requests: 1, ..Usage::default() },
        ..ChatResponse::default()
    }
}

fn config(project: &Path, send: SendMode) -> Config {
    let mut config = Config::default();
    config.console.send = send;
    config.roles.lead.model = "test/model".into();
    config.chain.team = false;
    config.authorize(&project.canonicalize().unwrap());
    config
}

async fn start(paths: &Paths, config: Config, provider: Arc<Scripted>) -> Arc<Service> {
    let service = Service::new(paths.clone(), config, Providers::single("test", provider)).unwrap();
    let listener = bind(paths).unwrap();
    tokio::spawn(service.clone().serve(listener));
    service
}

/// Reads events until a turn ends; returns the kinds seen, in order.
async fn until_turn_end(events: &mut Events) -> Vec<(u64, EventKind)> {
    let mut seen = Vec::new();
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("the turn should end").expect("connection open");
        if let ServerMessage::Event { event, .. } = message {
            let ended = matches!(event.kind, EventKind::TurnEnded { .. });
            seen.push((event.seq, event.kind));
            if ended {
                return seen;
            }
        }
    }
}

fn session_id(reply: &Value) -> String {
    reply["session"]["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_messages_wait_for_go_and_two_screens_see_the_same_journal() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![call("write_file", "{\"path\":\"out.txt\",\"content\":\"made\\n\"}"), say("Done.")]));
    let service = start(&paths, config(project.path(), SendMode::Queue), provider.clone()).await;

    let (first, mut first_events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&first.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    first.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    let sent = first.request(RequestBody::Send { session: id.clone(), text: "first part".into(), go: None, attachments: vec![] }).await.unwrap();
    assert_eq!(sent["started"], false);
    first.request(RequestBody::Send { session: id.clone(), text: "second part".into(), go: None, attachments: vec![] }).await.unwrap();
    first.request(RequestBody::Send { session: id.clone(), text: "a mistake".into(), go: None, attachments: vec![] }).await.unwrap();
    assert_eq!(first.request(RequestBody::Unqueue { session: id.clone(), message: 3 }).await.unwrap()["removed"], true);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(provider.requests.lock().unwrap().is_empty(), "no model is called before /go");

    // A second screen joins late, replays the journal, and is the one that starts the work.
    let (second, mut second_events) = Client::connect(&paths.socket).await.unwrap();
    second.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    assert_eq!(second.request(RequestBody::Go { session: id.clone() }).await.unwrap()["started"], true);

    let seen_first = until_turn_end(&mut first_events).await;
    let seen_second = until_turn_end(&mut second_events).await;
    assert_eq!(seen_first, seen_second);
    let seqs: Vec<u64> = seen_first.iter().map(|(seq, _)| *seq).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    assert!(matches!(&seen_first.last().unwrap().1, EventKind::TurnEnded { reason: EndReason::Done, usage, .. } if usage.requests == 2));
    // Each request told what it cost as it came back, before the end of the turn.
    assert_eq!(seen_first.iter().filter(|(_, kind)| matches!(kind, EventKind::Spent { role, usage, .. } if role == "solo" && usage.requests == 1)).count(), 2);
    assert!(seen_first.iter().any(|(_, kind)| matches!(kind, EventKind::TurnStarted { messages, .. } if messages == &vec![1, 2])));

    assert_eq!(std::fs::read_to_string(project.path().join("out.txt")).unwrap(), "made\n");
    {
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(&requests[0].messages[1], Message::User { content, .. } if content == "first part\n\nsecond part"));
    }

    // The service stops and starts again: the session is still there, whole.
    service.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let again = Arc::new(Scripted::new(vec![say("Still here.")]));
    start(&paths, config(project.path(), SendMode::Direct), again.clone()).await;
    let (third, mut third_events) = Client::connect(&paths.socket).await.unwrap();
    let listed = third.request(RequestBody::ListSessions).await.unwrap();
    assert_eq!(listed["sessions"][0]["id"], id.as_str());
    assert_eq!(listed["sessions"][0]["title"], "first part");
    let last = seqs.len() as u64;
    third.request(RequestBody::Attach { session: id.clone(), after_seq: last }).await.unwrap();
    third.request(RequestBody::Send { session: id.clone(), text: "and now?".into(), go: None, attachments: vec![] }).await.unwrap();
    let seen_third = until_turn_end(&mut third_events).await;
    assert_eq!(seen_third[0].0, last + 1, "only what is new is sent to a screen that knows the rest");
    // The model gets the whole earlier conversation back.
    assert_eq!(again.requests.lock().unwrap()[0].messages.len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_joined_to_a_message_is_read_back_whole_or_smaller() {
    use base64::Engine;
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    start(&paths, config(project.path(), SendMode::Queue), Arc::new(Scripted::default())).await;
    let (client, _events) = Client::connect(&paths.socket).await.unwrap();
    let id = client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap()["session"]["id"].as_str().unwrap().to_string();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(400, 200).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let code = base64::engine::general_purpose::STANDARD;
    let uploads = vec![
        Upload { name: "notes.txt".into(), media_type: None, data: code.encode("remember the milk") },
        Upload { name: "wide shot.png".into(), media_type: None, data: code.encode(&png) },
    ];
    let sent = client.request(RequestBody::Send { session: id.clone(), text: "look".into(), go: None, attachments: uploads }).await.unwrap();
    let message = sent["id"].as_u64().unwrap();
    let ask = |index, max_side| client.request(RequestBody::Attachment { session: id.clone(), message, index, max_side });
    let notes = ask(0, None).await.unwrap();
    assert_eq!((notes["media_type"].as_str().unwrap(), code.decode(notes["data"].as_str().unwrap()).unwrap()), ("text/plain", b"remember the milk".to_vec()));
    // As it was received when no size is asked, or when it is small enough.
    assert_eq!(code.decode(ask(1, None).await.unwrap()["data"].as_str().unwrap()).unwrap(), png);
    assert_eq!(ask(1, Some(800)).await.unwrap()["media_type"], "image/png");
    let small = ask(1, Some(100)).await.unwrap();
    assert_eq!(small["media_type"], "image/jpeg");
    let picture = image::load_from_memory(&code.decode(small["data"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!((picture.width(), picture.height()), (100, 50));
    assert!(ask(2, None).await.unwrap_err().to_string().starts_with("unknown_attachment"));
}

/// A provider that lists no model, and accepts one key only.
async fn provider_accepting(key: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = vec![0u8; 4096];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let asked = String::from_utf8_lossy(&buffer[..read]).to_lowercase();
            let (status, body) = if asked.contains(&format!("authorization: bearer {key}")) { ("200 OK", r#"{"data":[]}"#) } else { ("401 Unauthorized", "{}") };
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_replaced_only_by_one_the_provider_accepts() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    start(&paths, config(project.path(), SendMode::Direct), Arc::new(Scripted::default())).await;
    let (client, _events) = Client::connect(&paths.socket).await.unwrap();
    let address = provider_accepting("good").await;
    client.request(RequestBody::ProviderAdd { name: "shop".into(), kind: "openai-compatible".into(), key: Some("good".into()), base_url: Some(address) }).await.unwrap();
    client.request(RequestBody::ModelsSet { provider: "shop".into(), models: vec!["one".into()] }).await.unwrap();
    let stored = || std::fs::read_to_string(paths.config_dir.join("keys.toml")).unwrap();
    // A key the provider refuses does not take the place of the one that works.
    let refused = client.request(RequestBody::ProviderKey { name: "shop".into(), key: "bad".into() }).await.unwrap_err();
    assert!(refused.to_string().starts_with("key_refused"), "{refused}");
    assert!(stored().contains("good") && !stored().contains("bad"));
    assert!(client.request(RequestBody::ProviderKey { name: "nobody".into(), key: "good".into() }).await.unwrap_err().to_string().starts_with("unknown_provider"));
    // An accepted one does, and the models kept stay.
    let listening = provider_accepting("better").await;
    client.request(RequestBody::ProviderAdd { name: "shop".into(), kind: "openai-compatible".into(), key: None, base_url: Some(listening) }).await.unwrap();
    let replaced = client.request(RequestBody::ProviderKey { name: "shop".into(), key: " better ".into() }).await.unwrap();
    assert!(replaced["warning"].is_null());
    assert!(stored().contains("better") && !stored().contains("good"));
    assert_eq!(Config::load(&paths).unwrap().providers["shop"].models, ["one"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_must_be_authorized_first() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    start(&paths, config(project.path(), SendMode::Direct), Arc::new(Scripted::default())).await;
    let (client, _events) = Client::connect(&paths.socket).await.unwrap();
    let refused = client.request(RequestBody::NewSession { cwd: elsewhere.path().to_path_buf(), mode: None }).await.unwrap_err();
    assert!(refused.to_string().starts_with("folder_not_authorized"));
    let added = client.request(RequestBody::AuthorizeFolder { path: elsewhere.path().to_path_buf() }).await.unwrap();
    assert_eq!(added["added"], true);
    client.request(RequestBody::NewSession { cwd: elsewhere.path().join(".").to_path_buf(), mode: None }).await.unwrap();
    // The authorization is written down for the next start.
    let saved = Config::load(&paths).unwrap();
    assert_eq!(saved.folders.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_during_the_work_is_read_at_the_next_step() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![call("run_command", "{\"command\":\"sleep 0.5\"}"), say("I am at the first step. One."), say("Three.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "one".into(), go: None, attachments: vec![] }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.request(RequestBody::Send { session: id.clone(), text: "where are you?".into(), go: None, attachments: vec![] }).await.unwrap();
    // A message only queued waits for the end of the turn, as before.
    client.request(RequestBody::Send { session: id.clone(), text: "three".into(), go: Some(false), attachments: vec![] }).await.unwrap();
    let first = until_turn_end(&mut events).await;
    // It did not wait for the end of the turn: the model read it after its command.
    assert!(first.iter().any(|(_, kind)| matches!(kind, EventKind::Interjected { text, .. } if text == "where are you?")));
    assert!(first.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text.starts_with("I am at the first step"))));
    {
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(matches!(requests[1].messages.last().unwrap(), Message::User { content, .. } if content == "[The user adds, while you work:\nwhere are you?\n]"));
    }
    client.request(RequestBody::Go { session: id.clone() }).await.unwrap();
    let second = until_turn_end(&mut events).await;
    assert!(second.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "Three.")));
}

/// A team of one model: the lead delegates, the developer runs `command`,
/// and the user writes `message` while it runs. `aside` is what the lead's
/// stand-in answers; `rest` what the models say afterwards.
async fn written_to_during_a_delegation(command: &str, message: &str, aside: ChatResponse, rest: Vec<ChatResponse>) -> (Vec<(u64, EventKind)>, Arc<Scripted>) {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let mut script = vec![call("delegate", r#"{"tasks":[{"title":"Paint","brief":"Paint the wall."}]}"#), call("run_command", &format!("{{\"command\":\"{command}\"}}")), aside];
    script.extend(rest);
    let provider = Arc::new(Scripted::new(script));
    let mut config = config(project.path(), SendMode::Direct);
    config.chain.team = true;
    config.roles.developer.models = vec!["test/model".into()];
    start(&paths, config, provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "paint the wall".into(), go: None, attachments: vec![] }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    client.request(RequestBody::Send { session: id.clone(), text: message.into(), go: None, attachments: vec![] }).await.unwrap();
    (until_turn_end(&mut events).await, provider)
}

fn last_user(request: &serge_code_core::provider::ChatRequest) -> String {
    request.messages.iter().rev().find_map(|m| match m { Message::User { content, .. } => Some(content.clone()), _ => None }).unwrap_or_default()
}

fn last_tool(request: &serge_code_core::provider::ChatRequest) -> String {
    request.messages.iter().rev().find_map(|m| match m { Message::Tool { content, .. } => Some(content.clone()), _ => None }).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_asked_while_the_developers_work_is_answered_at_once() {
    let rest = vec![say("Painted."), call("submit_review", r#"{"approved":true,"remarks":[]}"#), say("The wall is painted.")];
    let (seen, provider) = written_to_during_a_delegation("sleep 1", "where are you?", say("The developer is painting the wall."), rest).await;
    let at = |wanted: &str| seen.iter().position(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == wanted)).unwrap_or_else(|| panic!("{wanted} was not said"));
    // Answered while the work ran, which then went on to its end.
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Interjected { text, .. } if text == "where are you?")));
    assert!(at("The developer is painting the wall.") < at("The wall is painted."));
    assert!(matches!(&seen.last().unwrap().1, EventKind::TurnEnded { reason: EndReason::Done, by_role, .. } if by_role.iter().any(|role| role.role == "lead" && role.usage.requests == 3)));
    let requests = provider.requests.lock().unwrap();
    // The stand-in read the request, the work in progress and the message; it can answer, pass on, interrupt or put aside.
    let asked = last_user(&requests[2]);
    assert!(asked.starts_with("paint the wall") && asked.contains("The work in progress:") && asked.contains("Paint the wall.") && asked.ends_with("The user's message:\nwhere are you?"), "{asked}");
    let names: Vec<&str> = requests[2].tools.iter().map(|tool| tool.name).collect();
    assert!(["tell_developers", "interrupt", "later", "ask_user", "read_file"].iter().all(|name| names.contains(name)) && !names.contains(&"run_command") && !names.contains(&"delegate"), "{names:?}");
    // The conversation of the lead does not hold the aside.
    assert!(!last_tool(&requests[5]).contains("where are you"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_precision_is_passed_on_to_the_developers_at_work() {
    let rest = vec![say("Painted blue."), call("submit_review", r#"{"approved":true,"remarks":[]}"#), say("The wall is blue.")];
    let (seen, provider) = written_to_during_a_delegation("sleep 1", "blue, please", call("tell_developers", r#"{"message":"The wall must be blue."}"#), rest).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Notice { text } if text == "passed on to the developers: The wall must be blue.")));
    let requests = provider.requests.lock().unwrap();
    // The developer reads it after its command; the lead learns it with the report.
    assert_eq!(last_user(&requests[3]), "[The user adds, while you work:\nThe wall must be blue.\n]");
    assert!(last_tool(&requests[5]).contains("the user wrote: blue, please — passed on as: The wall must be blue."), "{}", last_tool(&requests[5]));
    // The reviewer judges the work against what the user added too.
    assert!(last_user(&requests[4]).contains("the user changed what is asked") && last_user(&requests[4]).contains("The wall must be blue."));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_makes_the_work_wrong_interrupts_it() {
    let (seen, provider) = written_to_during_a_delegation("sleep 20", "stop, it is the ceiling", call("interrupt", r#"{"why":"the ceiling, not the wall"}"#), vec![say("I plan the ceiling instead.")]).await;
    // The developers stop, nobody reviews, and the lead goes on with the message.
    assert!(!seen.iter().any(|(_, kind)| matches!(kind, EventKind::Review { .. })));
    assert!(matches!(&seen.last().unwrap().1, EventKind::TurnEnded { reason: EndReason::Done, .. }));
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "I plan the ceiling instead.")));
    let requests = provider.requests.lock().unwrap();
    let told = last_tool(&requests[3]);
    assert!(told.starts_with("This delegation was interrupted") && told.contains("The user wrote: stop, it is the ceiling") && told.contains("the ceiling, not the wall"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_put_aside_starts_the_next_turn() {
    let rest = vec![say("Painted."), call("submit_review", r#"{"approved":true,"remarks":[]}"#), say("The wall is painted."), say("Now the door.")];
    let (seen, provider) = written_to_during_a_delegation("sleep 1", "then the door", call("later", "{}"), rest).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Queued { text, .. } if text == "then the door")));
    // The next turn starts by itself on it.
    for _ in 0..100 {
        if provider.requests.lock().unwrap().len() == 7 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 7);
    assert_eq!(last_user(&requests[6]), "then the door");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_joined_to_a_message_reaches_the_model_and_survives_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("I see the picture.")]));
    let service = start(&paths, config(project.path(), SendMode::Queue), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    // "iVBORw==" is the four bytes that start a PNG file.
    let picture = Upload { name: "mock up.png".into(), media_type: None, data: "iVBORw==".into() };
    client.request(RequestBody::Send { session: id.clone(), text: "look at @mock".into(), go: Some(false), attachments: vec![picture] }).await.unwrap();

    // The service restarts before the work starts: the file is still joined.
    service.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(events);
    start(&paths, config(project.path(), SendMode::Queue), provider.clone()).await;
    let (client, fresh) = Client::connect(&paths.socket).await.unwrap();
    events = fresh;
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Go { session: id.clone() }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Queued { attachments, .. } if attachments.len() == 1 && attachments[0].media_type == "image/png" && attachments[0].size == 4)));
    let requests = provider.requests.lock().unwrap();
    let Message::User { attachments, .. } = &requests[0].messages[1] else { panic!("no user message") };
    assert_eq!(attachments.len(), 1);
    assert_eq!(std::fs::read(&attachments[0].path).unwrap(), [0x89, b'P', b'N', b'G']);
}

#[tokio::test(flavor = "multi_thread")]
async fn writing_outside_the_authorized_folders_is_put_to_the_screens() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let target = elsewhere.path().canonicalize().unwrap().join("note.txt");
    let paths = Paths::under(home.path());
    let write = format!("{{\"path\":{:?},\"content\":\"hello\"}}", target.to_string_lossy());
    let provider = Arc::new(Scripted::new(vec![call("write_file", &write), say("Written.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "write it".into(), go: None, attachments: vec![] }).await.unwrap();
    // The work waits for the answer of a screen.
    let question = loop {
        let message = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap();
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Question { id, path, .. } = event.kind {
                assert_eq!(path, Some(elsewhere.path().canonicalize().unwrap()));
                break id;
            }
        }
    };
    assert!(!target.exists());
    client.request(RequestBody::Answer { session: id.clone(), question, allow: Some(true), text: None }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Answered { allow: Some(true), .. })));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello");
    // The folder is now authorized for good.
    assert!(Config::load(&paths).unwrap().is_allowed(&target));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_moves_into_its_own_worktree_and_shows_its_diff() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("a.txt"), "one\n").unwrap();
    for args in [vec!["init", "-q"], vec!["add", "-A"], vec!["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-qm", "start"]] {
        assert!(std::process::Command::new("git").args(&args).current_dir(project.path()).status().unwrap().success());
    }
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![call("edit_file", r#"{"path":"a.txt","old_string":"one","new_string":"two"}"#), say("Changed.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    let moved = client.request(RequestBody::Worktree { session: id.clone() }).await.unwrap();
    let worktree = std::path::PathBuf::from(moved["cwd"].as_str().unwrap());
    assert!(worktree.starts_with(home.path().canonicalize().unwrap()) && worktree.join("a.txt").exists());
    client.request(RequestBody::Send { session: id.clone(), text: "change it".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    // The change is in the worktree; the original folder is untouched.
    assert_eq!(std::fs::read_to_string(worktree.join("a.txt")).unwrap(), "two\n");
    assert_eq!(std::fs::read_to_string(project.path().join("a.txt")).unwrap(), "one\n");
    let diff = client.request(RequestBody::Diff { session: id }).await.unwrap();
    assert!(diff["diff"].as_str().unwrap().contains("-one") && diff["diff"].as_str().unwrap().contains("+two"));
    assert!(diff["status"].as_str().unwrap().contains("a.txt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_asks_the_user_and_goes_on_with_the_answer() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![call("ask_user", r#"{"question":"Blue or red?","options":["blue","red"]}"#), say("Red it is.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (first, mut first_events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&first.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    first.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    first.request(RequestBody::Send { session: id.clone(), text: "paint it".into(), go: None, attachments: vec![] }).await.unwrap();
    let question = loop {
        let message = tokio::time::timeout(Duration::from_secs(10), first_events.recv()).await.unwrap().unwrap();
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Question { id, text, path, options } = event.kind {
                assert_eq!((text.as_str(), path, options.len()), ("Blue or red?", None, 2));
                break id;
            }
        }
    };
    // The session says it waits; any screen may answer, here a second one.
    let listed = first.request(RequestBody::ListSessions).await.unwrap();
    assert_eq!(listed["sessions"][0]["asking"], true);
    let (second, _second_events) = Client::connect(&paths.socket).await.unwrap();
    assert_eq!(second.request(RequestBody::Answer { session: id.clone(), question, allow: None, text: Some("red".into()) }).await.unwrap()["answered"], true);
    // A second answer comes too late.
    assert_eq!(first.request(RequestBody::Answer { session: id.clone(), question, allow: None, text: Some("blue".into()) }).await.unwrap()["answered"], false);
    let seen = until_turn_end(&mut first_events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Answered { text: Some(text), .. } if text == "red")));
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "Red it is.")));
    let requests = provider.requests.lock().unwrap();
    assert!(matches!(requests[1].messages.last().unwrap(), Message::Tool { content, .. } if content == "The user answered: red"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mode_of_a_session_changes_between_plan_and_automatic() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("Here is the plan."), say("Done.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::SetMode { session: id.clone(), mode: serge_code_core::protocol::Mode::Plan }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "plan it".into(), go: None, attachments: vec![] }).await.unwrap();
    let planned = until_turn_end(&mut events).await;
    assert!(planned.iter().any(|(_, kind)| matches!(kind, EventKind::ModeChanged { mode: serge_code_core::protocol::Mode::Plan })));
    client.request(RequestBody::SetMode { session: id.clone(), mode: serge_code_core::protocol::Mode::Auto }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "do it".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    assert_eq!(client.request(RequestBody::ListSessions).await.unwrap()["sessions"][0]["mode"], "auto");
    let requests = provider.requests.lock().unwrap();
    let tools = |i: usize| requests[i].tools.iter().map(|t| t.name).collect::<Vec<_>>();
    // In plan mode the model has no tool that writes or runs; in automatic mode it has them back.
    assert!(!tools(0).contains(&"edit_file") && !tools(0).contains(&"run_command") && tools(0).contains(&"read_file"));
    assert!(tools(1).contains(&"edit_file") && tools(1).contains(&"run_command"));
    assert!(matches!(&requests[0].messages[0], Message::System { content } if content.contains("plan mode")));
    assert!(matches!(&requests[1].messages[0], Message::System { content } if !content.contains("plan mode")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_chosen_for_a_session_holds_for_that_session_only() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("One."), say("Two."), say("Three.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let mut ask = async |session: &str, text: &str| {
        client.request(RequestBody::Attach { session: session.to_string(), after_seq: 0 }).await.unwrap();
        client.request(RequestBody::Send { session: session.to_string(), text: text.into(), go: None, attachments: vec![] }).await.unwrap();
        until_turn_end(&mut events).await;
        client.request(RequestBody::Detach { session: session.to_string() }).await.unwrap();
    };
    let new = || client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None });
    let (first, second) = (session_id(&new().await.unwrap()), session_id(&new().await.unwrap()));

    // The first session takes another model; the second keeps the general one.
    let set = client.request(RequestBody::RoleSet { role: "solo".into(), model: Some("test/special".into()), effort: Some("low".into()), effort_mode: None, session: Some(first.clone()), scope: None }).await.unwrap();
    assert_eq!((set["scope"].as_str(), set["origin"]["solo"].as_str()), (Some("session"), Some("session")));
    ask(&first, "one").await;
    ask(&second, "two").await;
    // A choice for the project reaches the second session, and not the first, which has its own.
    client.request(RequestBody::RoleSet { role: "solo".into(), model: Some("test/for-project".into()), effort: None, effort_mode: None, session: Some(second.clone()), scope: Some("project".into()) }).await.unwrap();
    ask(&second, "three").await;
    let listed = client.request(RequestBody::RoleList { session: Some(second.clone()) }).await.unwrap();
    assert_eq!((listed["roles"]["solo"]["model"].as_str(), listed["origin"]["solo"].as_str()), (Some("for-project").map(|_| "test/for-project"), Some("project")));
    assert_eq!(client.request(RequestBody::RoleList { session: Some(first) }).await.unwrap()["roles"]["solo"]["model"], "test/special");
    // The general configuration did not move.
    assert_eq!(client.request(RequestBody::RoleList { session: None }).await.unwrap()["roles"]["lead"]["model"], "test/model");
    let requests = provider.requests.lock().unwrap();
    let models: Vec<&str> = requests.iter().map(|r| r.model.as_str()).collect();
    assert_eq!(models, ["special", "model", "for-project"]);
    assert_eq!(requests[0].effort.as_deref(), Some("low"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_cut_by_a_restart_keeps_what_it_had_done() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("notes.txt"), "the colour is teal\n").unwrap();
    let paths = Paths::under(home.path());
    // The model reads a file, then asks a question nobody answers: the turn is under way.
    let provider = Arc::new(Scripted::new(vec![call("read_file", r#"{"path":"notes.txt"}"#), call("ask_user", r#"{"question":"Blue or red?"}"#), say("Teal, as the notes say.")]));
    let service = start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "what colour?".into(), go: None, attachments: Vec::new() }).await.unwrap();
    let question = loop {
        let message = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("a question").expect("connection open");
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Question { id, .. } = event.kind {
                break id;
            }
        }
    };
    // Had the service been killed here, the conversation on the disk already
    // holds the request and what the first step found.
    let kept = std::fs::read_to_string(paths.sessions_dir().join(&id).join("history.json")).unwrap();
    assert!(kept.contains("what colour?") && kept.contains("the colour is teal"), "{kept}");

    // It is stopped properly instead: the turn ends, the question is withdrawn for every screen.
    service.shutdown.cancel();
    let mut withdrawn = false;
    while let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Answered { id, allow: None, text: None } = event.kind {
                withdrawn |= id == question;
            }
        }
    }
    assert!(withdrawn, "the question should be withdrawn");
    tokio::time::sleep(Duration::from_millis(200)).await;

    // After the restart the next message is answered by a model that has the whole story.
    let after = Arc::new(Scripted::new(vec![say("Teal.")]));
    start(&paths, config(project.path(), SendMode::Direct), after.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    // Only what comes next is followed: the journal already holds the end of the turn that was cut.
    let listed = client.request(RequestBody::ListSessions).await.unwrap();
    let last = listed["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id.as_str()).unwrap()["last_seq"].as_u64().unwrap();
    client.request(RequestBody::Attach { session: id.clone(), after_seq: last }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "so?".into(), go: None, attachments: Vec::new() }).await.unwrap();
    until_turn_end(&mut events).await;
    let requests = after.requests.lock().unwrap();
    let told = serde_json::to_string(&requests[0].messages).unwrap();
    assert!(told.contains("what colour?") && told.contains("the colour is teal") && told.contains("so?"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_journal_cut_in_the_middle_of_a_line_loses_that_line_only() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("Voilà : été.")]));
    let service = start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "bonjour".into(), go: None, attachments: Vec::new() }).await.unwrap();
    let before = until_turn_end(&mut events).await.len();
    service.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(200)).await;

    // A crash in the middle of a write: half a line, cut inside a character,
    // after a line that an older version cannot read.
    let journal = paths.sessions_dir().join(&id).join("journal.jsonl");
    let mut bytes = std::fs::read(&journal).unwrap();
    let whole = bytes.len();
    bytes.extend_from_slice(b"{\"seq\":900,\"time\":1,\"kind\":\"from_the_future\"}\n");
    bytes.extend_from_slice("{\"seq\":901,\"time\":1,\"kind\":\"assistant_text\",\"text\":\"ét".as_bytes());
    bytes.truncate(bytes.len() - 1);
    std::fs::write(&journal, &bytes).unwrap();

    start(&paths, config(project.path(), SendMode::Direct), Arc::new(Scripted::new(vec![say("Encore là.")]))).await;
    let (client, _events) = Client::connect(&paths.socket).await.unwrap();
    let sessions = client.request(RequestBody::ListSessions).await.unwrap();
    assert!(sessions["sessions"].as_array().unwrap().iter().any(|s| s["id"] == id.as_str()), "the session should still be there: {sessions}");
    let kept = sessions["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id.as_str()).unwrap()["last_seq"].as_u64().unwrap();
    assert!(kept as usize >= before, "{kept} events kept, {before} written");
    // The half line is gone; the unreadable one was passed over, not everything after it.
    assert!(std::fs::metadata(&journal).unwrap().len() as usize >= whole);
    assert!(!std::fs::read(&journal).unwrap().ends_with(b"\xc3"));
}

async fn next_question(events: &mut Events) -> u64 {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("a question").expect("connection open");
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Question { id, .. } = event.kind {
                return id;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn plan_mode_chosen_during_the_work_stops_the_writes_at_once() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    // The model asks something, then tries to write: in between, the user chooses plan mode.
    let provider = Arc::new(Scripted::new(vec![call("ask_user", r#"{"question":"Shall I?"}"#), call("write_file", r#"{"path":"late.txt","content":"x"}"#), say("I stopped there.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "go".into(), go: None, attachments: vec![] }).await.unwrap();
    let question = next_question(&mut events).await;
    client.request(RequestBody::SetMode { session: id.clone(), mode: serge_code_core::protocol::Mode::Plan }).await.unwrap();
    client.request(RequestBody::Answer { session: id.clone(), question, allow: None, text: Some("yes".into()) }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::ToolResult { ok: false, .. })), "{seen:?}");
    assert!(!project.path().join("late.txt").exists());
    let requests = provider.requests.lock().unwrap();
    assert!(matches!(requests[2].messages.last().unwrap(), Message::Tool { content, .. } if content.contains("plan mode")));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_real_place_outside_is_put_to_the_user() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path().join("nowhere.txt"), project.path().join("broken")).unwrap();
    let paths = Paths::under(home.path());
    // An empty path and a link that points nowhere are mistakes of the model, not questions for the user.
    let provider = Arc::new(Scripted::new(vec![call("write_file", r#"{"path":"","content":"x"}"#), call("write_file", r#"{"path":"broken","content":"x"}"#), say("Neither worked.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "write".into(), go: None, attachments: vec![] }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(!seen.iter().any(|(_, kind)| matches!(kind, EventKind::Question { .. })), "{seen:?}");
    assert!(!outside.path().join("nowhere.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_folder_is_gone_says_so() {
    let home = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("unused")]));
    start(&paths, config(parent.path(), SendMode::Queue), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.clone(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "hello".into(), go: Some(false), attachments: vec![] }).await.unwrap();
    std::fs::remove_dir(&project).unwrap();
    assert_eq!(client.request(RequestBody::Go { session: id.clone() }).await.unwrap()["started"], false);
    let told = loop {
        let message = tokio::time::timeout(Duration::from_secs(5), events.recv()).await.expect("an error").expect("connection open");
        if let ServerMessage::Event { event, .. } = message {
            if let EventKind::Error { message } = event.kind {
                break message;
            }
        }
    };
    assert!(told.contains("no longer exists"), "{told}");
    assert!(provider.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_service_at_a_time_holds_an_installation() {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let _first = bind(&paths).unwrap();
    // Even with the socket removed by hand, a second service is refused while the first lives.
    std::fs::remove_file(&paths.socket).unwrap();
    assert!(bind(&paths).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_moves_to_another_project_and_keeps_its_conversation() {
    let home = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let (first, second) = (parent.path().join("first"), parent.path().join("second"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("here.txt"), "second project\n").unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("In the first."), call("read_file", r#"{"path":"here.txt"}"#), say("In the second.")]));
    start(&paths, config(parent.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: first.clone(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "where are we?".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;

    // A folder that is not authorized is refused; an authorized one is taken.
    assert!(client.request(RequestBody::SetFolder { session: id.clone(), cwd: outside.path().to_path_buf() }).await.unwrap_err().to_string().starts_with("folder_not_authorized"));
    client.request(RequestBody::SetFolder { session: id.clone(), cwd: second.clone() }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "and now?".into(), go: None, attachments: vec![] }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::FolderChanged { .. })));
    // The file of the second project was read by its relative name, and the first exchange is still there.
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::ToolResult { ok: true, .. })), "{seen:?}");
    let requests = provider.requests.lock().unwrap();
    let told = serde_json::to_string(&requests.last().unwrap().messages).unwrap();
    assert!(told.contains("where are we?") && told.contains("second project"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reporter_tells_the_last_exchange_without_entering_the_conversation() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    std::fs::write(project.path().join("a.txt"), "one\n").unwrap();
    let provider = Arc::new(Scripted::new(vec![
        say("It says one."),
        // The reporter: a word, a look at a file, then the report.
        ChatResponse { content: "Let me check a.txt.".into(), ..call("read_file", r#"{"path":"a.txt"}"#) },
        say("# Report\nThe model answered that a.txt says one."),
        say("Still one."),
    ]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();

    // Nothing to report on before the first exchange.
    let early = client.request(RequestBody::Report { session: id.clone(), exchanges: None, question: None }).await;
    assert!(early.unwrap_err().to_string().contains("nothing_to_report"));

    client.request(RequestBody::Send { session: id.clone(), text: "What does a.txt say?".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    let reply = client.request(RequestBody::Report { session: id.clone(), exchanges: Some(0), question: Some("Why so short?".into()) }).await.unwrap();
    assert_eq!((reply["started"].as_bool(), reply["exchanges"].as_u64(), reply["model"].as_str()), (Some(true), Some(1), Some("test/model")));
    let seen: Vec<EventKind> = until_turn_end(&mut events).await.into_iter().map(|(_, kind)| kind).collect();

    assert!(matches!(&seen[0], EventKind::TurnStarted { messages, .. } if messages.is_empty()));
    assert!(matches!(&seen[1], EventKind::Stage { role, model, .. } if role == "reporter" && model == "test/model"));
    assert!(seen.iter().any(|kind| matches!(kind, EventKind::AgentText { role, text } if role == "reporter" && text == "Let me check a.txt.")));
    assert!(seen.iter().any(|kind| matches!(kind, EventKind::ToolCall { name, role: Some(role), .. } if name == "read_file" && role == "reporter")));
    assert!(seen.iter().any(|kind| matches!(kind, EventKind::Report { text, exchanges: 1, .. } if text.starts_with("# Report"))));
    assert!(!seen.iter().any(|kind| matches!(kind, EventKind::AssistantText { .. })), "a report is not an answer of the conversation");
    assert!(matches!(seen.last().unwrap(), EventKind::TurnEnded { reason: EndReason::Done, by_role, .. } if by_role.len() == 1 && by_role[0].role == "reporter" && by_role[0].usage.requests == 2));

    {
        let requests = provider.requests.lock().unwrap();
        // The reporter gets the record and the question, reads and cannot write.
        let Message::User { content, .. } = &requests[1].messages[1] else { panic!("no record") };
        assert!(content.contains("What does a.txt say?") && content.contains("It says one.") && content.contains("Why so short?"));
        let names: Vec<&str> = requests[1].tools.iter().map(|tool| tool.name).collect();
        assert!(names.contains(&"read_file") && !names.contains(&"edit_file") && !names.contains(&"run_command"));
    }

    // The conversation goes on as if no report had been made.
    client.request(RequestBody::Send { session: id.clone(), text: "And now?".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    let requests = provider.requests.lock().unwrap();
    let texts: Vec<String> = requests[3].messages.iter().map(|m| serde_json::to_string(m).unwrap()).collect();
    assert_eq!(texts.len(), 4, "system, question, answer, new question");
    assert!(!texts.iter().any(|text| text.contains("Report")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_wakes_the_session_when_its_command_succeeds_and_tells_who_was_elsewhere() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![
        call("watch", r#"{"reason":"The file ready appears; then say so.","every_seconds":1,"command":"test -f ready && echo here"}"#),
        say("I wait for the file."),
        say("The file is there."),
    ]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    // A screen that follows no session is told what happens in all of them.
    let (elsewhere, mut told) = Client::connect(&paths.socket).await.unwrap();
    assert_eq!(elsewhere.request(RequestBody::Notifications { after: None, follow: Some(true) }).await.unwrap()["notifications"], serde_json::json!([]));
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "tell me when it is ready".into(), go: None, attachments: vec![] }).await.unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Watching { watch } if watch.number == 1 && watch.every == 1 && watch.command.is_some())));
    assert_eq!(client.request(RequestBody::ListSessions).await.unwrap()["sessions"][0]["watching"], 1);
    // The command is run without any model, and fails: the session sleeps on.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let listed = client.request(RequestBody::WatchList).await.unwrap();
    assert_eq!(listed["watches"][0]["session"], id.as_str());
    assert!(listed["watches"][0]["looks"].as_u64().unwrap() >= 1);
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
    // A turn that ends on a wait is no news.
    assert!(told.try_recv().is_err());
    std::fs::write(project.path().join("ready"), "").unwrap();
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Woke { number: 1, output: Some(output), .. } if output.contains("here"))));
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "The file is there.")));
    {
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(requests[2].messages.last().unwrap(), Message::User { content, .. } if content.contains("Automatic wake-up") && content.contains("The file ready appears") && content.contains("now succeeds")));
    }
    assert_eq!(client.request(RequestBody::WatchList).await.unwrap()["watches"], serde_json::json!([]));
    let news = loop {
        match tokio::time::timeout(Duration::from_secs(5), told.recv()).await.unwrap().unwrap() {
            ServerMessage::Notification { notification } => break notification,
            _ => continue,
        }
    };
    assert_eq!((news.number, news.session.as_str(), news.what.as_str(), news.text.as_str()), (1, id.as_str(), "done", "The file is there."));
    // It is kept for a screen that connects later.
    let kept: Vec<Notification> = serde_json::from_value(client.request(RequestBody::Notifications { after: None, follow: None }).await.unwrap()["notifications"].clone()).unwrap();
    assert_eq!(kept, vec![news]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_watch_wakes_after_its_delay_and_another_is_given_up() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![
        call("watch", r#"{"reason":"Look again.","every_seconds":1}"#),
        say("Waiting."),
        call("watch", r#"{"reason":"Still nothing, look again.","every_seconds":3600}"#),
        say("Still waiting."),
    ]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "watch it".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    // One second later the session starts a turn by itself, and arms again.
    let seen = until_turn_end(&mut events).await;
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Woke { number: 1, output: None, .. })));
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::Watching { watch } if watch.number == 2)));
    assert!(matches!(seen.last().unwrap().1, EventKind::TurnEnded { reason: EndReason::Done, .. }));
    assert_eq!(client.request(RequestBody::WatchCancel { session: id.clone(), watch: 2 }).await.unwrap()["cancelled"], true);
    assert_eq!(client.request(RequestBody::WatchCancel { session: id.clone(), watch: 2 }).await.unwrap()["cancelled"], false);
    assert_eq!(client.request(RequestBody::WatchList).await.unwrap()["watches"], serde_json::json!([]));
}

#[test]
fn a_long_wait_is_looked_at_less_and_less_often() {
    use serge_code_core::session::paced;
    assert_eq!(paced(60, 10 * 60, true), 60);
    assert_eq!(paced(60, 45 * 60, true), 120);
    assert_eq!(paced(60, 2 * 3600, true), 300);
    assert_eq!(paced(60, 30 * 3600, true), 3600);
    assert_eq!(paced(60, 8 * 24 * 3600, true), 12 * 3600);
    // What was asked is never made shorter, and the slowing down can be turned off.
    assert_eq!(paced(86_400, 2 * 3600, true), 86_400);
    assert_eq!(paced(60, 8 * 24 * 3600, false), 60);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tests_a_command_counts_are_told_while_it_runs_and_kept_at_its_end() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let command = r#"{"command":"echo 'running 2 tests'; echo 'test a ... ok'; sleep 0.6; echo 'test b ... FAILED'; exit 101"}"#;
    let provider = Arc::new(Scripted::new(vec![call("run_command", command), say("One test fails.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "run the tests".into(), go: None, attachments: vec![] }).await.unwrap();
    let (mut progress, mut result) = (Vec::new(), None);
    loop {
        match tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap() {
            ServerMessage::Progress { session, tests, .. } => {
                assert_eq!(session, id);
                progress.push(tests);
            }
            ServerMessage::Event { event, .. } => match event.kind {
                EventKind::ToolResult { tests, ok, .. } => result = Some((ok, tests)),
                EventKind::TurnEnded { .. } => break,
                _ => {}
            },
            _ => {}
        }
    }
    // Seen on the way: one test out of two done, before the command ended.
    assert!(progress.iter().any(|tests| tests.done == 1 && tests.total == Some(2) && tests.failed == 0), "{progress:?}");
    let (ok, tests) = result.unwrap();
    let tests = tests.unwrap();
    assert!(!ok);
    assert_eq!((tests.done, tests.total, tests.failed, tests.failures), (2, Some(2), 1, vec!["b".to_string()]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tests_a_project_lists_run_without_a_model_and_are_told_to_it_afterwards() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join(".serge-code")).unwrap();
    std::fs::write(project.path().join(".serge-code/project.toml"), "[tests]\ncommands = [\"echo 'running 1 test'; echo 'test a ... ok'\", \"echo broken; exit 3\"]\n").unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("I see the second command fails.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    // Typed as a message, it is the command all the same.
    let reply = client.request(RequestBody::Send { session: id.clone(), text: "/test".into(), go: None, attachments: vec![] }).await.unwrap();
    assert_eq!(reply["started"], true);
    let seen = until_turn_end(&mut events).await;
    let checks: Vec<(bool, bool)> = seen.iter().filter_map(|(_, kind)| match kind { EventKind::Check { ok, tests, .. } => Some((*ok, tests.is_some())), _ => None }).collect();
    assert_eq!(checks, [(true, true), (false, false)]);
    assert!(seen.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "Tests: 1 of 2 commands failed.")));
    assert!(matches!(seen.last().unwrap().1, EventKind::TurnEnded { reason: EndReason::Done, cost_usd: Some(cost), .. } if cost == 0.0));
    // No model was called; the next message tells it what the tests showed.
    assert_eq!(provider.requests.lock().unwrap().len(), 0);
    client.request(RequestBody::Send { session: id.clone(), text: "what now?".into(), go: None, attachments: vec![] }).await.unwrap();
    until_turn_end(&mut events).await;
    let requests = provider.requests.lock().unwrap();
    assert!(matches!(requests[0].messages.last().unwrap(), Message::User { content, .. } if content.contains("ran the tests of the project with /test") && content.contains("→ passed (1 / 1)") && content.contains("→ FAILED") && content.contains("broken") && content.ends_with("what now?")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_that_lists_no_test_has_a_model_find_them() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![say("From now on /test runs cargo test.")]));
    start(&paths, config(project.path(), SendMode::Queue), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    assert_eq!(client.request(RequestBody::Test { session: id.clone() }).await.unwrap()["asked"], true);
    until_turn_end(&mut events).await;
    let requests = provider.requests.lock().unwrap();
    assert!(matches!(requests[0].messages.last().unwrap(), Message::User { content, .. } if content.contains("[tests]") && content.contains(".serge-code/project.toml")));
}
