//! Remote access seen from both ends: a host service and devices that pair
//! with it and connect to it, over real sockets.

use serde_json::Value;
use serge_code_core::client::{Client, Events};
use serge_code_core::config::{Config, Paths};
use serge_code_core::protocol::{EventKind, RequestBody, ServerMessage, Usage};
use serge_code_core::provider::scripted::Scripted;
use serge_code_core::provider::{ChatResponse, Providers};
use serge_code_core::remote::client::connect;
use serge_code_core::service::{bind, Service};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Host {
    _home: tempfile::TempDir,
    project: tempfile::TempDir,
    local: Client,
    port: u16,
}

async fn host(answers: Vec<&str>, max_devices: usize) -> Host {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let mut config = Config::default();
    config.roles.lead.model = "test/model".into();
    config.chain.team = false;
    config.remote.port = free_port();
    config.remote.max_devices = max_devices;
    config.authorize(&project.path().canonicalize().unwrap());
    let port = config.remote.port;
    let answers = answers
        .into_iter()
        .map(|text| ChatResponse { content: text.into(), usage: Usage { input_tokens: 1, cached_tokens: 0, output_tokens: 1, requests: 1, ..Usage::default() }, ..ChatResponse::default() })
        .collect();
    let service = Service::new(paths.clone(), config, Providers::single("test", Arc::new(Scripted::new(answers)))).unwrap();
    tokio::spawn(service.serve(bind(&paths).unwrap()));
    let (local, _events) = Client::connect(&paths.socket).await.unwrap();
    Host { _home: home, project, local, port }
}

async fn token(host: &Host) -> String {
    host.local.request(RequestBody::RemotePair { name: None }).await.unwrap()["token"].as_str().unwrap().to_string()
}

async fn until_turn_end(events: &mut Events) -> Vec<EventKind> {
    let mut seen = Vec::new();
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("the turn should end").expect("connection open");
        if let ServerMessage::Event { event, .. } = message {
            let ended = matches!(event.kind, EventKind::TurnEnded { .. });
            seen.push(event.kind);
            if ended {
                return seen;
            }
        }
    }
}

