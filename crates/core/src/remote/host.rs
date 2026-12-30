//! The host side: the port, pairing, the list of accepted devices.

use super::channel::{pump, recv_frame, seal, send_frame, HANDSHAKE};
use super::{fingerprint, format_token, load_devices, new_token, save_devices, token_psk, Device, Identity};
use super::{CONNECT_PATTERN, FRAME_CONNECT, FRAME_ERROR, FRAME_PAIR, PAIR_PATTERN, PROLOGUE};
use crate::journal::now_ms;
use crate::service::{Origin, Service};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

/// Wrong tries after which a pairing token is thrown away.
const MAX_FAILURES: u32 = 5;

#[derive(Default)]
pub struct RemoteState {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Set while the port is open; cancelling it closes the port.
    listener: Option<CancellationToken>,
    /// The one pairing token waiting for its device.
    pending: Option<Pending>,
    /// Connections of each connected device, by fingerprint.
    connected: HashMap<String, Vec<CancellationToken>>,
}

struct Pending {
    psk: [u8; 32],
    expires: Instant,
    name: Option<String>,
    failures: u32,
}

pub fn status(service: &Arc<Service>) -> Result<Value> {
    let shared = service.shared();
    let config = shared.config.read().unwrap().remote.clone();
    let identity = Identity::load_or_create(&shared.paths)?;
    let inner = service.remote.inner.lock().unwrap();
    let devices: Vec<Value> = load_devices(&shared.paths)
        .iter()
        .map(|device| {
            let print = device.fingerprint();
            json!({"name": device.name, "fingerprint": print, "paired_at": device.paired_at, "last_seen": device.last_seen,
                   "connections": inner.connected.get(&print).map(Vec::len).unwrap_or(0)})
        })
        .collect();
    Ok(json!({
        "open": inner.listener.is_some(),
        "port": config.port,
        "bind": config.bind,
        "max_devices": config.max_devices,
        "fingerprint": fingerprint(&identity.public),
        "pairing": inner.pending.as_ref().map(|p| p.expires > Instant::now()).unwrap_or(false),
        "devices": devices,
    }))
}

/// Opens the port. `persist` records it in the configuration, so that the
/// port opens again when the service restarts.
pub fn open(service: &Arc<Service>, persist: bool) -> Result<Value> {
    let shared = service.shared();
    let config = shared.config.read().unwrap().remote.clone();
    let mut inner = service.remote.inner.lock().unwrap();
    if inner.listener.is_none() {
        let address = format!("{}:{}", config.bind, config.port);
        let listener = std::net::TcpListener::bind(&address).with_context(|| format!("cannot listen on {address}"))?;
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let stop = CancellationToken::new();
        inner.listener = Some(stop.clone());
        let service = service.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        if let Ok((stream, peer)) = accepted {
                            let service = service.clone();
                            tokio::spawn(async move {
                                if let Err(error) = accept(service, stream).await {
                                    tracing::info!("remote connection from {peer} refused: {error:#}");
                                }
                            });
                        }
                    }
                    _ = stop.cancelled() => break,
                }
            }
        });
    }
    drop(inner);
    if persist {
        let mut config = shared.config.write().unwrap();
        if !config.remote.open {
            config.remote.open = true;
            config.save(&shared.paths)?;
        }
    }
    Ok(json!({"open": true, "port": config.port, "bind": config.bind}))
}

/// Closes the port and every remote connection, without touching the configuration.
pub fn close_listener(service: &Arc<Service>) -> Result<()> {
    let mut inner = service.remote.inner.lock().unwrap();
    if let Some(listener) = inner.listener.take() {
        listener.cancel();
    }
    inner.pending = None;
    for (_, connections) in inner.connected.drain() {
        for connection in connections {
            connection.cancel();
        }
    }
    Ok(())
}

pub fn close(service: &Arc<Service>) -> Result<Value> {
    close_listener(service)?;
    let shared = service.shared();
    let mut config = shared.config.write().unwrap();
    if config.remote.open {
        config.remote.open = false;
        config.save(&shared.paths)?;
    }
    Ok(json!({"open": false}))
}

/// Issues a pairing token: valid a few minutes, for one device, once. A new
/// token replaces the one that was waiting.
pub fn pair(service: &Arc<Service>, name: Option<String>) -> Result<Value> {
    open(service, true)?;
    let shared = service.shared();
    let config = shared.config.read().unwrap().remote.clone();
    let token = new_token()?;
    let identity = Identity::load_or_create(&shared.paths)?;
    service.remote.inner.lock().unwrap().pending = Some(Pending {
        psk: token_psk(&token),
        expires: Instant::now() + Duration::from_secs(config.token_minutes * 60),
        name,
        failures: 0,
    });
    Ok(json!({"token": format_token(&token), "minutes": config.token_minutes, "port": config.port, "fingerprint": fingerprint(&identity.public)}))
}

/// Forgets a device and closes its connections. It would have to be paired again.
pub fn revoke(service: &Arc<Service>, wanted: &str) -> Result<Value> {
    let shared = service.shared();
    let mut devices = load_devices(&shared.paths);
    let before = devices.len();
    let mut gone = Vec::new();
    devices.retain(|device| {
        let hit = device.name == wanted || device.fingerprint() == wanted;
        if hit {
            gone.push(device.fingerprint());
        }
        !hit
    });
    if devices.len() == before {
        bail!("unknown_device: {wanted}");
    }
    save_devices(&shared.paths, &devices)?;
    let mut inner = service.remote.inner.lock().unwrap();
    for print in &gone {
        for connection in inner.connected.remove(print).unwrap_or_default() {
            connection.cancel();
        }
    }
    Ok(json!({"revoked": gone}))
}

