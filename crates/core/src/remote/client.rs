//! The device side: pair with a host once, then connect to it.

use super::channel::{open, pump, recv_frame, send_frame, HANDSHAKE};
use super::{fingerprint, load_hosts, parse_token, save_hosts, token_psk, Identity, KnownHost};
use super::{CONNECT_PATTERN, FRAME_CONNECT, FRAME_DATA, FRAME_PAIR, PAIR_PATTERN, PROLOGUE};
use crate::client::{Client, Events};
use crate::config::Paths;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// What a connection to a host gives back.
pub struct Connected {
    pub client: Client,
    pub events: Events,
    /// Fingerprint of the host's key, to show and compare.
    pub host: String,
    /// Closes the connection when cancelled; cancelled when it closes.
    pub closed: CancellationToken,
    /// True when this call paired the device.
    pub paired: bool,
}

/// Accepts what a user types: `host:port`, `ws://…`, `wss://…`, or the
/// `http(s)://` address of a tunnel.
pub fn normalize(address: &str) -> String {
    let address = address.trim().trim_end_matches('/');
    if let Some(rest) = address.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = address.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if address.starts_with("ws://") || address.starts_with("wss://") {
        address.to_string()
    } else {
        format!("ws://{address}")
    }
}

/// This device has never been paired with the host at that address. A type of
/// its own: what to do next must never be decided from a text the network sent.
#[derive(Debug)]
pub struct PairingNeeded;

impl std::fmt::Display for PairingNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pairing_needed: this host is not known yet; ask it for a pairing token")
    }
}

impl std::error::Error for PairingNeeded {}

/// Connects to a host. With a token, pairs first: the host's key is learned
/// and kept. Without one, the host must already be known.
pub async fn connect(paths: &Paths, address: &str, token: Option<&str>, name: &str) -> Result<Connected> {
    let url = normalize(address);
    let identity = Identity::load_or_create(paths)?;
    let mut hosts = load_hosts(paths)?;
    let known = hosts.iter().find(|h| h.url == url).cloned();
    if token.is_none() && known.is_none() {
        return Err(PairingNeeded.into());
    }
    let (mut ws, _) = tokio::time::timeout(HANDSHAKE, tokio_tungstenite::connect_async_with_config(url.as_str(), Some(super::channel::limits()), false))
        .await
        .map_err(|_| anyhow!("{url} does not answer"))?
        .with_context(|| format!("cannot reach {url}"))?;
    let mut buffer = vec![0u8; 65_535];

    let (mut transport, host_key, paired) = match token {
        Some(token) => {
            let psk = token_psk(&parse_token(token)?);
            let mut handshake = snow::Builder::new(PAIR_PATTERN.parse()?).local_private_key(&identity.private)?.psk(3, &psk)?.prologue(PROLOGUE)?.build_initiator()?;
            let length = handshake.write_message(&[], &mut buffer)?;
            send_frame(&mut ws, FRAME_PAIR, &buffer[..length]).await?;
            let (kind, second) = recv_frame(&mut ws).await?;
            anyhow::ensure!(kind == FRAME_PAIR, "unexpected answer from the host");
            let mut ignored = vec![0u8; 65_535];
            handshake.read_message(&second, &mut ignored).map_err(|_| anyhow!("the host's answer cannot be read"))?;
            let length = handshake.write_message(json!({"name": name}).to_string().as_bytes(), &mut buffer)?;
            send_frame(&mut ws, FRAME_PAIR, &buffer[..length]).await?;
            let key = handshake.get_remote_static().context("no host key")?.to_vec();
            (handshake.into_transport_mode()?, key, true)
        }
        None => {
            let key = base64::engine::general_purpose::STANDARD.decode(known.as_ref().map(|h| h.public_key.as_str()).unwrap_or(""))?;
            let mut handshake =
                snow::Builder::new(CONNECT_PATTERN.parse()?).local_private_key(&identity.private)?.remote_public_key(&key)?.prologue(PROLOGUE)?.build_initiator()?;
            let length = handshake.write_message(&[], &mut buffer)?;
            send_frame(&mut ws, FRAME_CONNECT, &buffer[..length]).await?;
            let (kind, second) = recv_frame(&mut ws).await?;
            anyhow::ensure!(kind == FRAME_CONNECT, "unexpected answer from the host");
            let mut ignored = vec![0u8; 65_535];
            // Only the host that holds the key learned at pairing can produce this.
            handshake.read_message(&second, &mut ignored).map_err(|_| anyhow!("this is not the host that was paired: its key does not match"))?;
            (handshake.into_transport_mode()?, key, false)
        }
    };

    // The host's first encrypted message says the device is accepted. A
    // refusal arrives instead as an error frame, which recv_frame turns into an error.
    let mut pending = Vec::new();
    let welcome = loop {
        let (kind, body) = recv_frame(&mut ws).await?;
        anyhow::ensure!(kind == FRAME_DATA, "unexpected frame from the host");
        if let Some(message) = open(&mut transport, &body, &mut pending)? {
            break message;
        }
    };
    let welcome: Value = serde_json::from_slice(&welcome).context("unreadable welcome")?;
    anyhow::ensure!(welcome["type"] == "welcome", "unexpected first message from the host");

    if paired {
        hosts.retain(|h| h.url != url);
        hosts.push(KnownHost { url: url.clone(), public_key: base64::engine::general_purpose::STANDARD.encode(&host_key) });
        save_hosts(paths, &hosts)?;
    }
    let closed = CancellationToken::new();
    let (out, incoming) = pump(ws, transport, closed.clone(), None);
    let (client, events) = Client::over(out, incoming);
    Ok(Connected { client, events, host: fingerprint(&host_key), closed, paired })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_as_typed() {
        assert_eq!(normalize("192.168.1.5:4780"), "ws://192.168.1.5:4780");
        assert_eq!(normalize("https://code.example.org/"), "wss://code.example.org");
        assert_eq!(normalize("ws://localhost:4780"), "ws://localhost:4780");
    }
}
