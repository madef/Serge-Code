//! The service seen from its screens, with a provider that plays a script.

use serde_json::Value;
use serge_code_core::client::{Client, Events};
use serge_code_core::config::{Config, Paths, SendMode};
use serge_code_core::protocol::{EndReason, EventKind, RequestBody, ServerMessage, Usage};
use serge_code_core::provider::scripted::Scripted;
use serge_code_core::provider::{ChatResponse, Message, Providers, ToolCall};
use serge_code_core::service::{bind, Service};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn say(text: &str) -> ChatResponse {
    ChatResponse { content: text.into(), usage: Usage { input_tokens: 10, cached_tokens: 0, output_tokens: 2, requests: 1 }, ..ChatResponse::default() }
}

fn call(name: &str, arguments: &str) -> ChatResponse {
    ChatResponse {
        tool_calls: vec![ToolCall { id: "c1".into(), name: name.into(), arguments: arguments.into() }],
        usage: Usage { input_tokens: 5, cached_tokens: 0, output_tokens: 1, requests: 1 },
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
    let sent = first.request(RequestBody::Send { session: id.clone(), text: "first part".into(), go: None }).await.unwrap();
    assert_eq!(sent["started"], false);
    first.request(RequestBody::Send { session: id.clone(), text: "second part".into(), go: None }).await.unwrap();
    first.request(RequestBody::Send { session: id.clone(), text: "a mistake".into(), go: None }).await.unwrap();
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
    assert!(seen_first.iter().any(|(_, kind)| matches!(kind, EventKind::TurnStarted { messages, .. } if messages == &vec![1, 2])));

    assert_eq!(std::fs::read_to_string(project.path().join("out.txt")).unwrap(), "made\n");
    {
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(&requests[0].messages[1], Message::User { content } if content == "first part\n\nsecond part"));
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
    third.request(RequestBody::Send { session: id.clone(), text: "and now?".into(), go: None }).await.unwrap();
    let seen_third = until_turn_end(&mut third_events).await;
    assert_eq!(seen_third[0].0, last + 1, "only what is new is sent to a screen that knows the rest");
    // The model gets the whole earlier conversation back.
    assert_eq!(again.requests.lock().unwrap()[0].messages.len(), 6);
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
async fn a_message_sent_during_the_work_starts_when_it_ends() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let provider = Arc::new(Scripted::new(vec![call("run_command", "{\"command\":\"sleep 0.5\"}"), say("One."), say("Two.")]));
    start(&paths, config(project.path(), SendMode::Direct), provider.clone()).await;
    let (client, mut events) = Client::connect(&paths.socket).await.unwrap();
    let id = session_id(&client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap());
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id.clone(), text: "one".into(), go: None }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.request(RequestBody::Send { session: id.clone(), text: "two".into(), go: None }).await.unwrap();
    until_turn_end(&mut events).await;
    let second = until_turn_end(&mut events).await;
    assert!(second.iter().any(|(_, kind)| matches!(kind, EventKind::AssistantText { text } if text == "Two.")));
    assert_eq!(provider.requests.lock().unwrap().len(), 3);
}
