//! The client side of the local protocol, used by every screen.

use crate::config::Paths;
use crate::protocol::{Request, RequestBody, ServerMessage};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

pub struct Client {
    out: UnboundedSender<String>,
    pending: Pending,
    next: AtomicU64,
    /// Set once the connection is gone: nothing asked afterwards can be answered.
    closed: Arc<std::sync::atomic::AtomicBool>,
}

/// Events and text sent by the service outside of replies.
pub type Events = UnboundedReceiver<ServerMessage>;

impl Client {
    pub async fn connect(socket: &Path) -> Result<(Self, Events)> {
        let stream = UnixStream::connect(socket).await.with_context(|| format!("cannot reach the service on {}", socket.display()))?;
        let (read, mut write) = stream.into_split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let (incoming_tx, incoming) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if incoming_tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self::over(out, incoming))
    }

    /// A client over any transport that carries one JSON message per string:
    /// the local socket, or the encrypted remote channel.
    pub fn over(out: UnboundedSender<String>, mut incoming: UnboundedReceiver<String>) -> (Self, Events) {
        let pending: Pending = Arc::default();
        let (events_tx, events) = mpsc::unbounded_channel();
        let waiting = pending.clone();
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gone = closed.clone();
        tokio::spawn(async move {
            while let Some(line) = incoming.recv().await {
                match serde_json::from_str::<ServerMessage>(&line) {
                    Ok(ServerMessage::Reply { id, ok, data, error }) => {
                        if let Some(reply) = waiting.lock().unwrap().remove(&id) {
                            let _ = reply.send(if ok { Ok(data) } else { Err(error.unwrap_or_else(|| "error".into())) });
                        }
                    }
                    Ok(other) => {
                        if events_tx.send(other).is_err() {
                            break;
                        }
                    }
                    Err(error) => tracing::warn!("unreadable message from the service: {error}"),
                }
            }
            // The service is gone: nobody will answer what is still waiting,
            // nor what would be asked from now on.
            let mut waiting = waiting.lock().unwrap();
            gone.store(true, Ordering::SeqCst);
            waiting.clear();
        });
        (Self { out, pending, next: AtomicU64::new(1), closed }, events)
    }

    pub async fn request(&self, body: RequestBody) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            // Under the same lock as the reader's last word: a request made
            // after the connection died fails at once instead of waiting for ever.
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::SeqCst) {
                bail!("the service closed the connection");
            }
            pending.insert(id, tx);
        }
        let line = serde_json::to_string(&Request { id, body })?;
        self.out.send(line).map_err(|_| anyhow!("the service closed the connection"))?;
        match rx.await {
            Ok(Ok(data)) => Ok(data),
            Ok(Err(error)) => Err(anyhow!(error)),
            Err(_) => bail!("the service closed the connection"),
        }
    }
}

/// Name of the systemd user unit of the permanent service.
pub const UNIT: &str = "serge-code.service";

pub fn unit_file() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|dir| dir.join("systemd/user").join(UNIT))
}

/// Connects to the service, starting it first when it is not running. The
/// service keeps running after this program exits.
pub async fn connect_or_start(paths: &Paths) -> Result<(Client, Events)> {
    if let Ok(connected) = Client::connect(&paths.socket).await {
        return Ok(connected);
    }
    std::fs::create_dir_all(&paths.data_dir)?;
    // Installed as a permanent service: it is systemd that starts it, so
    // that it is also systemd that restarts it.
    if std::env::var_os("SERGE_CODE_HOME").is_none() && unit_file().map(|f| f.exists()).unwrap_or(false) {
        let _ = std::process::Command::new("systemctl").args(["--user", "start", UNIT]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(connected) = Client::connect(&paths.socket).await {
                return Ok(connected);
            }
        }
        bail!("the service did not start; see: journalctl --user -u {UNIT}");
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(paths.log_file())?;
    let exe = std::env::current_exe().context("cannot find the serge-code program")?;
    std::os::unix::process::CommandExt::process_group(
        std::process::Command::new(exe).arg("daemon").stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log),
        0,
    )
    .spawn()
    .context("cannot start the service")?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(connected) = Client::connect(&paths.socket).await {
            return Ok(connected);
        }
    }
    // The reason is usually the last line the service wrote: a configuration error, most often.
    let reason = std::fs::read_to_string(paths.log_file())
        .ok()
        .and_then(|log| log.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string))
        .unwrap_or_default();
    bail!("the service did not start: {reason}\n(log: {})", paths.log_file().display())
}
