//! The host side: the port, pairing, the list of accepted devices.

use super::channel::{limits, pump, recv_frame, seal, send_frame, HANDSHAKE};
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

/// Connections that may be in their handshake at the same time. Beyond, new
/// ones are closed at once: nobody without a key gets to hold more than this.
const HANDSHAKES: usize = 32;

pub struct RemoteState {
    inner: Mutex<Inner>,
    /// One change of the listening address at a time.
    moving: tokio::sync::Mutex<()>,
    handshakes: Arc<tokio::sync::Semaphore>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self { inner: Mutex::default(), moving: tokio::sync::Mutex::default(), handshakes: Arc::new(tokio::sync::Semaphore::new(HANDSHAKES)) }
    }
}

/// What `remote open` may change before opening.
#[derive(Default)]
pub struct Listen {
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub address: Option<String>,
}

/// The port while it is open: cancelling the token closes it, and the task
/// ends once the socket is released.
struct Listener {
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct Inner {
    /// Set while the port is open.
    listener: Option<Listener>,
    /// Set while remote access is open, and kept when the port moves.
    /// Cancelling it ends the handshakes in progress.
    access: Option<CancellationToken>,
    /// The one pairing token waiting for its device.
    pending: Option<Pending>,
    /// Connections of each connected device, by fingerprint.
    connected: HashMap<String, Vec<CancellationToken>>,
}

struct Pending {
    psk: [u8; 32],
    expires: Instant,
    name: Option<String>,
}

pub fn status(service: &Arc<Service>) -> Result<Value> {
    let shared = service.shared();
    let config = shared.config.read().unwrap().remote.clone();
    let identity = Identity::load_or_create(&shared.paths)?;
    // The list is read and changed under this lock only.
    let inner = service.remote.inner.lock().unwrap();
    let devices: Vec<Value> = load_devices(&shared.paths)?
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
        "addresses": addresses(&config),
        "local_only": local_only(&config),
        "max_devices": config.max_devices,
        "fingerprint": fingerprint(&identity.public),
        "pairing": inner.pending.as_ref().map(|p| p.expires > Instant::now()).unwrap_or(false),
        "devices": devices,
    }))
}

/// Opens the port, at another address when `listen` says so. `persist`
/// records the result in the configuration, so that the port opens again, at
/// the same place, when the service restarts. Moving the port leaves the
/// connected devices connected.
pub async fn open(service: &Arc<Service>, persist: bool, listen: Listen) -> Result<Value> {
    let _one_at_a_time = service.remote.moving.lock().await;
    let shared = service.shared();
    let current = shared.config.read().unwrap().remote.clone();
    let mut wanted = current.clone();
    if let Some(bind) = listen.bind {
        wanted.bind = bind.trim().to_string();
    }
    if let Some(port) = listen.port {
        wanted.port = port;
    }
    if let Some(address) = listen.address {
        let address = address.trim().to_string();
        wanted.address = (!address.is_empty()).then_some(address);
    }
    let moved = wanted.bind != current.bind || wanted.port != current.port;
    // The former socket is released first: the new address may overlap it.
    let former = if moved { service.remote.inner.lock().unwrap().listener.take() } else { None };
    let was_open = former.is_some();
    if let Some(former) = former {
        former.stop.cancel();
        let _ = former.task.await;
    }
    if service.remote.inner.lock().unwrap().listener.is_none() {
        match listen_on(service, &wanted) {
            Ok(listener) => service.remote.inner.lock().unwrap().listener = Some(listener),
            Err(error) => {
                // The address that worked comes back when the new one cannot be used.
                if was_open {
                    if let Ok(listener) = listen_on(service, &current) {
                        service.remote.inner.lock().unwrap().listener = Some(listener);
                    }
                }
                return Err(error);
            }
        }
    }
    if persist {
        let mut config = shared.config.write().unwrap();
        let changed = moved || wanted.address != current.address || !config.remote.open;
        if changed {
            config.remote.bind = wanted.bind.clone();
            config.remote.port = wanted.port;
            config.remote.address = wanted.address.clone();
            config.remote.open = true;
            config.save(&shared.paths)?;
        }
    }
    Ok(json!({"open": true, "port": wanted.port, "bind": wanted.bind, "addresses": addresses(&wanted), "local_only": local_only(&wanted)}))
}