async fn ask(client: &Client, events: &mut Events, project: &std::path::Path, text: &str) -> Vec<EventKind> {
    let reply = client.request(RequestBody::NewSession { cwd: project.to_path_buf(), mode: None }).await.unwrap();
    let id = reply["session"]["id"].as_str().unwrap().to_string();
    client.request(RequestBody::Attach { session: id.clone(), after_seq: 0 }).await.unwrap();
    client.request(RequestBody::Send { session: id, text: text.into(), go: Some(true), attachments: vec![] }).await.unwrap();
    until_turn_end(events).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_pairs_once_then_reconnects_with_its_key() {
    let host = host(vec!["First answer.", "Second answer."], 3).await;
    let address = format!("127.0.0.1:{}", host.port);
    let device_home = tempfile::tempdir().unwrap();
    let device = Paths::under(device_home.path());

    // Without a token an unknown host is refused before anything is sent.
    assert!(connect(&device, &address, None, "laptop").await.err().unwrap().to_string().starts_with("pairing_needed"));

    let shown = token(&host).await;
    let mut first = connect(&device, &address, Some(&shown), "laptop").await.unwrap();
    assert!(first.paired);
    let seen = ask(&first.client, &mut first.events, host.project.path(), "hello over the wire").await;
    assert!(seen.iter().any(|k| matches!(k, EventKind::AssistantText { text } if text == "First answer.")));

    // The host now knows the device, by the name it gave.
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    assert_eq!(status["devices"][0]["name"], "laptop");
    assert_eq!(status["devices"][0]["connections"], 1);
    assert_eq!(status["pairing"], false, "the token has served");
    assert_eq!(status["fingerprint"].as_str().unwrap(), first.host);

    // Later connections need no token: the keys exchanged at pairing are enough.
    first.closed.cancel();
    let mut again = connect(&device, &address, None, "laptop").await.unwrap();
    assert!(!again.paired);
    let seen = ask(&again.client, &mut again.events, host.project.path(), "hello again").await;
    assert!(seen.iter().any(|k| matches!(k, EventKind::AssistantText { text } if text == "Second answer.")));

    // A provider and its key can be added from a paired device: the key travels encrypted.
    let added = again.client.request(RequestBody::ProviderAdd { name: "local".into(), kind: "ollama".into(), key: None, base_url: Some("http://127.0.0.1:9/v1".into()) }).await.unwrap();
    assert!(added["models"].as_array().unwrap().is_empty());
    let listed = again.client.request(RequestBody::ProviderList).await.unwrap();
    assert!(listed["providers"].as_array().unwrap().iter().any(|p| p["name"] == "local"));
    again.client.request(RequestBody::ProviderRemove { name: "local".into() }).await.unwrap();

    // A remote screen cannot stop the service or manage remote access.
    let refused = again.client.request(RequestBody::Shutdown).await.unwrap_err();
    assert_eq!(refused.to_string(), "not_allowed_remotely");
    assert!(again.client.request(RequestBody::RemotePair { name: None }).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_pairs_one_device_only_and_a_wrong_one_none() {
    let host = host(vec![], 3).await;
    let address = format!("127.0.0.1:{}", host.port);
    let (home_a, home_b, home_c) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());

    let wrong = serge_code_core::remote::format_token(&serge_code_core::remote::new_token().unwrap());
    let shown = token(&host).await;
    let refused = connect(&Paths::under(home_c.path()), &address, Some(&wrong), "intruder").await.err().unwrap();
    assert_eq!(refused.to_string(), "pairing_refused");

    let _first = connect(&Paths::under(home_a.path()), &address, Some(&shown), "first").await.unwrap();
    let second = connect(&Paths::under(home_b.path()), &address, Some(&shown), "second").await.err().unwrap();
    assert_eq!(second.to_string(), "no_pairing_in_progress");
    let devices = host.local.request(RequestBody::RemoteStatus).await.unwrap()["devices"].as_array().unwrap().len();
    assert_eq!(devices, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_device_is_dropped_and_cannot_come_back() {
    let host = host(vec![], 3).await;
    let address = format!("127.0.0.1:{}", host.port);
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&host).await;
    let mut connected = connect(&device, &address, Some(&shown), "phone").await.unwrap();
    connected.client.request(RequestBody::Status).await.unwrap();

    host.local.request(RequestBody::RemoteRevoke { device: "phone".into() }).await.unwrap();
    // The open connection is closed by the host…
    let closed = tokio::time::timeout(Duration::from_secs(5), connected.events.recv()).await.expect("the connection should close");
    assert!(closed.is_none());
    // …and the key no longer opens the door.
    let refused = connect(&device, &address, None, "phone").await.err().unwrap();
    assert_eq!(refused.to_string(), "unknown_device");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_number_of_connected_devices_is_limited_not_the_tabs_of_one_device() {
    let host = host(vec![], 1).await;
    let address = format!("127.0.0.1:{}", host.port);
    let (home_a, home_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (Paths::under(home_a.path()), Paths::under(home_b.path()));
    let shown = token(&host).await;
    let _one = connect(&a, &address, Some(&shown), "a").await.unwrap();
    // The same device opens a second connection: allowed.
    let two = connect(&a, &address, None, "a").await.unwrap();
    two.client.request(RequestBody::Status).await.unwrap();
    // Another device is one too many.
    let shown = token(&host).await;
    let refused = connect(&b, &address, Some(&shown), "b").await.err().unwrap();
    assert_eq!(refused.to_string(), "too_many_devices");
    // The refusal recorded nothing and spent nothing: once there is room, the same token serves.
    assert_eq!(host.local.request(RequestBody::RemoteStatus).await.unwrap()["devices"].as_array().unwrap().len(), 1);
    drop(_one);
    drop(two);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let late = connect(&b, &address, Some(&shown), "b").await.unwrap();
    late.client.request(RequestBody::Status).await.unwrap();
}

/// Forwards one TCP connection and keeps a copy of every byte, as a tunnel
/// or a proxy in the middle could.
async fn eavesdrop(target: u16) -> (u16, Arc<Mutex<Vec<u8>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let copy = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut inbound, _)) = listener.accept().await {
            let copy = copy.clone();
            tokio::spawn(async move {
                let mut outbound = tokio::net::TcpStream::connect(("127.0.0.1", target)).await.unwrap();
                let (mut ri, mut wi) = inbound.split();
                let (mut ro, mut wo) = outbound.split();
                let (mut a, mut b) = ([0u8; 4096], [0u8; 4096]);
                loop {
                    tokio::select! {
                        n = ri.read(&mut a) => match n { Ok(n) if n > 0 => { copy.lock().unwrap().extend_from_slice(&a[..n]); if wo.write_all(&a[..n]).await.is_err() { break } } _ => break },
                        n = ro.read(&mut b) => match n { Ok(n) if n > 0 => { copy.lock().unwrap().extend_from_slice(&b[..n]); if wi.write_all(&b[..n]).await.is_err() { break } } _ => break },
                    }
                }
            });
        }
    });
    (port, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn what_travels_in_between_shows_nothing_of_the_conversation() {
    let host = host(vec!["The answer mentions zanzibar-7731."], 3).await;
    let (port, seen) = eavesdrop(host.port).await;
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&host).await;
    let mut connected = connect(&device, &format!("127.0.0.1:{port}"), Some(&shown), "watched").await.unwrap();
    let events = ask(&connected.client, &mut connected.events, host.project.path(), "my secret is quetzal-4419").await;
    assert!(events.iter().any(|k| matches!(k, EventKind::AssistantText { text } if text.contains("zanzibar-7731"))));

    let traffic = seen.lock().unwrap().clone();
    assert!(traffic.len() > 500, "the eavesdropper saw the exchange");
    let text = String::from_utf8_lossy(&traffic);
    for secret in ["quetzal-4419", "zanzibar-7731", "new_session", "assistant_text", "watched"] {
        assert!(!text.contains(secret), "{secret} travelled in clear");
    }
    let project = host.project.path().to_string_lossy().to_string();
    assert!(!text.contains(&project), "the project path travelled in clear");
    // The token itself never travels either.
    assert!(!text.contains(&shown.replace('-', "")));
    let _: Value = connected.client.request(RequestBody::Status).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_impostor_host_is_detected_by_its_key() {
    let real = host(vec![], 3).await;
    let fake = host(vec![], 3).await;
    fake.local.request(RequestBody::RemoteOpen { bind: None, port: None, address: None }).await.unwrap();
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&real).await;
    connect(&device, &format!("127.0.0.1:{}", real.port), Some(&shown), "laptop").await.unwrap();
    // Someone answers at the same address with another key: the device stops.
    let mut hosts = serge_code_core::remote::load_hosts(&device).unwrap();
    hosts[0].url = format!("ws://127.0.0.1:{}", fake.port);
    serge_code_core::remote::save_hosts(&device, &hosts).unwrap();
    let refused = connect(&device, &format!("127.0.0.1:{}", fake.port), None, "laptop").await.err().unwrap();
    assert!(refused.to_string().contains("bad_handshake") || refused.to_string().contains("key does not match"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_finds_its_session_again_after_the_host_restarts() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let mut config = Config::default();
    config.roles.lead.model = "test/model".into();
    config.chain.team = false;
    config.remote.port = free_port();
    config.authorize(&project.path().canonicalize().unwrap());
    config.save(&paths).unwrap();
    let address = format!("127.0.0.1:{}", config.remote.port);
    let say = |text: &str| ChatResponse { content: text.into(), usage: Usage { input_tokens: 1, cached_tokens: 0, output_tokens: 1, requests: 1, ..Usage::default() }, ..ChatResponse::default() };

    let first = Service::new(paths.clone(), Config::load(&paths).unwrap(), Providers::single("test", Arc::new(Scripted::new(vec![say("Before.")])))).unwrap();
    tokio::spawn(first.clone().serve(bind(&paths).unwrap()));
    let (local, _events) = Client::connect(&paths.socket).await.unwrap();
    let shown = local.request(RequestBody::RemotePair { name: None }).await.unwrap()["token"].as_str().unwrap().to_string();

    let device_home = tempfile::tempdir().unwrap();
    let device = Paths::under(device_home.path());
    let mut connected = connect(&device, &address, Some(&shown), "laptop").await.unwrap();
    let reply = connected.client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap();
    let session = reply["session"]["id"].as_str().unwrap().to_string();
    connected.client.request(RequestBody::Attach { session: session.clone(), after_seq: 0 }).await.unwrap();
    connected.client.request(RequestBody::Send { session: session.clone(), text: "one".into(), go: Some(true), attachments: vec![] }).await.unwrap();
    let seen = until_turn_end(&mut connected.events).await;
    let last_seq = seen.len() as u64;

    // The host stops: the device's connection closes.
    first.shutdown.cancel();
    let closed = tokio::time::timeout(Duration::from_secs(5), async { while connected.events.recv().await.is_some() {} }).await;
    assert!(closed.is_ok(), "the device should see the connection close");
    tokio::time::sleep(Duration::from_millis(200)).await;

    // It starts again from what is on disk: the port reopens by itself, the
    // device is still known, the session is still there.
    let second = Service::new(paths.clone(), Config::load(&paths).unwrap(), Providers::single("test", Arc::new(Scripted::new(vec![say("After.")])))).unwrap();
    tokio::spawn(second.serve(bind(&paths).unwrap()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut back = connect(&device, &address, None, "laptop").await.unwrap();
    assert!(!back.paired);
    back.client.request(RequestBody::Attach { session: session.clone(), after_seq: last_seq }).await.unwrap();
    back.client.request(RequestBody::Send { session, text: "two".into(), go: Some(true), attachments: vec![] }).await.unwrap();
    let more = until_turn_end(&mut back.events).await;
    assert!(more.iter().any(|k| matches!(k, EventKind::AssistantText { text } if text == "After.")));
    assert!(!more.iter().any(|k| matches!(k, EventKind::AssistantText { text } if text == "Before.")), "nothing already seen is sent again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_file_joined_to_a_message_crosses_the_encrypted_channel() {
    use serge_code_core::protocol::Upload;
    use serge_code_core::provider::Message;
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let paths = Paths::under(home.path());
    let mut config = Config::default();
    config.roles.lead.model = "test/model".into();
    config.chain.team = false;
    config.remote.port = free_port();
    config.authorize(&project.path().canonicalize().unwrap());
    let address = format!("127.0.0.1:{}", config.remote.port);
    let answer = ChatResponse { content: "Got it.".into(), usage: Usage { input_tokens: 1, output_tokens: 1, requests: 1, ..Usage::default() }, ..ChatResponse::default() };
    let provider = Arc::new(Scripted::new(vec![answer]));
    let service = Service::new(paths.clone(), config, Providers::single("test", provider.clone())).unwrap();
    tokio::spawn(service.serve(bind(&paths).unwrap()));
    let (local, _events) = Client::connect(&paths.socket).await.unwrap();
    let shown = local.request(RequestBody::RemotePair { name: None }).await.unwrap()["token"].as_str().unwrap().to_string();

    let device_home = tempfile::tempdir().unwrap();
    let mut connected = connect(&Paths::under(device_home.path()), &address, Some(&shown), "phone").await.unwrap();
    let reply = connected.client.request(RequestBody::NewSession { cwd: project.path().to_path_buf(), mode: None }).await.unwrap();
    let session = reply["session"]["id"].as_str().unwrap().to_string();
    connected.client.request(RequestBody::Attach { session: session.clone(), after_seq: 0 }).await.unwrap();
    // 300 000 bytes: several encrypted frames.
    use base64::Engine;
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let photo = Upload { name: "photo.jpg".into(), media_type: Some("image/jpeg".into()), data: base64::engine::general_purpose::STANDARD.encode(&bytes) };
    connected.client.request(RequestBody::Send { session, text: "what is on this photo?".into(), go: Some(true), attachments: vec![photo] }).await.unwrap();
    until_turn_end(&mut connected.events).await;
    let requests = provider.requests.lock().unwrap();
    let Message::User { attachments, .. } = &requests[0].messages[1] else { panic!("no user message") };
    assert_eq!(attachments[0].media_type, "image/jpeg");
    assert_eq!(std::fs::read(&attachments[0].path).unwrap(), bytes, "the file arrived whole on the host");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_port_moves_without_dropping_anyone_and_comes_back_when_it_cannot() {
    let host = host(vec![], 3).await;
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&host).await;
    let connected = connect(&device, &format!("127.0.0.1:{}", host.port), Some(&shown), "laptop").await.unwrap();

    // By default only this machine reaches the port, and pairing says so.
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    assert_eq!(status["local_only"], true);

    let moved = free_port();
    let reply = host.local.request(RequestBody::RemoteOpen { bind: None, port: Some(moved), address: Some("wss://code.example.org".into()) }).await.unwrap();
    assert_eq!(reply["port"], moved);
    assert_eq!(reply["local_only"], false);
    assert_eq!(reply["addresses"][0], "wss://code.example.org");
    // The device that was connected still is.
    let _: Value = connected.client.request(RequestBody::Status).await.unwrap();
    // The former port is closed. A device remembers a host by its address:
    // at the new one it pairs again, then comes back with its key.
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", host.port)).await.is_err());
    let shown = token(&host).await;
    let again = connect(&device, &format!("127.0.0.1:{moved}"), Some(&shown), "laptop").await.unwrap();
    let _: Value = again.client.request(RequestBody::Status).await.unwrap();

    // An address that cannot be listened on is refused and changes nothing.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let refused = host.local.request(RequestBody::RemoteOpen { bind: None, port: Some(taken.local_addr().unwrap().port()), address: None }).await;
    assert!(refused.is_err());
    let refused = host.local.request(RequestBody::RemoteOpen { bind: Some("not an address".into()), port: None, address: None }).await;
    assert!(refused.is_err());
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    assert_eq!(status["open"], true);
    assert_eq!(status["bind"], "127.0.0.1");
    assert_eq!(status["port"], moved);
    let third = connect(&device, &format!("127.0.0.1:{moved}"), None, "laptop").await.unwrap();
    let _: Value = third.client.request(RequestBody::Status).await.unwrap();

    // The pairing reply carries what the user must type on the device.
    let pairing = host.local.request(RequestBody::RemotePair { name: None }).await.unwrap();
    assert_eq!(pairing["addresses"][0], "wss://code.example.org");
    // An empty address forgets the public one.
    let reply = host.local.request(RequestBody::RemoteOpen { bind: None, port: None, address: Some(String::new()) }).await.unwrap();
    assert_eq!(reply["local_only"], true);
}

// What follows plays the part of someone who is not a well-behaved device.

type Raw = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn raw(port: u16) -> Raw {
    tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await.unwrap().0
}

async fn raw_send(ws: &mut Raw, kind: u8, body: &[u8]) {
    use futures_util::SinkExt;
    let mut frame = vec![kind];
    frame.extend_from_slice(body);
    ws.send(tokio_tungstenite::tungstenite::Message::Binary(frame.into())).await.unwrap();
}

/// The next binary frame, or None once the host has closed.
async fn raw_next(ws: &mut Raw, within: Duration) -> Option<Vec<u8>> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let end = tokio::time::Instant::now() + within;
    loop {
        match tokio::time::timeout_at(end, ws.next()).await.expect("the host should answer or close") {
            Some(Ok(Message::Binary(data))) => return Some(data.to_vec()),
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
            Some(Ok(_)) => continue,
        }
    }
}

fn pairing(token: &str) -> snow::HandshakeState {
    use serge_code_core::remote::{parse_token, token_psk, PAIR_PATTERN, PROLOGUE};
    let builder = snow::Builder::new(PAIR_PATTERN.parse().unwrap());
    let keys = builder.generate_keypair().unwrap();
    let psk = token_psk(&parse_token(token).unwrap());
    snow::Builder::new(PAIR_PATTERN.parse().unwrap()).local_private_key(&keys.private).unwrap().psk(3, &psk).unwrap().prologue(PROLOGUE).unwrap().build_initiator().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handshake_kept_waiting_cannot_use_a_token_that_has_served() {
    let host = host(vec![], 3).await;
    let shown = token(&host).await;
    let mut buffer = vec![0u8; 65_535];

    // Someone starts a pairing and stops half-way: the first message needs no token.
    let mut parked = raw(host.port).await;
    let mut noise = pairing(&shown);
    let length = noise.write_message(&[], &mut buffer).unwrap();
    raw_send(&mut parked, 0x01, &buffer[..length]).await;
    let second = raw_next(&mut parked, Duration::from_secs(5)).await.expect("message 2");
    assert_eq!(second[0], 0x01);
    let mut ignored = vec![0u8; 65_535];
    noise.read_message(&second[1..], &mut ignored).unwrap();

    // The device the token was meant for pairs.
    let home = tempfile::tempdir().unwrap();
    let rightful = connect(&Paths::under(home.path()), &format!("127.0.0.1:{}", host.port), Some(&shown), "phone").await.unwrap();
    rightful.client.request(RequestBody::Status).await.unwrap();

    // The parked handshake now finishes with the very same token: too late.
    let length = noise.write_message(br#"{"name":"late"}"#, &mut buffer).unwrap();
    raw_send(&mut parked, 0x01, &buffer[..length]).await;
    let answer = raw_next(&mut parked, Duration::from_secs(5)).await.expect("a refusal");
    assert_eq!(answer[0], 0x7f);
    assert_eq!(&answer[1..], b"pairing_refused");
    let devices = host.local.request(RequestBody::RemoteStatus).await.unwrap()["devices"].as_array().unwrap().len();
    assert_eq!(devices, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_remote_access_ends_the_handshakes_under_way() {
    let host = host(vec![], 3).await;
    let shown = token(&host).await;
    let mut buffer = vec![0u8; 65_535];
    let mut parked = raw(host.port).await;
    let mut noise = pairing(&shown);
    let length = noise.write_message(&[], &mut buffer).unwrap();
    raw_send(&mut parked, 0x01, &buffer[..length]).await;
    raw_next(&mut parked, Duration::from_secs(5)).await.expect("message 2");

    host.local.request(RequestBody::RemoteClose).await.unwrap();
    assert!(raw_next(&mut parked, Duration::from_secs(5)).await.is_none(), "the parked connection should be closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_holds_the_port_without_a_key() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let host = host(vec![], 3).await;
    host.local.request(RequestBody::RemoteOpen { bind: None, port: None, address: None }).await.unwrap();

    // A web page is told no before anything else.
    let mut browser = tokio::net::TcpStream::connect(("127.0.0.1", host.port)).await.unwrap();
    let request = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://example.org\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n", host.port);
    browser.write_all(request.as_bytes()).await.unwrap();
    let mut answer = vec![0u8; 64];
    let read = browser.read(&mut answer).await.unwrap();
    assert!(String::from_utf8_lossy(&answer[..read]).starts_with("HTTP/1.1 403"), "{}", String::from_utf8_lossy(&answer[..read]));

    // A message larger than any frame of the protocol closes the connection.
    let mut greedy = raw(host.port).await;
    let _ = greedy.send(Message::Binary(vec![0x01; 300_000].into())).await;
    assert!(raw_next(&mut greedy, Duration::from_secs(5)).await.is_none());

    // Pings do not buy time: the handshake has one limit for all of it.
    let mut idle = raw(host.port).await;
    let started = tokio::time::Instant::now();
    let closed = loop {
        if idle.send(Message::Ping(Vec::new().into())).await.is_err() {
            break true;
        }
        match tokio::time::timeout(Duration::from_secs(2), futures_util::StreamExt::next(&mut idle)).await {
            Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => break true,
            _ => {}
        }
        if started.elapsed() > Duration::from_secs(40) {
            break false;
        }
    };
    assert!(closed, "a connection that only pings should be closed");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_first_message_proves_nothing() {
    let host = host(vec![], 3).await;
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&host).await;
    drop(connect(&device, &format!("127.0.0.1:{}", host.port), Some(&shown), "phone").await.unwrap());

    // What someone in between could have recorded: the first message of a
    // reconnection, which the device's key wrote. They can send it again, not continue.
    let identity = serge_code_core::remote::Identity::load_or_create(&device).unwrap();
    let host_key = {
        use base64::Engine;
        let hosts = serge_code_core::remote::load_hosts(&device).unwrap();
        base64::engine::general_purpose::STANDARD.decode(&hosts[0].public_key).unwrap()
    };
    let mut noise = snow::Builder::new(serge_code_core::remote::CONNECT_PATTERN.parse().unwrap())
        .local_private_key(&identity.private).unwrap().remote_public_key(&host_key).unwrap().prologue(serge_code_core::remote::PROLOGUE).unwrap().build_initiator().unwrap();
    let mut buffer = vec![0u8; 65_535];
    let length = noise.write_message(&[], &mut buffer).unwrap();
    let recorded = buffer[..length].to_vec();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = host.local.request(RequestBody::RemoteStatus).await.unwrap()["devices"][0]["last_seen"].as_u64().unwrap();

    let mut replay = raw(host.port).await;
    raw_send(&mut replay, 0x02, &recorded).await;
    assert_eq!(raw_next(&mut replay, Duration::from_secs(5)).await.expect("message 2")[0], 0x02);
    // It gets a welcome it cannot read, says nothing that decrypts, and is closed.
    let started = tokio::time::Instant::now();
    while raw_next(&mut replay, Duration::from_secs(30)).await.is_some() {}
    assert!(started.elapsed() < Duration::from_secs(28));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    // The replay did not count as a visit, and holds no place.
    assert_eq!(status["devices"][0]["last_seen"].as_u64().unwrap(), before);
    assert_eq!(status["devices"][0]["connections"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn names_are_the_hosts_to_give_and_never_shared() {
    let host = host(vec![], 3).await;
    let address = format!("127.0.0.1:{}", host.port);
    let (home_a, home_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // The name given on the host wins over the one the device asks for.
    let shown = host.local.request(RequestBody::RemotePair { name: Some("phone".into()) }).await.unwrap()["token"].as_str().unwrap().to_string();
    let _a = connect(&Paths::under(home_a.path()), &address, Some(&shown), "whatever").await.unwrap();
    // A second device asking for a name already borne gets one of its own.
    let shown = token(&host).await;
    let _b = connect(&Paths::under(home_b.path()), &address, Some(&shown), "phone").await.unwrap();
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    let names: Vec<&str> = status["devices"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["phone", "phone-2"]);
    // Revoking one by name leaves the other.
    host.local.request(RequestBody::RemoteRevoke { device: "phone".into() }).await.unwrap();
    let status = host.local.request(RequestBody::RemoteStatus).await.unwrap();
    assert_eq!(status["devices"].as_array().unwrap().len(), 1);
    assert_eq!(status["devices"][0]["name"], "phone-2");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_devices_that_cannot_be_read_is_never_replaced_by_an_empty_one() {
    let host = host(vec![], 3).await;
    let home = tempfile::tempdir().unwrap();
    let device = Paths::under(home.path());
    let shown = token(&host).await;
    drop(connect(&device, &format!("127.0.0.1:{}", host.port), Some(&shown), "phone").await.unwrap());
    let file = host._home.path().join("config/remote/devices.toml");
    let good = std::fs::read_to_string(&file).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::write(&file, "devices = [[[ not toml").unwrap();
    // Pairing another device must fail rather than write a list of one.
    let other = tempfile::tempdir().unwrap();
    let shown = token(&host).await;
    assert!(connect(&Paths::under(other.path()), &format!("127.0.0.1:{}", host.port), Some(&shown), "tablet").await.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "devices = [[[ not toml");
    std::fs::write(&file, good).unwrap();
    connect(&device, &format!("127.0.0.1:{}", host.port), None, "phone").await.unwrap().client.request(RequestBody::Status).await.unwrap();
}
