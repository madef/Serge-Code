//! What must never be shown: the API keys. They are learned when the
//! configuration is read, kept out of the environment of every command the
//! service starts, and taken out of whatever a tool returns before it reaches
//! a model, a journal or a screen.

use crate::config::{Config, Paths};
use std::sync::Mutex;

#[derive(Default)]
struct Known {
    values: Vec<String>,
    variables: Vec<String>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known { values: Vec::new(), variables: Vec::new() });

/// A value too short would be found everywhere: no real key is that short.
const SHORTEST: usize = 8;

pub fn register(value: &str) {
    let value = value.trim();
    if value.len() < SHORTEST {
        return;
    }
    let mut known = KNOWN.lock().unwrap();
    if !known.values.iter().any(|v| v == value) {
        known.values.push(value.to_string());
        // Longest first: a key that contains another is replaced whole.
        known.values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    }
}

fn register_variable(name: &str) {
    let mut known = KNOWN.lock().unwrap();
    if !known.variables.iter().any(|v| v == name) {
        known.variables.push(name.to_string());
    }
}

/// Learns every key the configuration can lead to: the variables it names,
/// the keys written in it, and the keys file.
pub fn learn(paths: &Paths, config: &Config) {
    for provider in config.providers.values() {
        match provider.key.as_deref() {
            Some(key) => match key.strip_prefix("env:") {
                Some(variable) => {
                    register_variable(variable);
                    if let Ok(value) = std::env::var(variable) {
                        register(&value);
                    }
                }
                None => register(key),
            },
            None => {}
        }
    }
    let stored = std::fs::read_to_string(paths.keys_file()).ok().and_then(|text| toml::from_str::<toml::Table>(&text).ok());
    for value in stored.iter().filter_map(|table| table.get("keys")).filter_map(|keys| keys.as_table()).flat_map(|keys| keys.values()) {
        if let Some(key) = value.as_str() {
            register(key);
        }
    }
}

/// The text without any known key.
pub fn redact(text: &str) -> String {
    let known = KNOWN.lock().unwrap();
    if !known.values.iter().any(|value| text.contains(value.as_str())) {
        return text.to_string();
    }
    let mut clean = text.to_string();
    for value in &known.values {
        clean = clean.replace(value.as_str(), "[key hidden]");
    }
    clean
}

/// The variables a command must not inherit: the ones the configuration
/// names, and any other whose value is a known key.
pub fn variables() -> Vec<String> {
    let known = KNOWN.lock().unwrap();
    let mut names = known.variables.clone();
    for (name, value) in std::env::vars() {
        if known.values.iter().any(|v| *v == value) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Takes the keys out of the environment a command is about to inherit.
pub fn keep_from(command: &mut tokio::process::Command) {
    for name in variables() {
        command.env_remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_key_is_hidden_wherever_it_appears() {
        register("sk-test-0123456789abcdef");
        register("short");
        let shown = redact("MISTRAL_API_KEY=sk-test-0123456789abcdef\nexit short");
        assert_eq!(shown, "MISTRAL_API_KEY=[key hidden]\nexit short");
        assert_eq!(redact("nothing to hide"), "nothing to hide");
    }
}
