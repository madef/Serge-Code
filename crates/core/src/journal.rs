//! The numbered, append-only journal of a session. Every screen replays it,
//! which is why three screens on one session show the same thing.

use crate::protocol::{Event, EventKind};
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

pub struct Journal {
    file: File,
    events: Vec<Event>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Journal {
    /// Opens the journal, reading back what a previous run of the service wrote.
    /// A last line cut short by a crash is dropped.
    pub fn open(path: &Path) -> Result<Self> {
        let mut events = Vec::new();
        if path.exists() {
            let text = std::fs::read_to_string(path)?;
            let mut valid = 0usize;
            for line in text.split_inclusive('\n') {
                if !line.trim().is_empty() {
                    match serde_json::from_str::<Event>(line) {
                        Ok(event) if line.ends_with('\n') => events.push(event),
                        _ => break,
                    }
                }
                valid += line.len();
            }
            if valid < text.len() {
                OpenOptions::new().write(true).open(path)?.set_len(valid as u64)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        Ok(Self { file, events })
    }

    pub fn append(&mut self, kind: EventKind) -> Result<Event> {
        let event = Event { seq: self.last_seq() + 1, time: now_ms(), kind };
        let mut line = serde_json::to_string(&event)?;
        line.push('\n');
        self.file.write_all(line.as_bytes())?;
        self.events.push(event.clone());
        Ok(event)
    }

    pub fn last_seq(&self) -> u64 {
        self.events.last().map(|e| e.seq).unwrap_or(0)
    }

    pub fn since(&self, seq: u64) -> Vec<Event> {
        self.events.iter().filter(|e| e.seq > seq).cloned().collect()
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbering_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.jsonl");
        {
            let mut journal = Journal::open(&path).unwrap();
            assert_eq!(journal.append(EventKind::Notice { text: "a".into() }).unwrap().seq, 1);
            assert_eq!(journal.append(EventKind::Notice { text: "b".into() }).unwrap().seq, 2);
        }
        let mut journal = Journal::open(&path).unwrap();
        assert_eq!(journal.last_seq(), 2);
        assert_eq!(journal.append(EventKind::Notice { text: "c".into() }).unwrap().seq, 3);
        assert_eq!(journal.since(1).len(), 2);
    }

    #[test]
    fn a_torn_last_line_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.jsonl");
        {
            let mut journal = Journal::open(&path).unwrap();
            journal.append(EventKind::Notice { text: "a".into() }).unwrap();
        }
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"seq\":2,\"time\":1,\"kind\":\"not").unwrap();
        let mut journal = Journal::open(&path).unwrap();
        assert_eq!(journal.last_seq(), 1);
        journal.append(EventKind::Notice { text: "b".into() }).unwrap();
        drop(journal);
        assert_eq!(Journal::open(&path).unwrap().last_seq(), 2);
    }
}