fn listen_on(service: &Arc<Service>, remote: &crate::config::Remote) -> Result<Listener> {
    let ip: std::net::IpAddr = remote.bind.parse().with_context(|| format!("not an IP address to listen on: {}", remote.bind))?;
    let address = std::net::SocketAddr::new(ip, remote.port);
    let listener = std::net::TcpListener::bind(address).with_context(|| format!("cannot listen on {address}"))?;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    let access = service.remote.inner.lock().unwrap().access.get_or_insert_with(CancellationToken::new).clone();
    let service = service.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, peer)) => {
                        // No room for one more handshake: the connection is dropped here.
                        let Ok(room) = service.remote.handshakes.clone().try_acquire_owned() else { continue };
                        let (service, access) = (service.clone(), access.clone());
                        tokio::spawn(async move {
                            if let Err(error) = accept(service, stream, access, room).await {
                                tracing::info!("remote connection from {peer} refused: {error:#}");
                            }
                        });
                    }
                    // Out of file descriptors, most likely: wait instead of spinning.
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                },
                _ = stopped.cancelled() => break,
            }
        }
    });
    Ok(Listener { stop, task })
}

/// Whether only this machine can reach the port.
fn local_only(remote: &crate::config::Remote) -> bool {
    remote.address.is_none() && remote.bind.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

/// The addresses a device can be given to reach this host: the recorded
/// public one first, then the ones the port really listens on.
fn addresses(remote: &crate::config::Remote) -> Vec<String> {
    let mut list: Vec<String> = remote.address.iter().cloned().collect();
    match remote.bind.parse::<std::net::IpAddr>() {
        Ok(ip) if ip.is_unspecified() => {
            list.extend(interface_addresses().into_iter().map(|ip| format!("{ip}:{}", remote.port)));
        }
        Ok(std::net::IpAddr::V6(ip)) => list.push(format!("[{ip}]:{}", remote.port)),
        _ => list.push(format!("{}:{}", remote.bind, remote.port)),
    }
    list
}

/// The IPv4 addresses of this machine on its real networks: no loopback, no
/// container bridge.
fn interface_addresses() -> Vec<std::net::Ipv4Addr> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs hands out a linked list that is only read here, entry
    // by entry, and given back with freeifaddrs before returning.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut cursor = list;
        while !cursor.is_null() {
            let entry = &*cursor;
            cursor = entry.ifa_next;
            if entry.ifa_addr.is_null() || i32::from((*entry.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let up = entry.ifa_flags & libc::IFF_UP as u32 != 0;
            let loopback = entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
            let name = std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy();
            let bridge = ["docker", "br-", "veth", "virbr"].iter().any(|prefix| name.starts_with(prefix));
            if !up || loopback || bridge {
                continue;
            }
            let address = &*(entry.ifa_addr as *const libc::sockaddr_in);
            found.push(std::net::Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
        }
        libc::freeifaddrs(list);
    }
    found
}

/// Closes the port and every remote connection, without touching the configuration.
pub fn close_listener(service: &Arc<Service>) -> Result<()> {
    let mut inner = service.remote.inner.lock().unwrap();
    if let Some(listener) = inner.listener.take() {
        listener.stop.cancel();
    }
    if let Some(access) = inner.access.take() {
        access.cancel();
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
pub async fn pair(service: &Arc<Service>, name: Option<String>) -> Result<Value> {
    open(service, true, Listen::default()).await?;
    let shared = service.shared();
    let config = shared.config.read().unwrap().remote.clone();
    let token = new_token()?;
    let identity = Identity::load_or_create(&shared.paths)?;
    service.remote.inner.lock().unwrap().pending = Some(Pending {
        psk: token_psk(&token),
        expires: Instant::now() + Duration::from_secs(config.token_minutes * 60),
        name,
    });
    Ok(json!({"token": format_token(&token), "minutes": config.token_minutes, "port": config.port, "fingerprint": fingerprint(&identity.public),
              "addresses": addresses(&config), "local_only": local_only(&config)}))
}

/// Forgets a device and closes its connections. It would have to be paired
/// again. A fingerprint names one device; a name is tried only when no
/// fingerprint matches.
pub fn revoke(service: &Arc<Service>, wanted: &str) -> Result<Value> {
    let shared = service.shared();
    // One lock from the read to the cut: a device that connects at the same
    // moment either came first and is cut here, or comes after and is unknown.
    let mut inner = service.remote.inner.lock().unwrap();
    let mut devices = load_devices(&shared.paths)?;
    let by_print = devices.iter().any(|device| device.fingerprint() == wanted);
    let mut gone = Vec::new();
    devices.retain(|device| {
        let hit = if by_print { device.fingerprint() == wanted } else { device.name == wanted };
        if hit {
            gone.push(device.fingerprint());
        }
        !hit
    });
    if gone.is_empty() {
        bail!("unknown_device: {wanted}");
    }
    save_devices(&shared.paths, &devices)?;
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

/// A device that went through its handshake and was let in.
struct Admitted {
    ws: WebSocketStream<TcpStream>,
    transport: snow::TransportState,
    print: String,
    name: String,
    cancel: CancellationToken,
    /// Set when the device still has to prove it is not a replay: its key is
    /// recorded as seen only then.
    unproven: bool,
}

/// Why a device is not let in, as told to it.
type Refusal = &'static str;

/// Lets a connection in, under the lock that also guards the list of devices:
/// remote access must still be open and the host must have room.
fn admit(inner: &mut Inner, max: usize, print: &str, cancel: &CancellationToken) -> Result<(), Refusal> {
    if inner.access.is_none() {
        return Err("closed");
    }
    if !inner.connected.contains_key(print) && inner.connected.len() >= max {
        return Err("too_many_devices");
    }
    inner.connected.entry(print.to_string()).or_default().push(cancel.clone());
    Ok(())
}

/// A name nobody else bears on this host: `phone`, then `phone-2`…
fn unique_name(devices: &[Device], wanted: &str, key: &str) -> String {
    let taken = |name: &str| devices.iter().any(|d| d.public_key != key && d.name == name);
    if !taken(wanted) {
        return wanted.to_string();
    }
    (2..).map(|n| format!("{wanted}-{n}")).find(|name| !taken(name)).unwrap_or_else(|| wanted.to_string())
}

/// The WebSocket handshake. A browser always says which page it comes from:
/// refusing that header keeps web pages away from the port.
async fn websocket(stream: TcpStream) -> Result<WebSocketStream<TcpStream>> {
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
    use tokio_tungstenite::tungstenite::http::StatusCode;
    let no_browser = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        if request.headers().contains_key("origin") {
            let mut refusal = ErrorResponse::new(Some("not for browsers".to_string()));
            *refusal.status_mut() = StatusCode::FORBIDDEN;
            return Err(refusal);
        }
        Ok(response)
    };
    Ok(tokio_tungstenite::accept_hdr_async_with_config(stream, no_browser, Some(limits())).await?)
}

/// Everything that happens before a device is known: nothing here may wait
/// on the other end longer than the caller allows.
async fn handshake(service: &Arc<Service>, stream: TcpStream) -> Result<Admitted> {
    let paths = service.shared().paths.clone();
    let max = service.shared().config.read().unwrap().remote.max_devices;
    let mut ws = websocket(stream).await?;
    let identity = Identity::load_or_create(&paths)?;
    let (kind, first) = recv_frame(&mut ws).await?;
    let mut buffer = vec![0u8; 65_535];
    let cancel = CancellationToken::new();

    match kind {
        FRAME_PAIR => {
            let waiting = {
                let mut inner = service.remote.inner.lock().unwrap();
                if inner.pending.as_ref().map(|p| p.expires <= Instant::now()).unwrap_or(false) {
                    inner.pending = None;
                }
                inner.pending.as_ref().map(|p| p.psk)
            };
            let Some(psk) = waiting else {
                return Err(refuse(&mut ws, "no_pairing_in_progress").await);
            };
            let mut noise = snow::Builder::new(PAIR_PATTERN.parse()?).local_private_key(&identity.private)?.psk(3, &psk)?.prologue(PROLOGUE)?.build_responder()?;
            let exchange = async {
                noise.read_message(&first, &mut buffer)?;
                let length = noise.write_message(&[], &mut buffer)?;
                send_frame(&mut ws, FRAME_PAIR, &buffer[..length]).await?;
                let (kind, third) = recv_frame(&mut ws).await?;
                anyhow::ensure!(kind == FRAME_PAIR, "unexpected frame");
                // Only a device that holds the token can produce this message.
                let length = noise.read_message(&third, &mut buffer)?;
                Ok::<Vec<u8>, anyhow::Error>(buffer[..length].to_vec())
            }
            .await;
            let Ok(payload) = exchange else {
                return Err(refuse(&mut ws, "pairing_refused").await);
            };
            let key = noise.get_remote_static().context("no device key")?.to_vec();
            let print = fingerprint(&key);
            let asked: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
            // The token is checked again now, and spent in the same breath: it
            // may have served another device, expired or been replaced while
            // this handshake was under way.
            let admitted = {
                let mut inner = service.remote.inner.lock().unwrap();
                let still_good = inner.pending.as_ref().map(|p| p.psk == psk && p.expires > Instant::now()).unwrap_or(false);
                if !still_good {
                    Err("pairing_refused")
                } else {
                    // A full host refuses before the token is spent: it can serve once there is room.
                    admit(&mut inner, max, &print, &cancel).and_then(|()| {
                        let hint = inner.pending.take().and_then(|p| p.name);
                        let recorded = (|| -> Result<String> {
                            let mut devices = load_devices(&paths)?;
                            // The name given on the host wins over the one the device asks for.
                            let name = hint.or_else(|| asked["name"].as_str().map(str::to_string)).unwrap_or_default();
                            let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
                            let name = if name.trim().is_empty() { format!("device-{}", &print[..4]) } else { name.trim().to_string() };
                            let name = unique_name(&devices, &name, &b64(&key));
                            devices.retain(|d| d.public_key != b64(&key));
                            devices.push(Device { name: name.clone(), public_key: b64(&key), paired_at: now_ms(), last_seen: now_ms() });
                            save_devices(&paths, &devices)?;
                            Ok(name)
                        })();
                        recorded.map_err(|error| {
                            tracing::error!("a paired device could not be recorded: {error:#}");
                            forget(&mut inner, &print, &cancel);
                            "host_error"
                        })
                    })
                }
            };
            match admitted {
                Ok(name) => Ok(Admitted { ws, transport: noise.into_transport_mode()?, print, name, cancel, unproven: false }),
                Err(reason) => Err(refuse(&mut ws, reason).await),
            }
        }
        FRAME_CONNECT => {
            let mut noise = snow::Builder::new(CONNECT_PATTERN.parse()?).local_private_key(&identity.private)?.prologue(PROLOGUE)?.build_responder()?;
            if noise.read_message(&first, &mut buffer).is_err() {
                return Err(refuse(&mut ws, "bad_handshake").await);
            }
            let key = noise.get_remote_static().context("no device key")?.to_vec();
            let print = fingerprint(&key);
            // Known by its whole key, and let in under the same lock as a
            // revocation: one of the two comes first, never in between.
            let admitted = {
                let mut inner = service.remote.inner.lock().unwrap();
                match load_devices(&paths) {
                    Err(error) => {
                        tracing::error!("the list of devices cannot be read: {error:#}");
                        Err("host_error")
                    }
                    Ok(devices) => match devices.iter().find(|d| d.public_key == b64(&key)) {
                        None => Err("unknown_device"),
                        Some(device) => admit(&mut inner, max, &print, &cancel).map(|()| device.name.clone()),
                    },
                }
            };
            let name = match admitted {
                Ok(name) => name,
                Err(reason) => return Err(refuse(&mut ws, reason).await),
            };
            let length = noise.write_message(&[], &mut buffer)?;
            if let Err(error) = send_frame(&mut ws, FRAME_CONNECT, &buffer[..length]).await {
                forget(&mut service.remote.inner.lock().unwrap(), &print, &cancel);
                return Err(error);
            }
            Ok(Admitted { ws, transport: noise.into_transport_mode()?, print, name, cancel, unproven: true })
        }
        _ => Err(refuse(&mut ws, "bad_frame").await),
    }
}

/// Takes a connection out of the list of the connected ones.
fn forget(inner: &mut Inner, print: &str, cancel: &CancellationToken) {
    cancel.cancel();
    if let Some(connections) = inner.connected.get_mut(print) {
        connections.retain(|c| !c.is_cancelled());
        if connections.is_empty() {
            inner.connected.remove(print);
        }
    }
}

/// One incoming connection: handshake, then the usual protocol, encrypted.
async fn accept(service: Arc<Service>, stream: TcpStream, access: CancellationToken, room: tokio::sync::OwnedSemaphorePermit) -> Result<()> {
    // One limit for the whole handshake, whatever the other end sends to
    // gain time; closing remote access ends it too.
    let admitted = tokio::select! {
        done = tokio::time::timeout(HANDSHAKE, handshake(&service, stream)) => done.map_err(|_| anyhow!("no handshake in time"))?,
        _ = access.cancelled() => bail!("remote access was closed"),
    };
    drop(room);
    let Admitted { mut ws, mut transport, print, name, cancel, unproven } = admitted?;
    let served = async {
        // The first encrypted message tells the device it is in, and who it is here.
        let identity = Identity::load_or_create(&service.shared().paths)?;
        let welcome = json!({"type": "welcome", "version": crate::VERSION, "device": print, "name": name, "host": fingerprint(&identity.public)});
        for frame in seal(&mut transport, welcome.to_string().as_bytes())? {
            use futures_util::SinkExt;
            tokio::time::timeout(HANDSHAKE, ws.send(tokio_tungstenite::tungstenite::Message::Binary(frame.into()))).await.map_err(|_| anyhow!("the device stopped reading"))??;
        }
        let proof = unproven.then(|| {
            let (proved, on_proof) = tokio::sync::oneshot::channel();
            let (service, print) = (service.clone(), print.clone());
            tokio::spawn(async move {
                if on_proof.await.is_ok() {
                    seen(&service, &print);
                }
            });
            proved
        });
        let (out, incoming) = pump(ws, transport, cancel.clone(), proof);
        service.clone().serve_peer(incoming, out, Origin::Remote { device: print.clone() }, cancel.clone()).await;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    forget(&mut service.remote.inner.lock().unwrap(), &print, &cancel);
    served
}

/// Records that a device was really there: it sent a message only the holder
/// of its key could have written.
fn seen(service: &Arc<Service>, print: &str) {
    let paths = service.shared().paths.clone();
    let _inner = service.remote.inner.lock().unwrap();
    let Ok(mut devices) = load_devices(&paths) else { return };
    if let Some(device) = devices.iter_mut().find(|d| d.fingerprint() == print) {
        device.last_seen = now_ms();
        if let Err(error) = save_devices(&paths, &devices) {
            tracing::warn!("the last visit of a device could not be recorded: {error:#}");
        }
    }
}
