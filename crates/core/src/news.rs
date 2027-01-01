//! The notifications of the service: what happened in any session, kept so
//! that a screen that was elsewhere, or not there at all, can be told.

use crate::journal::now_ms;
use crate::protocol::Notification;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use tokio::sync::broadcast;

/// Notifications kept in memory and given back to a screen that asks for all.
const KEPT: usize = 500;

pub struct News {
    file: PathBuf,
    inner: Mutex<Inner>,
    live: broadcast::Sender<Notification>,
}

struct Inner {
    kept: Vec<Notification>,
    next: u64,
    /// Lines in the file: it is rewritten when it holds far more than is kept.
    lines: usize,
}

/// The first lines of a text, short enough for a notification.
pub fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = flat.chars().take(300).collect();
    if flat.chars().count() > 300 {
        short.push('…');
    }
    short
}

impl News {
    /// Reads what was kept by an earlier run of the service.
    pub fn load(file: PathBuf) -> Self {
        let mut kept: Vec<Notification> = std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        let lines = kept.len();
        let next = kept.last().map(|n| n.number + 1).unwrap_or(1);
        if kept.len() > KEPT {
            kept.drain(..kept.len() - KEPT);
        }
        Self { file, inner: Mutex::new(Inner { kept, next, lines }), live: broadcast::channel(256).0 }
    }

    pub fn publish(&self, session: &str, title: &str, what: &str, text: &str) {
        let mut inner = self.inner.lock().unwrap();
        let notification = Notification { number: inner.next, time: now_ms(), session: session.into(), title: title.into(), what: what.into(), text: excerpt(text) };
        inner.next += 1;
        inner.kept.push(notification.clone());
        if inner.kept.len() > KEPT {
            inner.kept.remove(0);
        }
        inner.lines += 1;
        let written = if inner.lines > 4 * KEPT {
            inner.lines = inner.kept.len();
            let whole: String = inner.kept.iter().filter_map(|n| serde_json::to_string(n).ok()).map(|line| line + "\n").collect();
            crate::config::write_whole(&self.file, whole.as_bytes(), true)
        } else {
            serde_json::to_string(&notification).map_err(anyhow::Error::from).and_then(|line| {
                let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.file)?;
                Ok(writeln!(file, "{line}")?)
            })
        };
        if let Err(error) = written {
            tracing::error!("a notification could not be kept: {error:#}");
        }
        let _ = self.live.send(notification);
    }

    /// The notifications after number `after`, and a receiver for the next
    /// ones, taken under one lock so that none falls between the two.
    pub fn follow(&self, after: u64) -> (Vec<Notification>, broadcast::Receiver<Notification>) {
        let inner = self.inner.lock().unwrap();
        (inner.kept.iter().filter(|n| n.number > after).cloned().collect(), self.live.subscribe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_told_is_found_again_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notifications.jsonl");
        let news = News::load(file.clone());
        news.publish("ab", "A title", "done", "It   is\ndone.");
        news.publish("cd", "", "asking", "Which one?");
        let again = News::load(file);
        let (kept, _) = again.follow(0);
        assert_eq!(kept.len(), 2);
        assert_eq!((kept[0].number, kept[0].text.as_str()), (1, "It is done."));
        again.publish("ab", "A title", "failed", "no");
        assert_eq!(again.follow(2).0.iter().map(|n| n.number).collect::<Vec<_>>(), vec![3]);
    }
}
