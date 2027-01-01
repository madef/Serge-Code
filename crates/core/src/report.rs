//! The record a reporter reads: the last exchanges of a session, told from
//! its journal in the order things happened. Who spoke, what the lead asked
//! of each developer word for word, what was reviewed and checked, what
//! changed and what each role cost.

use crate::protocol::{Brief, EndReason, Event, EventKind, Usage};
use crate::provider::Message;
use serde_json::Value;
use std::collections::BTreeMap;

/// How much of the record is kept when it does not fit whole.
#[derive(Clone, Copy)]
struct Detail {
    /// Tool calls one by one, or counted by tool for each stretch of work.
    each_call: bool,
    /// The longest a text may be, in characters.
    cap: Option<usize>,
}

/// One exchange: from the start of a turn to its end.
struct Exchange<'a> {
    events: &'a [Event],
}

/// The exchanges of a journal, oldest first. The turns a reporter worked in
/// are not exchanges: a report does not report on reports.
fn exchanges(events: &[Event]) -> Vec<Exchange<'_>> {
    let mut found = Vec::new();
    let mut start = None;
    for (index, event) in events.iter().enumerate() {
        match &event.kind {
            EventKind::TurnStarted { .. } => start = Some(index),
            EventKind::TurnEnded { .. } => {
                if let Some(from) = start.take() {
                    let turn = &events[from..=index];
                    let report = turn.iter().any(|e| matches!(&e.kind, EventKind::Report { .. }) || matches!(&e.kind, EventKind::Stage { role, .. } if role == "reporter"));
                    if !report {
                        found.push(Exchange { events: turn });
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// The turn that is running, told as a report tells a finished one: what
/// the lead asked, who did what, what the reviews said. `None` when no turn
/// runs. Shortened to fit in `budget` characters.
pub fn in_progress(events: &[Event], budget: usize) -> Option<String> {
    let from = events.iter().rposition(|event| matches!(event.kind, EventKind::TurnStarted { .. }))?;
    if events[from..].iter().any(|event| matches!(event.kind, EventKind::TurnEnded { .. })) {
        return None;
    }
    let exchange = Exchange { events: &events[from..] };
    let mut text = String::new();
    for detail in [Detail { each_call: false, cap: Some(6000) }, Detail { each_call: false, cap: Some(2000) }, Detail { each_call: false, cap: Some(700) }] {
        text = tell(1, 1, &exchange, events, &mut Vec::new(), detail);
        if text.len() <= budget {
            break;
        }
    }
    Some(text)
}

/// How many exchanges a session has to report on.
pub fn count(events: &[Event]) -> usize {
    exchanges(events).len()
}

fn shorten(text: &str, cap: Option<usize>) -> String {
    let text = text.trim();
    match cap {
        Some(cap) if text.chars().count() > cap => {
            let head: String = text.chars().take(cap * 2 / 3).collect();
            let tail: String = text.chars().skip(text.chars().count() - cap / 3).collect();
            format!("{head}\n[… shortened here to fit …]\n{tail}")
        }
        _ => text.to_string(),
    }
}

fn indent(text: &str) -> String {
    text.lines().map(|line| format!("    {line}")).collect::<Vec<_>>().join("\n")
}

fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn spent(usage: &Usage, cost: Option<f64>) -> String {
    let cost = match cost {
        Some(cost) => format!("${cost:.4}"),
        None => "price unknown".to_string(),
    };
    format!("{} requests, {} input tokens ({} read from cache), {} output tokens, {cost}", usage.requests, usage.input_tokens, usage.cached_tokens, usage.output_tokens)
}

fn delegation(tasks: &[Brief], checks: &[String], criteria: &[String], detail: Detail) -> String {
    let mut text = String::new();
    for (index, task) in tasks.iter().enumerate() {
        text.push_str(&format!("  Task {} \"{}\"", index + 1, task.title));
        if !task.model.is_empty() {
            text.push_str(&format!(", given to {}", task.model));
        }
        if let Some(effort) = &task.effort {
            text.push_str(&format!(" at effort {effort}"));
        }
        if !task.files.is_empty() {
            text.push_str(&format!(", files: {}", task.files.join(", ")));
        }
        if !task.skills.is_empty() {
            text.push_str(&format!(", skills: {}", task.skills.join(", ")));
        }
        text.push_str(&format!("\n  The brief, word for word:\n{}\n", indent(&shorten(&task.brief, detail.cap))));
    }
    if !criteria.is_empty() {
        text.push_str(&format!("  What must be true at the end, said the lead:\n{}\n", criteria.iter().map(|c| format!("    - {c}")).collect::<Vec<_>>().join("\n")));
    }
    if !checks.is_empty() {
        text.push_str(&format!("  Checks the lead asked for:\n{}\n", checks.iter().map(|c| format!("    $ {c}")).collect::<Vec<_>>().join("\n")));
    }
    text
}

/// The delegations a lead made, from its conversation: journals written
/// before delegations were recorded hold only the titles of the tasks.
fn delegations_of(history: &[Message]) -> Vec<(Vec<Brief>, Vec<String>, Vec<String>)> {
    let strings = |value: &Value| -> Vec<String> { value.as_array().map(|list| list.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let mut found = Vec::new();
    for message in history {
        let Message::Assistant { tool_calls, .. } = message else {
            continue;
        };
        for call in tool_calls.iter().filter(|call| call.name == "delegate") {
            let Ok(plan) = serde_json::from_str::<Value>(&call.arguments) else {
                continue;
            };
            let tasks: Vec<Brief> = plan["tasks"]
                .as_array()
                .map(|tasks| {
                    tasks
                        .iter()
                        .map(|task| Brief {
                            title: task["title"].as_str().or(plan["title"].as_str()).unwrap_or("").to_string(),
                            brief: task["brief"].as_str().unwrap_or("").to_string(),
                            files: strings(&task["files"]),
                            model: String::new(),
                            effort: None,
                            skills: strings(&task["skills"]),
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !tasks.is_empty() {
                found.push((tasks, strings(&plan["checks"]), strings(&plan["criteria"])));
            }
        }
    }
    found
}

/// Tool calls counted by tool, for a stretch of work told in one line.
#[derive(Default)]
struct Calls {
    by_tool: BTreeMap<String, usize>,
    failed: Vec<String>,
}

impl Calls {
    fn flush(&mut self, who: &str, out: &mut String) {
        if self.by_tool.is_empty() {
            return;
        }
        let total: usize = self.by_tool.values().sum();
        let tools: Vec<String> = self.by_tool.iter().map(|(name, count)| format!("{name} ×{count}")).collect();
        out.push_str(&format!("{who} used tools {total} times: {}", tools.join(", ")));
        if !self.failed.is_empty() {
            out.push_str(&format!("; {} failed: {}", self.failed.len(), self.failed.join(" | ")));
        }
        out.push('\n');
        *self = Self::default();
    }
}

fn tell(number: usize, of: usize, exchange: &Exchange, all: &[Event], legacy: &mut Vec<(Vec<Brief>, Vec<String>, Vec<String>)>, detail: Detail) -> String {
    let events = exchange.events;
    let began = events[0].time;
    let team = events.iter().any(|e| matches!(e.kind, EventKind::Stage { .. } | EventKind::Delegated { .. }));
    let main = if team { "lead" } else { "model" };
    // A journal that records delegations also says who calls each tool.
    let recorded = events.iter().any(|e| matches!(e.kind, EventKind::Delegated { .. }));
    let mut out = format!("===== Exchange {number} of {of} =====\n");
    if let EventKind::TurnStarted { messages, model, mode } = &events[0].kind {
        out.push_str(&format!("Team: {}. Main model ({main}): {model}. Mode: {}.\n\nThe user's request:\n", if team { "yes" } else { "no, one model alone" }, if *mode == crate::protocol::Mode::Plan { "plan (reads and proposes only)" } else { "automatic" }));
        for event in all {
            if let EventKind::Queued { id, text, attachments } = &event.kind {
                if messages.contains(id) {
                    out.push_str(&format!("{}\n", indent(&shorten(text, detail.cap))));
                    for joined in attachments {
                        out.push_str(&format!("    [file joined: {} ({})]\n", joined.name, joined.media_type));
                    }
                }
            }
        }
    }
    out.push_str("\nWhat happened, in order (time since the start of the exchange):\n");
    let mut actor = main.to_string();
    let mut calls = Calls::default();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for event in &events[1..] {
        let at = format!("[{}] ", clock(event.time.saturating_sub(began)));
        // Anything but a tool call or its result closes the count of calls.
        if !matches!(event.kind, EventKind::ToolCall { .. } | EventKind::ToolResult { .. }) {
            calls.flush(&format!("{at}{actor}"), &mut out);
        }
        match &event.kind {
            EventKind::AssistantText { text } => {
                actor = main.to_string();
                out.push_str(&format!("{at}{main} says to the user:\n{}\n", indent(&shorten(text, detail.cap))));
            }
            EventKind::AgentText { role, text } => out.push_str(&format!("{at}{role} writes:\n{}\n", indent(&shorten(text, detail.cap)))),
            EventKind::ToolCall { call_id, name, summary, role } => {
                let who = match role {
                    Some(role) => role.clone(),
                    None if recorded => main.to_string(),
                    None => actor.clone(),
                };
                if who != actor {
                    calls.flush(&format!("{at}{actor}"), &mut out);
                    actor = who;
                }
                names.insert(call_id.clone(), summary.clone());
                if detail.each_call {
                    out.push_str(&format!("{at}{actor} uses {name}: {summary}\n"));
                } else {
                    *calls.by_tool.entry(name.clone()).or_default() += 1;
                }
            }
            EventKind::ToolResult { call_id, ok, summary, .. } => {
                if detail.each_call {
                    out.push_str(&format!("      → {}{summary}\n", if *ok { "" } else { "FAILED: " }));
                } else if !ok {
                    calls.failed.push(format!("{} → {summary}", names.get(call_id).cloned().unwrap_or_default()));
                }
            }
            EventKind::Delegated { tasks, checks, criteria, .. } => {
                actor = main.to_string();
                out.push_str(&format!("{at}lead hands the work to {} developer(s):\n{}", tasks.len(), delegation(tasks, checks, criteria, detail)));
            }
            EventKind::Stage { role, title, model, effort, .. } => {
                // Before delegations were recorded: found in the lead's conversation, by the title of the task.
                if !recorded && role == "developer" {
                    let bare = title.split_once(' ').filter(|(count, _)| count.contains('/')).map(|(_, rest)| rest).unwrap_or(title);
                    if let Some(position) = legacy.iter().position(|(tasks, _, _)| tasks.iter().any(|task| task.title == bare || task.title == *title)) {
                        let (tasks, checks, criteria) = legacy.remove(position);
                        out.push_str(&format!("{at}lead hands the work to {} developer(s):\n{}", tasks.len(), delegation(&tasks, &checks, &criteria, detail)));
                    }
                }
                actor = role.clone();
                out.push_str(&format!("{at}{role} starts, model {model}"));
                if let Some(effort) = effort {
                    out.push_str(&format!(", effort {effort}"));
                }
                if !title.is_empty() {
                    out.push_str(&format!(": {title}"));
                }
                out.push('\n');
            }
            EventKind::Review { approved, remarks, suggestions } => {
                out.push_str(&format!("{at}verdict of the {actor}: {}\n", if *approved { "approved" } else { "NOT approved" }));
                for remark in remarks {
                    out.push_str(&format!("    - {}\n", shorten(remark, detail.cap)));
                }
                for suggestion in suggestions {
                    out.push_str(&format!("    - suggestion, not blocking: {}\n", shorten(suggestion, detail.cap)));
                }
            }
            EventKind::Watching { watch } => out.push_str(&format!(
                "{at}watch {} set, a look every {} s{}: {}\n",
                watch.number,
                watch.every,
                watch.command.as_ref().map(|c| format!(" with $ {c}")).unwrap_or_default(),
                watch.reason
            )),
            EventKind::Woke { number, reason, .. } => out.push_str(&format!("{at}watch {number} woke the session: {reason}\n")),
            EventKind::Unwatched { number } => out.push_str(&format!("{at}watch {number} was given up\n")),
            EventKind::Check { command, ok, summary, .. } => out.push_str(&format!("{at}check $ {command} → {}\n", if *ok { "passed".to_string() } else { format!("FAILED: {summary}") })),
            EventKind::Changes { stat } => out.push_str(&format!("{at}files changed by this delegation:\n{}\n", indent(stat))),
            EventKind::Captures { pages, version, .. } => out.push_str(&format!("{at}Serge Code photographed the pages: version {version} of the session, {pages} screenshot(s)\n")),
            EventKind::Compacted { tokens } => out.push_str(&format!("{at}the conversation was too long ({tokens} tokens) and was replaced by its summary\n")),
            EventKind::Question { text, path, options, .. } => {
                out.push_str(&format!("{at}question put to the user: {text}"));
                if let Some(path) = path {
                    out.push_str(&format!(" ({})", path.display()));
                }
                if !options.is_empty() {
                    out.push_str(&format!(" [suggested: {}]", options.join(" | ")));
                }
                out.push('\n');
            }
            EventKind::Answered { allow, text, .. } => out.push_str(&match (allow, text) {
                (Some(allow), _) => format!("{at}the user {}\n", if *allow { "allowed it" } else { "refused" }),
                (None, Some(text)) => format!("{at}the user answered: {text}\n"),
                _ => format!("{at}the question was withdrawn without an answer\n"),
            }),
            EventKind::Notice { text } => out.push_str(&format!("{at}note of Serge Code: {text}\n")),
            EventKind::Interjected { text, .. } => out.push_str(&format!("{at}the user wrote while the work ran, and it was read at once: {}\n", shorten(text, detail.cap))),
            EventKind::Error { message } => out.push_str(&format!("{at}ERROR: {message}\n")),
            EventKind::ModeChanged { mode } => out.push_str(&format!("{at}the user changed the mode to {mode:?}\n")),
            EventKind::FolderChanged { cwd } => out.push_str(&format!("{at}the session now works in {}\n", cwd.display())),
            EventKind::Queued { text, .. } => out.push_str(&format!("{at}the user sent another message meanwhile, kept for the next exchange:\n{}\n", indent(&shorten(text, detail.cap)))),
            EventKind::TurnEnded { reason, usage, cost_usd, by_role } => {
                let how = match reason {
                    EndReason::Done => "finished",
                    EndReason::Stopped => "stopped by the user",
                    EndReason::Error => "ended on an error",
                    EndReason::StepLimit => "paused at the limit of steps or delegations",
                };
                out.push_str(&format!("\nEnd of the exchange: {how}, after {}.\nSpent in all: {}\n", clock(event.time.saturating_sub(began)), spent(usage, *cost_usd)));
                for role in by_role {
                    out.push_str(&format!("  - {} ({}): {}\n", role.role, role.model, spent(&role.usage, role.cost_usd)));
                }
            }
            _ => {}
        }
    }
    out
}

/// The record of the last `wanted` exchanges (0: all of them), made to fit
/// in `budget` characters, and how many it holds. `None` when the session
/// has no finished exchange. `history` is the lead's conversation.
pub fn record(events: &[Event], history: &[Message], wanted: u32, budget: usize) -> Option<(String, u32)> {
    let all = exchanges(events);
    if all.is_empty() {
        return None;
    }
    let keep = if wanted == 0 { all.len() } else { (wanted as usize).min(all.len()) };
    let chosen = &all[all.len() - keep..];
    let levels = [
        Detail { each_call: true, cap: None },
        Detail { each_call: false, cap: None },
        Detail { each_call: false, cap: Some(6000) },
        Detail { each_call: false, cap: Some(2000) },
        Detail { each_call: false, cap: Some(700) },
    ];
    let mut text = String::new();
    for (level, detail) in levels.iter().enumerate() {
        let mut legacy = delegations_of(history);
        text = chosen.iter().enumerate().map(|(index, exchange)| tell(index + 1, keep, exchange, events, &mut legacy, *detail)).collect::<Vec<_>>().join("\n");
        if level > 0 {
            let note = if detail.cap.is_some() { "tool calls are counted by tool and long texts are shortened" } else { "tool calls are counted by tool instead of listed one by one" };
            text = format!("[To fit, {note}.]\n\n{text}");
        }
        if text.len() <= budget {
            break;
        }
    }
    Some((text, keep as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Mode, RoleUsage};
    use crate::provider::ToolCall;

    fn journal(kinds: Vec<EventKind>) -> Vec<Event> {
        kinds.into_iter().enumerate().map(|(index, kind)| Event { seq: index as u64 + 1, time: 1000 * index as u64, kind }).collect()
    }

    fn ended(cost: f64) -> EventKind {
        let usage = Usage { input_tokens: 100, output_tokens: 10, requests: 2, ..Usage::default() };
        EventKind::TurnEnded { reason: EndReason::Done, usage, cost_usd: Some(cost), by_role: vec![RoleUsage { role: "lead".into(), model: "a/big".into(), usage, cost_usd: Some(cost) }] }
    }

    fn team_turn() -> Vec<EventKind> {
        vec![
            EventKind::Queued { id: 1, text: "Redo the home page, more elegant".into(), attachments: vec![] },
            EventKind::TurnStarted { messages: vec![1], model: "a/big".into(), mode: Mode::Auto },
            EventKind::ToolCall { call_id: "c1".into(), name: "read_file".into(), summary: "read index.html".into(), role: None },
            EventKind::ToolResult { call_id: "c1".into(), ok: true, summary: "40 lines".into(), tests: None },
            EventKind::Delegated {
                tasks: vec![Brief { title: "Restyle".into(), brief: "Change the colours of index.html only.".into(), files: vec!["index.html".into()], model: "a/small".into(), effort: Some("high".into()), skills: vec![] }],
                checks: vec!["test -f index.html".into()],
                criteria: vec!["The page is elegant".into()],
                steps: vec![],
                step: None,
            },
            EventKind::Stage { role: "developer".into(), title: "Restyle".into(), model: "a/small".into(), effort: Some("high".into()), at: Default::default() },
            EventKind::ToolCall { call_id: "c2".into(), name: "edit_file".into(), summary: "edit index.html".into(), role: Some("developer".into()) },
            EventKind::ToolResult { call_id: "c2".into(), ok: false, summary: "old_string not found".into(), tests: None },
            EventKind::AgentText { role: "developer".into(), text: "Colours changed.".into() },
            EventKind::Check { command: "test -f index.html".into(), ok: true, summary: String::new(), tests: None },
            EventKind::Stage { role: "reviewer".into(), title: String::new(), model: "a/small".into(), effort: None, at: Default::default() },
            EventKind::Review { approved: false, remarks: vec!["index.html: the title is cut".into()], suggestions: vec![] },
            EventKind::Changes { stat: " index.html | 4 ++--\n".into() },
            EventKind::ToolCall { call_id: "c3".into(), name: "read_file".into(), summary: "read index.html".into(), role: None },
            EventKind::AssistantText { text: "The page is restyled.".into() },
            ended(0.5),
        ]
    }

    #[test]
    fn the_record_says_who_did_what_and_what_the_lead_asked() {
        let events = journal(team_turn());
        let (text, held) = record(&events, &[], 1, 1_000_000).unwrap();
        assert_eq!(held, 1);
        for expected in [
            "Redo the home page, more elegant",
            "lead uses read_file: read index.html",
            "given to a/small at effort high",
            "Change the colours of index.html only.",
            "The page is elegant",
            "developer uses edit_file",
            "FAILED: old_string not found",
            "developer writes:",
            "verdict of the reviewer: NOT approved",
            "the title is cut",
            "index.html | 4 ++--",
            "lead says to the user",
            "- lead (a/big): 2 requests",
            "$0.5000",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        // After the delegation, a call without a role is the lead's again.
        assert!(text.rfind("lead uses read_file").unwrap() > text.find("files changed").unwrap());
    }

    #[test]
    fn only_the_last_exchanges_are_told_and_reports_are_not_exchanges() {
        let mut kinds = vec![
            EventKind::Queued { id: 1, text: "first request".into(), attachments: vec![] },
            EventKind::TurnStarted { messages: vec![1], model: "a/big".into(), mode: Mode::Auto },
            EventKind::AssistantText { text: "first answer".into() },
            ended(0.1),
            EventKind::Queued { id: 2, text: "second request".into(), attachments: vec![] },
            EventKind::TurnStarted { messages: vec![2], model: "a/big".into(), mode: Mode::Auto },
            EventKind::AssistantText { text: "second answer".into() },
            ended(0.2),
        ];
        kinds.extend([
            EventKind::TurnStarted { messages: vec![], model: "a/big".into(), mode: Mode::Auto },
            EventKind::Stage { role: "reporter".into(), title: String::new(), model: "a/big".into(), effort: None, at: Default::default() },
            EventKind::Report { text: "an earlier report".into(), model: "a/big".into(), exchanges: 1 },
            ended(0.3),
        ]);
        let events = journal(kinds);
        assert_eq!(count(&events), 2);
        let (last, held) = record(&events, &[], 1, 1_000_000).unwrap();
        assert!(held == 1 && last.contains("second request") && !last.contains("first request") && !last.contains("an earlier report"));
        let (both, held) = record(&events, &[], 0, 1_000_000).unwrap();
        assert!(held == 2 && both.contains("first answer") && both.contains("Exchange 2 of 2"));
        assert_eq!(record(&events, &[], 7, 1_000_000).unwrap().1, 2);
        assert!(record(&journal(vec![EventKind::Notice { text: "x".into() }]), &[], 1, 1000).is_none());
    }

    #[test]
    fn a_record_too_long_counts_the_calls_and_shortens_the_texts() {
        let mut kinds = vec![EventKind::Queued { id: 1, text: "go".into(), attachments: vec![] }, EventKind::TurnStarted { messages: vec![1], model: "a/big".into(), mode: Mode::Auto }];
        for index in 0..300 {
            kinds.push(EventKind::ToolCall { call_id: format!("c{index}"), name: "read_file".into(), summary: format!("read file-number-{index}.txt"), role: None });
            kinds.push(EventKind::ToolResult { call_id: format!("c{index}"), ok: index != 7, summary: "12 lines".into(), tests: None });
        }
        kinds.push(EventKind::AssistantText { text: "word ".repeat(4000) });
        kinds.push(ended(0.1));
        let events = journal(kinds);
        let (text, _) = record(&events, &[], 1, 8000).unwrap();
        assert!(text.len() <= 8000, "{}", text.len());
        assert!(text.contains("model used tools 300 times: read_file ×300; 1 failed: read file-number-7.txt"));
        assert!(text.contains("shortened here to fit"));
    }

    #[test]
    fn an_older_journal_takes_the_briefs_from_the_lead_s_conversation() {
        let events = journal(vec![
            EventKind::Queued { id: 1, text: "Fix it".into(), attachments: vec![] },
            EventKind::TurnStarted { messages: vec![1], model: "a/big".into(), mode: Mode::Auto },
            EventKind::Stage { role: "developer".into(), title: "1/2 Fix the total".into(), model: "a/small".into(), effort: None, at: Default::default() },
            EventKind::ToolCall { call_id: "c".into(), name: "edit_file".into(), summary: "edit a.py".into(), role: None },
            EventKind::Stage { role: "developer".into(), title: "2/2 Test it".into(), model: "a/small".into(), effort: None, at: Default::default() },
            ended(0.1),
        ]);
        let plan = r#"{"tasks":[{"title":"Fix the total","brief":"Sum the lines in a.py."},{"title":"Test it","brief":"Add a test."}],"criteria":["the total is right"]}"#;
        let history = vec![Message::assistant("", vec![ToolCall { id: "d".into(), name: "delegate".into(), arguments: plan.into() }])];
        let (text, _) = record(&events, &history, 1, 1_000_000).unwrap();
        assert!(text.contains("Sum the lines in a.py.") && text.contains("Add a test.") && text.contains("the total is right"));
        assert_eq!(text.matches("lead hands the work").count(), 1);
        // Without a role on the call, the one who started last is the one who calls.
        assert!(text.contains("developer uses edit_file"));
    }
}