async fn refuse(ws: &mut WebSocketStream<TcpStream>, reason: &str) -> anyhow::Error {
    let _ = send_frame(ws, FRAME_ERROR, reason.as_bytes()).await;
    let _ = ws.close(None).await;
    anyhow!("{reason}")
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// One incoming connection: handshake, then the usual protocol, encrypted.
async fn accept(service: Arc<Service>, stream: TcpStream) -> Result<()> {
    let paths = service.shared().paths.clone();
    let mut ws = tokio::time::timeout(HANDSHAKE, tokio_tungstenite::accept_async(stream)).await.map_err(|_| anyhow!("no WebSocket handshake"))??;
    let identity = Identity::load_or_create(&paths)?;
    let (kind, first) = recv_frame(&mut ws).await?;
    let mut buffer = vec![0u8; 65_535];

    let (transport, print, name) = match kind {
        FRAME_PAIR => {
            let waiting = {
                let mut inner = service.remote.inner.lock().unwrap();
                if inner.pending.as_ref().map(|p| p.expires <= Instant::now()).unwrap_or(false) {
                    inner.pending = None;
                }
                inner.pending.as_ref().map(|p| (p.psk, p.name.clone()))
            };
            let Some((psk, hint)) = waiting else {
                return Err(refuse(&mut ws, "no_pairing_in_progress").await);
            };
            let mut handshake = snow::Builder::new(PAIR_PATTERN.parse()?).local_private_key(&identity.private)?.psk(3, &psk)?.prologue(PROLOGUE)?.build_responder()?;
            let exchange = async {
                handshake.read_message(&first, &mut buffer)?;
                let length = handshake.write_message(&[], &mut buffer)?;
                send_frame(&mut ws, FRAME_PAIR, &buffer[..length]).await?;
                let (kind, third) = recv_frame(&mut ws).await?;
                anyhow::ensure!(kind == FRAME_PAIR, "unexpected frame");
                // Only a device that holds the token can produce this message.
                let length = handshake.read_message(&third, &mut buffer)?;
                Ok::<Vec<u8>, anyhow::Error>(buffer[..length].to_vec())
            }
            .await;
            let payload = match exchange {
                Ok(payload) => payload,
                Err(_) => {
                    {
                        let mut inner = service.remote.inner.lock().unwrap();
                        if let Some(pending) = inner.pending.as_mut() {
                            pending.failures += 1;
                            if pending.failures >= MAX_FAILURES {
                                inner.pending = None;
                            }
                        }
                    }
                    return Err(refuse(&mut ws, "pairing_refused").await);
                }
            };
            let key = handshake.get_remote_static().context("no device key")?.to_vec();
            // The token has served: it cannot pair a second device.
            service.remote.inner.lock().unwrap().pending = None;
            let print = fingerprint(&key);
            let asked: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
            let name: String = asked["name"].as_str().map(str::to_string).or(hint).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("device-{}", &print[..4]));
            let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
            let mut devices = load_devices(&paths);
            devices.retain(|d| d.fingerprint() != print);
            devices.push(Device { name: name.clone(), public_key: b64(&key), paired_at: now_ms(), last_seen: now_ms() });
            save_devices(&paths, &devices)?;
            (handshake.into_transport_mode()?, print, name)
        }
        FRAME_CONNECT => {
            let mut handshake = snow::Builder::new(CONNECT_PATTERN.parse()?).local_private_key(&identity.private)?.prologue(PROLOGUE)?.build_responder()?;
            if handshake.read_message(&first, &mut buffer).is_err() {
                return Err(refuse(&mut ws, "bad_handshake").await);
            }
            let key = handshake.get_remote_static().context("no device key")?.to_vec();
            let print = fingerprint(&key);
            let mut devices = load_devices(&paths);
            let Some(device) = devices.iter_mut().find(|d| d.fingerprint() == print) else {
                return Err(refuse(&mut ws, "unknown_device").await);
            };
            device.last_seen = now_ms();
            let name = device.name.clone();
            save_devices(&paths, &devices)?;
            let length = handshake.write_message(&[], &mut buffer)?;
            send_frame(&mut ws, FRAME_CONNECT, &buffer[..length]).await?;
            (handshake.into_transport_mode()?, print, name)
        }
        _ => return Err(refuse(&mut ws, "bad_frame").await),
    };

    let cancel = CancellationToken::new();
    let full = {
        let max = service.shared().config.read().unwrap().remote.max_devices;
        let mut inner = service.remote.inner.lock().unwrap();
        let full = !inner.connected.contains_key(&print) && inner.connected.len() >= max;
        if !full {
            inner.connected.entry(print.clone()).or_default().push(cancel.clone());
        }
        full
    };
    if full {
        return Err(refuse(&mut ws, "too_many_devices").await);
    }
    // The first encrypted message tells the device it is in, and who it is here.
    let mut transport = transport;
    let welcome = json!({"type": "welcome", "version": crate::VERSION, "device": print, "name": name, "host": fingerprint(&identity.public)});
    for frame in seal(&mut transport, welcome.to_string().as_bytes())? {
        use futures_util::SinkExt;
        ws.send(tokio_tungstenite::tungstenite::Message::Binary(frame.into())).await?;
    }
    let (out, incoming) = pump(ws, transport, cancel.clone());
    service.clone().serve_peer(incoming, out, Origin::Remote { device: print.clone() }).await;
    cancel.cancel();
    let mut inner = service.remote.inner.lock().unwrap();
    if let Some(connections) = inner.connected.get_mut(&print) {
        connections.retain(|c| !c.is_cancelled());
        if connections.is_empty() {
            inner.connected.remove(&print);
        }
    }
    Ok(())
}
