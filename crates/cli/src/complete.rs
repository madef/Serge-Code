//! What Tab proposes in the console: the commands, then what each one takes.

use rustyline::completion::Completer;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::validate::Validator;
use rustyline::{Context, Helper};
use serge_code_core::i18n::Lang;
use std::sync::{Arc, Mutex};

const COMMANDS_FR: &[&str] = &[
    "new", "sessions", "load", "remove", "go", "retire", "mode", "stop", "cout", "skills", "projets", "dossiers", "autoriser", "cd", "diff", "worktree", "commit", "mr", "fournisseur", "modeles", "model", "site",
    "captures", "remote", "connect", "aide", "quit",
];
const COMMANDS_EN: &[&str] = &[
    "new", "sessions", "load", "remove", "go", "unqueue", "mode", "stop", "cost", "skills", "projects", "folders", "authorize", "cd", "diff", "worktree", "commit", "mr", "providers", "models", "model", "site",
    "captures", "remote", "connect", "help", "quit",
];
const ADDRESSES: &[&str] = &["0.0.0.0", "127.0.0.1"];

/// What may follow, given the words already typed after the slash.
fn after(lang: Lang, words: &[&str]) -> &'static [&'static str] {
    let last = words.last().copied().unwrap_or("");
    match (words.first().copied().unwrap_or(""), words.get(1).copied()) {
        (_, _) if last == "--bind" => ADDRESSES,
        (_, _) if matches!(last, "--port" | "--address" | "--public-url") => &[],
        ("remote", None) => &["open", "close", "pair", "revoke", "status"],
        ("remote", Some("open")) => &["--bind", "--port", "--address"],
        ("site", _) => &["--bind", "--port", "--public-url"],
        ("mode", None) => &["plan", "auto"],
        ("model" | "modele" | "modèle", None) => &["lead", "developer", "reviewer", "integrator", "solo"],
        ("model" | "modele" | "modèle", Some(_)) if words.len() >= 3 => &["low", "medium", "high", "max", "--projet", "--global"],
        ("fournisseur" | "fournisseurs" | "provider" | "providers", None) => match lang {
            Lang::Fr => &["ajouter", "retirer"],
            Lang::En => &["add", "remove"],
        },
        _ => &[],
    }
}

/// Where the word being typed starts, and what it can become. Pure, so that
/// it can be tested without a terminal.
pub fn propose(lang: Lang, skills: &[String], line: &str) -> (usize, Vec<String>) {
    let Some(rest) = line.strip_prefix('/') else {
        return (line.len(), Vec::new());
    };
    let start = line.rfind(char::is_whitespace).map(|at| at + 1).unwrap_or(0);
    let typed = &line[start..];
    if start == 0 {
        // The command itself, or a skill.
        let commands = match lang {
            Lang::Fr => COMMANDS_FR,
            Lang::En => COMMANDS_EN,
        };
        let mut found: Vec<String> = commands.iter().map(|c| c.to_string()).chain(skills.iter().cloned()).filter(|c| c.starts_with(&typed[1..])).map(|c| format!("/{c} ")).collect();
        found.dedup();
        return (0, found);
    }
    let words: Vec<&str> = rest[..start - 1].split_whitespace().collect();
    let found = after(lang, &words).iter().filter(|c| c.starts_with(typed) && !words.contains(c)).map(|c| format!("{c} ")).collect();
    (start, found)
}

pub struct Complete {
    pub lang: Lang,
    /// The names of the skills, filled once the console knows them.
    pub skills: Arc<Mutex<Vec<String>>>,
}

impl Completer for Complete {
    type Candidate = String;

    fn complete(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> rustyline::Result<(usize, Vec<String>)> {
        Ok(propose(self.lang, &self.skills.lock().unwrap(), &line[..pos]))
    }
}

impl Hinter for Complete {
    type Hint = String;
}
impl Highlighter for Complete {}
impl Validator for Complete {}
impl Helper for Complete {}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(lang: Lang, line: &str) -> Vec<String> {
        propose(lang, &["review-diff".to_string()], line).1.into_iter().map(|w| w.trim().to_string()).collect()
    }

    #[test]
    fn tab_proposes_commands_then_what_they_take() {
        assert_eq!(words(Lang::Fr, "/re"), vec!["/remove", "/retire", "/remote", "/review-diff"]);
        assert_eq!(words(Lang::En, "/fo"), vec!["/folders"]);
        assert_eq!(words(Lang::Fr, "/remote "), vec!["open", "close", "pair", "revoke", "status"]);
        assert_eq!(words(Lang::Fr, "/remote o"), vec!["open"]);
        assert_eq!(words(Lang::Fr, "/remote open --"), vec!["--bind", "--port", "--address"]);
        // An option already given is not proposed again, and an address follows --bind.
        assert_eq!(words(Lang::Fr, "/remote open --bind 0.0.0.0 --"), vec!["--port", "--address"]);
        assert_eq!(words(Lang::Fr, "/site --bind "), vec!["0.0.0.0", "127.0.0.1"]);
        assert_eq!(words(Lang::Fr, "/mode p"), vec!["plan"]);
        // Where the replacement starts: the word being typed, not the line.
        assert_eq!(propose(Lang::Fr, &[], "/remote op").0, 8);
        // An ordinary message is left alone.
        assert!(words(Lang::Fr, "explique /remote").is_empty());
    }
}
