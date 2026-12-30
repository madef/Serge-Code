//! The encrypted channel: frames over a WebSocket, a Noise session inside.

use super::{FRAME_DATA, FRAME_ERROR};
use anyhow::{anyhow, bail, Result};
use futures_util::{SinkExt, StreamExt};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

/// Plaintext bytes in one encrypted frame. A Noise message holds 65535 bytes
/// at most, tag included; longer messages are sent in several frames.
pub const CHUNK: usize = 60_000;
/// Time allowed to each step of a handshake.
pub const HANDSHAKE: Duration = Duration::from_secs(20);
/// A tunnel closes a silent connection; a ping keeps it open.
const PING: Duration = Duration::from_secs(30);
/// Both ends ping: nothing received for this long means the other end is
/// gone, even if the network never said so.
const SILENCE: Duration = Duration::from_secs(75);
/// Time a device that reconnects has to send one message that decrypts: its
/// first handshake message alone could be a copy replayed by someone else.
const PROOF: Duration = Duration::from_secs(20);
/// Largest WebSocket message accepted. Every frame of the protocol is far
/// below: nobody gets to make the other end hold more than this per frame.
pub const FRAME_LIMIT: usize = 128 * 1024;
/// Largest message, once its frames are put together.
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

pub fn limits() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(FRAME_LIMIT)).max_frame_size(Some(FRAME_LIMIT))
}

/// The other end refused, and said why in an error frame. The reason
/// travelled in clear text: it is shown, never acted upon.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// A reason as it may be shown or logged: short, on one line, plain characters.
fn reason(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | ':' | '.')).take(80).collect()
}

pub async fn send_frame<S>(ws: &mut WebSocketStream<S>, kind: u8, body: &[u8]) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut frame = Vec::with_capacity(body.len() + 1);
    frame.push(kind);
    frame.extend_from_slice(body);
    ws.send(Message::Binary(frame.into())).await?;
    Ok(())
}

/// The next frame: its kind and its body. An error frame becomes an error
/// that carries the reason given by the other end.
pub async fn recv_frame<S>(ws: &mut WebSocketStream<S>) -> Result<(u8, Vec<u8>)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        let message = tokio::time::timeout(HANDSHAKE, ws.next()).await.map_err(|_| anyhow!("the other end stopped answering"))?;
        match message {
            None | Some(Ok(Message::Close(_))) => bail!("the connection was closed"),
            Some(Err(error)) => bail!("connection error: {error}"),
            Some(Ok(Message::Binary(data))) if !data.is_empty() => {
                if data[0] == FRAME_ERROR {
                    return Err(Refused(reason(&data[1..])).into());
                }
                return Ok((data[0], data[1..].to_vec()));
            }
            Some(Ok(_)) => continue,
        }
    }
}

/// Encrypts one message as frames ready to send.
pub fn seal(transport: &mut snow::TransportState, message: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    let mut chunks: Vec<&[u8]> = message.chunks(CHUNK).collect();
    if chunks.is_empty() {
        chunks.push(&[]);
    }
    let last = chunks.len() - 1;
    let mut plain = Vec::with_capacity(CHUNK + 1);
    let mut cipher = vec![0u8; CHUNK + 64];
    for (index, chunk) in chunks.into_iter().enumerate() {
        plain.clear();
        plain.push(u8::from(index == last));
        plain.extend_from_slice(chunk);
        let length = transport.write_message(&plain, &mut cipher)?;
        let mut frame = Vec::with_capacity(length + 1);
        frame.push(FRAME_DATA);
        frame.extend_from_slice(&cipher[..length]);
        frames.push(frame);
    }
    Ok(frames)
}

/// Decrypts the body of one data frame into `pending`; returns the whole
/// message once its last frame has arrived.
pub fn open(transport: &mut snow::TransportState, body: &[u8], pending: &mut Vec<u8>) -> Result<Option<Vec<u8>>> {
    let mut plain = vec![0u8; body.len().max(1)];
    let length = transport.read_message(body, &mut plain)?;
    if length == 0 {
        bail!("empty frame");
    }
    if pending.len() + length > MAX_MESSAGE {
        bail!("message too large");
    }
    pending.extend_from_slice(&plain[1..length]);
    Ok((plain[0] == 1).then(|| std::mem::take(pending)))
}

/// Runs the channel once the handshake is done: strings go in, strings come
/// out, each one a JSON message of the protocol. Cancelling `cancel` closes
/// the connection; the connection closing cancels it. With `proof`, the
/// other end must send a message that decrypts within a short time, or the
/// connection is closed; `proof` is told when it has.
pub fn pump<S>(
    ws: WebSocketStream<S>,
    transport: snow::TransportState,
    cancel: CancellationToken,
    proof: Option<tokio::sync::oneshot::Sender<()>>,
) -> (UnboundedSender<String>, UnboundedReceiver<String>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws.split();
    let transport = Arc::new(Mutex::new(transport));
    let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
    let (incoming_tx, incoming) = mpsc::unbounded_channel::<String>();

    let (sealer, stop) = (transport.clone(), cancel.clone());
    tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING);
        ping.tick().await;
        loop {
            tokio::select! {
                message = out_rx.recv() => {
                    let Some(message) = message else { break };
                    let frames = sealer.lock().unwrap().seal_frames(message.as_bytes());
                    let Ok(frames) = frames else { break };
                    // An end that stops reading must not keep the connection, nor a queue that grows for ever.
                    let mut failed = false;
                    for frame in frames {
                        failed = tokio::select! {
                            sent = tokio::time::timeout(SILENCE, sink.send(Message::Binary(frame.into()))) => !matches!(sent, Ok(Ok(()))),
                            _ = stop.cancelled() => true,
                        };
                        if failed {
                            break;
                        }
                    }
                    if failed {
                        break;
                    }
                }
                _ = ping.tick() => {
                    if !matches!(tokio::time::timeout(PING, sink.send(Message::Ping(Vec::new().into()))).await, Ok(Ok(()))) {
                        break;
                    }
                }
                _ = stop.cancelled() => break,
            }
        }
        let _ = sink.close().await;
        stop.cancel();
    });

    tokio::spawn(async move {
        let mut pending = Vec::new();
        let mut proof = proof;
        // A fixed moment, not a pause between messages: pings must not push it back.
        let prove_by = tokio::time::Instant::now() + PROOF;
        loop {
            let limit = if proof.is_some() { prove_by } else { tokio::time::Instant::now() + SILENCE };
            let message = tokio::select! {
                message = tokio::time::timeout_at(limit, stream.next()) => match message {
                    Ok(message) => message,
                    Err(_) => break,
                },
                _ = cancel.cancelled() => break,
            };
            let data = match message {
                Some(Ok(Message::Binary(data))) => data,
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => continue,
            };
            if data.first() != Some(&FRAME_DATA) {
                break;
            }
            let opened = open(&mut transport.lock().unwrap(), &data[1..], &mut pending);
            if opened.is_ok() {
                if let Some(proved) = proof.take() {
                    let _ = proved.send(());
                }
            }
            match opened {
                Ok(Some(message)) => match String::from_utf8(message) {
                    Ok(text) => {
                        if incoming_tx.send(text).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(None) => {}
                // A frame that does not decrypt means the channel is broken or tampered with.
                Err(_) => break,
            }
        }
        cancel.cancel();
    });
    (out, incoming)
}

trait SealFrames {
    fn seal_frames(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>>;
}

impl SealFrames for snow::TransportState {
    fn seal_frames(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>> {
        seal(self, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair_of_sessions() -> (snow::TransportState, snow::TransportState) {
        let pattern: snow::params::NoiseParams = "Noise_NN_25519_ChaChaPoly_SHA256".parse().unwrap();
        let mut a = snow::Builder::new(pattern.clone()).build_initiator().unwrap();
        let mut b = snow::Builder::new(pattern).build_responder().unwrap();
        let (mut one, mut two) = (vec![0u8; 1024], vec![0u8; 1024]);
        let n = a.write_message(&[], &mut one).unwrap();
        b.read_message(&one[..n], &mut two).unwrap();
        let n = b.write_message(&[], &mut one).unwrap();
        a.read_message(&one[..n], &mut two).unwrap();
        (a.into_transport_mode().unwrap(), b.into_transport_mode().unwrap())
    }

    #[test]
    fn a_long_message_crosses_in_several_frames() {
        let (mut a, mut b) = pair_of_sessions();
        let message: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
        let frames = seal(&mut a, &message).unwrap();
        assert_eq!(frames.len(), 3);
        assert!(frames.iter().all(|f| f[0] == FRAME_DATA && f.len() <= 65_535));
        let mut pending = Vec::new();
        let mut whole = None;
        for frame in &frames {
            whole = open(&mut b, &frame[1..], &mut pending).unwrap();
        }
        assert_eq!(whole.unwrap(), message);
        // An empty message is still one frame.
        let empty = seal(&mut a, b"").unwrap();
        assert_eq!(open(&mut b, &empty[0][1..], &mut pending).unwrap().unwrap(), b"");
    }

    #[test]
    fn a_tampered_frame_is_refused() {
        let (mut a, mut b) = pair_of_sessions();
        let mut frames = seal(&mut a, b"{\"op\":\"status\"}").unwrap();
        let last = frames[0].len() - 1;
        frames[0][last] ^= 1;
        assert!(open(&mut b, &frames[0][1..], &mut Vec::new()).is_err());
    }
}
