//! Turns the events of a session into lines for a terminal: a conversation,
//! with the detail of the work kept quiet.

use serge_code_core::i18n::{dollars, number, t, Lang, Msg};
use serge_code_core::protocol::{EndReason, EventKind, Mode, ServerMessage, Usage};
use std::collections::VecDeque;

/// A question that waits for its answer.
struct Asked {
    id: u64,
    /// The answers the model suggests; none at all for an authorization.
    choices: Option<Vec<String>>,
    /// What a line-by-line terminal shows for it.
    shown: Vec<String>,
    text: String,
}

/// How the quiet lines and the errors are marked.
#[derive(Clone, Copy, PartialEq)]
pub enum Paint {
    /// Nothing: text for a pipe or a file.
    Plain,
    /// Escape sequences, for a terminal written to line by line.
    Ansi,
    /// The marks of the full-screen console, which draws them itself.
    Tags,
}

pub struct Renderer {
    lang: Lang,
    paint: Paint,
    /// The model of the turn under way or of the last one.
    pub model: Option<String>,
    /// What the model last answered, whole: for `/copy`.
    pub last_answer: String,
    /// Text received but not yet ended by a line break.
    partial: String,
    streamed: bool,
    /// Messages typed on this screen, not to be echoed back.
    own: VecDeque<String>,
    /// Events up to this number are a replay of the past.
    pub replay_until: u64,
    pub last_seq: u64,
    pub working: bool,
    pub queued: Vec<u64>,
    pub mode: Mode,
    pub total: Usage,
    pub cost: f64,
    pub cost_unknown: bool,
    /// What the running turn spent so far, by role and model: already in
    /// `cost`, and replaced by the account the end of the turn gives.
    turn_spent: Vec<(String, String, f64)>,
    /// A question waiting for an answer on this screen, and its suggested
    /// answers. No suggestion list at all: it asks for a yes or a no.
    pub question: Option<(u64, Option<Vec<String>>)>,
    /// Every question still waiting, oldest first, with what was shown for
    /// it: two developers may ask at the same time, and a session may be
    /// loaded while it waits for an answer.
    waiting: Vec<Asked>,
    /// Address of the follow-up site, as this screen must show it.
    pub site: Option<String>,
    /// How far the command that runs right now is, by the tests it counts.
    pub progress: Option<String>,
}

/// "12 s", "1 min 12", "2 h 05".
pub fn lasted(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min {:02}", s / 60, s % 60),
        s => format!("{} h {:02}", s / 3600, s % 3600 / 60),
    }
}

/// "42 / 300 · 1 échec": the count of tests a command printed.
pub fn tests_line(lang: Lang, tests: &serge_code_core::protocol::Tally) -> String {
    let mut line = match tests.total {
        Some(total) => format!("{} / {total}", tests.done),
        None => format!("{} tests", tests.done),
    };
    if tests.failed > 0 {
        line.push_str(&match (lang, tests.failed) {
            (Lang::Fr, 1) => " · 1 échec".to_string(),
            (Lang::Fr, n) => format!(" · {n} échecs"),
            (Lang::En, n) => format!(" · {n} failed"),
        });
    }
    line
}

impl Renderer {
    pub fn new(lang: Lang, color: bool) -> Self {
        Self::painted(lang, if color { Paint::Ansi } else { Paint::Plain })
    }

    pub fn painted(lang: Lang, paint: Paint) -> Self {
        Self {
            lang,
            paint,
            model: None,
            last_answer: String::new(),
            partial: String::new(),
            streamed: false,
            own: VecDeque::new(),
            replay_until: 0,
            last_seq: 0,
            working: false,
            queued: Vec::new(),
            mode: Mode::Auto,
            total: Usage::default(),
            cost: 0.0,
            cost_unknown: false,
            turn_spent: Vec::new(),
            question: None,
            waiting: Vec::new(),
            site: None,
            progress: None,
        }
    }

    /// After a reconnection: text that was being streamed will come back
    /// whole in the journal, so the half-written line is dropped.
    pub fn resync(&mut self) {
        self.partial.clear();
        self.streamed = false;
        self.own.clear();
    }

    pub fn sent(&mut self, text: &str) {
        self.own.push_back(text.to_string());
    }

    fn dim(&self, text: &str) -> String {
        match self.paint {
            Paint::Ansi => format!("\x1b[2m{text}\x1b[0m"),
            Paint::Tags => format!("{}{text}", crate::tui::DIM),
            Paint::Plain => text.to_string(),
        }
    }

    fn red(&self, text: &str) -> String {
        match self.paint {
            Paint::Ansi => format!("\x1b[31m{text}\x1b[0m"),
            Paint::Tags => format!("{}{text}", crate::tui::ERROR),
            Paint::Plain => text.to_string(),
        }
    }

    /// The text being written by the model, not yet ended by a line break.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    fn role(&self, role: &str) -> String {
        match role {
            "lead" => t(self.lang, Msg::RoleLead).to_string(),
            "developer" => t(self.lang, Msg::RoleDeveloper).to_string(),
            "reviewer" => t(self.lang, Msg::RoleReviewer).to_string(),
            "integrator" => t(self.lang, Msg::RoleIntegrator).to_string(),
            "reporter" => t(self.lang, Msg::RoleReporter).to_string(),
            other => other.to_string(),
        }
    }

    fn flush(&mut self, out: &mut Vec<String>) {
        if !self.partial.is_empty() {
            out.push(std::mem::take(&mut self.partial));
        }
    }

    /// The count of tests of a command that ended, and the ones that failed.
    fn tests(&self, tests: &serge_code_core::protocol::Tally, indent: &str) -> Vec<String> {
        let mut lines = vec![self.dim(&format!("{indent}{}", tests_line(self.lang, tests)))];
        lines.extend(tests.failures.iter().map(|name| self.dim(&format!("{indent}  ✗ {name}"))));
        let unnamed = tests.failed.saturating_sub(tests.failures.len() as u64);
        if unnamed > 0 && !tests.failures.is_empty() {
            lines.push(self.dim(&format!("{indent}  … +{unnamed}")));
        }
        lines
    }

    /// What the running turn cost so far, one line per role; empty between turns.
    pub fn turn_cost_lines(&self) -> Vec<String> {
        self.turn_spent.iter().map(|(role, model, cost)| format!("    {} · {model} · {}", self.role(role), dollars(self.lang, *cost))).collect()
    }

    pub fn cost_line(&self) -> String {
        let cost = if self.cost_unknown { t(self.lang, Msg::CostUnknown).to_string() } else { dollars(self.lang, self.cost) };
        format!(
            "{} {} · {} {} ({} {}) · {} {}",
            t(self.lang, Msg::CostTotal),
            cost,
            number(self.lang, self.total.input_tokens),
            t(self.lang, Msg::TokensIn),
            number(self.lang, self.total.cached_tokens),
            t(self.lang, Msg::TokensCached),
            number(self.lang, self.total.output_tokens),
            t(self.lang, Msg::TokensOut),
        )
    }

    /// The lines to print for one message of the service.
    /// A question that no longer waits: answered, withdrawn, or refused by the service.
    pub fn forget_question(&mut self, id: u64) {
        self.waiting.retain(|asked| asked.id != id);
        self.question = self.waiting.first().map(|asked| (asked.id, asked.choices.clone()));
    }

    /// The question that waits first: its text and its suggested answers
    /// (none at all for an authorization).
    pub fn asked(&self) -> Option<(String, Option<Vec<String>>)> {
        self.waiting.first().map(|asked| (asked.text.clone(), asked.choices.clone()))
    }

    /// The questions that were waiting when a session was loaded, shown
    /// again as they would have been live: they can be answered from here.
    pub fn questions_again(&self) -> Vec<String> {
        self.waiting.iter().flat_map(|asked| asked.shown.clone()).collect()
    }

    pub fn handle(&mut self, message: &ServerMessage) -> Vec<String> {
        let mut out = self.handle_one(message);
        // The last line of what a loaded session had already lived: what it
        // still asks is put again, as a question one can answer.
        if let ServerMessage::Event { event, .. } = message {
            if self.replay_until > 0 && event.seq == self.replay_until {
                out.extend(self.questions_again());
            }
        }
        out
    }

    fn handle_one(&mut self, message: &ServerMessage) -> Vec<String> {
        let mut out = Vec::new();
        let event = match message {
            ServerMessage::Reply { .. } => return out,
            ServerMessage::Delta { text, .. } => {
                self.streamed = true;
                self.partial.push_str(text);
                while let Some(end) = self.partial.find('\n') {
                    let line: String = self.partial.drain(..=end).collect();
                    out.push(line.trim_end_matches('\n').to_string());
                }
                return out;
            }
            ServerMessage::Progress { command, tests, seconds, .. } => {
                self.progress = Some(format!("$ {command} · {} · {}", tests_line(self.lang, tests), lasted(*seconds)));
                return out;
            }
            // Told by the console, whatever session is on the screen.
            ServerMessage::Notification { .. } => return out,
            ServerMessage::Event { event, .. } => event,
        };
        self.last_seq = self.last_seq.max(event.seq);
        if matches!(event.kind, EventKind::ToolResult { .. } | EventKind::Check { .. } | EventKind::TurnEnded { .. }) {
            self.progress = None;
        }
        let replay = event.seq <= self.replay_until;
        match &event.kind {
            EventKind::SessionCreated { .. } | EventKind::TitleChanged { .. } => {}
            EventKind::Question { id, text, path, options } => {
                self.flush(&mut out);
                let (choices, shown) = match path {
                    Some(path) => (None, vec![format!("{}\n  {}\n{}", t(self.lang, Msg::AskWrite), path.display(), t(self.lang, Msg::AskWriteHow))]),
                    None => {
                        let mut shown = vec![format!("❓ {text}")];
                        shown.extend(options.iter().enumerate().map(|(index, option)| format!("  {}. {option}", index + 1)));
                        shown.push(self.dim(t(self.lang, Msg::AskAnswerHow)));
                        (Some(options.clone()), shown)
                    }
                };
                if replay {
                    out.push(self.dim(&format!("? {text}")));
                } else {
                    out.extend(shown.clone());
                }
                // The full-screen console shows the answers in a panel of their
                // own: the conversation keeps the question alone.
                let asked = match path {
                    Some(path) => format!("{} {}", t(self.lang, Msg::AskWrite), path.display()),
                    None => text.clone(),
                };
                if self.paint == Paint::Tags && !replay {
                    out.truncate(out.len() - shown.len());
                    out.push(format!("{}? {asked}", crate::tui::TITLE));
                }
                self.waiting.push(Asked { id: *id, choices, shown, text: asked });
                self.question = self.waiting.first().map(|asked| (asked.id, asked.choices.clone()));
            }
            EventKind::Answered { id, allow, text } => {
                self.forget_question(*id);
                match (allow, text) {
                    (Some(allow), _) => out.push(self.dim(t(self.lang, if *allow { Msg::Answered } else { Msg::Refused }))),
                    (None, Some(text)) => out.push(self.dim(&format!("→ {text}"))),
                    // Withdrawn: the work stopped before anyone answered.
                    _ => {}
                }
            }
            EventKind::Compacted { tokens } => out.push(self.dim(&format!("⇣ {} {}", t(self.lang, Msg::Compacted), number(self.lang, *tokens)))),
            EventKind::FolderChanged { cwd } => out.push(self.dim(&format!("{} {}", t(self.lang, Msg::FolderNow), cwd.display()))),
            EventKind::Captures { path, pages, version } => {
                let base = self.site.clone().unwrap_or_default();
                out.push(format!("{} V{version} · {pages} · {base}{path}", t(self.lang, Msg::CapturesReady)));
            }
            // Sent while the work runs: it is read at once, it does not wait in the queue.
            EventKind::Interjected { text, .. } => {
                let mine = !replay && self.own.front().map(|own| own == text).unwrap_or(false);
                if mine {
                    self.own.pop_front();
                } else {
                    out.push(format!("› {text}"));
                }
            }
            EventKind::Queued { id, text, attachments } => {
                for joined in attachments {
                    out.push(self.dim(&format!("  📎 {} ({}, {})", joined.name, joined.media_type, number(self.lang, joined.size))));
                }
                self.queued.push(*id);
                let mine = !replay && self.own.front().map(|own| own == text).unwrap_or(false);
                if mine {
                    self.own.pop_front();
                } else {
                    for (index, line) in text.lines().enumerate() {
                        // The full-screen console shows a message the same way whoever typed it.
                        out.push(match self.paint {
                            Paint::Tags => format!("{}{line}", crate::tui::USER),
                            _ => self.dim(&format!("{} {line}", if index == 0 { "›" } else { " " })),
                        });
                    }
                    if !replay {
                        out.push(self.dim(&format!("  ({})", t(self.lang, Msg::FromAnotherScreen))));
                    }
                }
            }
            EventKind::Unqueued { id } => {
                self.queued.retain(|q| q != id);
                out.push(self.dim(&format!("  #{id} : {}", t(self.lang, Msg::Unqueued))));
            }
            EventKind::TurnStarted { messages, model, mode } => {
                self.queued.retain(|q| !messages.contains(q));
                self.working = true;
                self.mode = *mode;
                self.model = Some(model.clone());
                self.turn_spent.clear();
                self.last_answer.clear();
                let plan = if *mode == Mode::Plan { " · plan" } else { "" };
                out.push(self.dim(&format!("▶ {model}{plan}")));
            }
            EventKind::AssistantText { text } => {
                self.last_answer = text.clone();
                if self.streamed {
                    self.flush(&mut out);
                    self.streamed = false;
                } else {
                    out.extend(text.lines().map(str::to_string));
                }
            }
            EventKind::ToolCall { summary, .. } => {
                self.flush(&mut out);
                out.push(self.dim(&format!("  · {summary}")));
            }
            EventKind::ToolResult { ok, summary, tests, .. } => {
                if !ok {
                    out.push(self.dim(&format!("    ✗ {summary}")));
                }
                if let Some(tests) = tests {
                    out.extend(self.tests(tests, "    "));
                }
            }
            EventKind::Watching { watch } => {
                self.flush(&mut out);
                let every = lasted(watch.every);
                let how = match (&watch.command, self.lang) {
                    (Some(command), Lang::Fr) => format!("$ {command} · toutes les {every}"),
                    (Some(command), Lang::En) => format!("$ {command} · every {every}"),
                    (None, Lang::Fr) => format!("réveil dans {every}"),
                    (None, Lang::En) => format!("wakes in {every}"),
                };
                out.push(self.dim(&format!("  ◷ watch {} · {how} · {}", watch.number, watch.reason)));
            }
            EventKind::Woke { number, reason, output } => {
                self.flush(&mut out);
                out.push(self.dim(&format!("◷ watch {number} · {} · {reason}", if self.lang == Lang::Fr { "réveil" } else { "woke" })));
                if let Some(output) = output.as_ref().filter(|o| !o.trim().is_empty()) {
                    out.push(self.dim(&format!("    {output}")));
                }
            }
            EventKind::Unwatched { number } => out.push(self.dim(&format!("  ◷ watch {number} · {}", if self.lang == Lang::Fr { "abandonnée" } else { "given up" }))),
            EventKind::Stage { role, title, model, effort, at } => {
                self.flush(&mut out);
                let mut line = format!("◆ {} · {model}", self.role(role));
                if let Some(effort) = effort {
                    line.push_str(&format!(" ({effort})"));
                }
                // The place says a correction better than its title does.
                if !title.is_empty() && !(at.round.is_some() && title.starts_with("fix ")) {
                    line.push_str(&format!(" · {title}"));
                }
                for part in place(self.lang, role, at) {
                    line.push_str(&format!(" · {part}"));
                }
                out.push(self.dim(&line));
            }
            EventKind::Delegated { tasks, steps, step, .. } => {
                self.flush(&mut out);
                // The lead's plan, with where the work is in it.
                for (index, title) in steps.iter().enumerate() {
                    let number = index as u32 + 1;
                    let mark = match step {
                        Some(step) if number < *step => "✓",
                        Some(step) if number == *step => "▶",
                        _ => " ",
                    };
                    out.push(self.dim(&format!("  {mark} {number}. {title}")));
                }
                // What the lead asks of each developer: the start of the brief, the whole is for /report.
                for task in tasks {
                    let brief: String = task.brief.split_whitespace().collect::<Vec<_>>().join(" ");
                    let short: String = brief.chars().take(200).collect();
                    out.push(self.dim(&format!("  ⇢ {} : {short}{}", task.title, if brief.chars().count() > 200 { "…" } else { "" })));
                }
            }
            EventKind::Changes { stat } => out.extend(stat.lines().filter(|l| !l.trim().is_empty()).map(|line| self.dim(&format!("   {line}")))),
            EventKind::Report { text, exchanges, .. } => {
                // The report is what /copy takes: it is made to be passed on.
                self.last_answer = text.clone();
                if self.streamed {
                    self.flush(&mut out);
                    self.streamed = false;
                } else {
                    out.extend(text.lines().map(str::to_string));
                }
                out.push(self.dim(&format!("  {} · {exchanges} {}", t(self.lang, Msg::ReportTitle), t(self.lang, Msg::ReportOf))));
            }
            // What a reporter writes before it looks something up was shown as it came.
            EventKind::AgentText { role, .. } if role == "reporter" && self.streamed => {
                self.flush(&mut out);
                self.streamed = false;
            }
            EventKind::AgentText { text, .. } => {
                // Detail of the work, not conversation: one line is enough.
                if let Some(line) = text.lines().find(|l| !l.trim().is_empty()) {
                    let short: String = line.chars().take(160).collect();
                    out.push(self.dim(&format!("    {short}")));
                }
            }
            EventKind::Review { approved, remarks, suggestions } => {
                if *approved {
                    out.push(self.dim(&format!("  ✓ {}", t(self.lang, Msg::ReviewOk))));
                } else {
                    out.push(self.dim(&format!("  ✗ {}", t(self.lang, Msg::ReviewRemarks))));
                    for remark in remarks {
                        let short: String = remark.lines().next().unwrap_or("").chars().take(200).collect();
                        out.push(self.dim(&format!("    - {short}")));
                    }
                }
                for suggestion in suggestions {
                    let short: String = suggestion.lines().next().unwrap_or("").chars().take(200).collect();
                    out.push(self.dim(&format!("    ~ {short}")));
                }
            }
            EventKind::Check { command, ok, summary, tests } => {
                let line = if *ok { format!("  ✓ $ {command}") } else { format!("  ✗ $ {command} — {summary}") };
                out.push(self.dim(&line));
                if let Some(tests) = tests {
                    out.extend(self.tests(tests, "    "));
                }
            }
            EventKind::TurnEnded { reason, usage, cost_usd, by_role } => {
                // Whatever the journal says, a turn that ended waits for nothing.
                self.waiting.clear();
                self.question = None;
                self.flush(&mut out);
                self.streamed = false;
                self.working = false;
                self.total.add(usage);
                // The requests were counted as they came: the account of the turn replaces them.
                self.cost -= self.turn_spent.drain(..).map(|(_, _, cost)| cost).sum::<f64>();
                match cost_usd {
                    Some(cost) => self.cost += cost,
                    None if usage.requests > 0 => self.cost_unknown = true,
                    None => {}
                }
                let label = t(self.lang, match reason {
                    EndReason::Done => Msg::EndDone,
                    EndReason::Stopped => Msg::EndStopped,
                    EndReason::Error => Msg::EndError,
                    EndReason::StepLimit => Msg::EndStepLimit,
                });
                let cost = match cost_usd {
                    Some(cost) => dollars(self.lang, *cost),
                    None => t(self.lang, Msg::CostUnknown).to_string(),
                };
                out.push(self.dim(&format!(
                    "■ {label} · {} {} ({} {}) · {} {} · {cost}",
                    number(self.lang, usage.input_tokens),
                    t(self.lang, Msg::TokensIn),
                    number(self.lang, usage.cached_tokens),
                    t(self.lang, Msg::TokensCached),
                    number(self.lang, usage.output_tokens),
                    t(self.lang, Msg::TokensOut),
                )));
                if by_role.len() > 1 {
                    for entry in by_role {
                        let cost = match entry.cost_usd {
                            Some(cost) => dollars(self.lang, cost),
                            None => t(self.lang, Msg::CostUnknown).to_string(),
                        };
                        out.push(self.dim(&format!("    {} · {} · {cost}", self.role(&entry.role), entry.model)));
                    }
                }
            }
            EventKind::Spent { role, model, cost_usd, .. } => match cost_usd {
                Some(cost) => {
                    self.cost += cost;
                    match self.turn_spent.iter_mut().find(|(r, m, _)| r == role && m == model) {
                        Some(entry) => entry.2 += cost,
                        None => self.turn_spent.push((role.clone(), model.clone(), *cost)),
                    }
                }
                None => self.cost_unknown = true,
            },
            EventKind::ModeChanged { mode } => {
                self.mode = *mode;
                let name = if *mode == Mode::Plan { "plan" } else { "auto" };
                out.push(self.dim(&format!("{} {name}", t(self.lang, Msg::ModeIs))));
            }
            EventKind::Notice { text } => out.push(self.dim(text)),
            EventKind::Error { message } => {
                self.flush(&mut out);
                out.push(self.red(&format!("{} {message}", t(self.lang, Msg::Error))));
            }
        }
        out
    }
}

/// Where a stage stands, in words: the step of the plan, the reading or
/// the correction. The task is already in the title ("2/3 …").
pub fn place(lang: Lang, role: &str, at: &serge_code_core::protocol::Place) -> Vec<String> {
    let fr = lang == Lang::Fr;
    let mut parts = Vec::new();
    if let (Some(step), Some(steps)) = (at.step, at.steps) {
        parts.push(format!("{} {step}/{steps}", if fr { "étape" } else { "step" }));
    }
    if let Some(round) = at.round {
        let of = at.rounds.map(|rounds| format!("/{rounds}")).unwrap_or_default();
        parts.push(match (role, fr) {
            ("reviewer", true) => format!("relecture {round}{of}"),
            ("reviewer", false) => format!("reading {round}{of}"),
            (_, true) => format!("correction {round}"),
            (_, false) => format!("fix {round}"),
        });
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serge_code_core::protocol::Event;

    fn event(seq: u64, kind: EventKind) -> ServerMessage {
        ServerMessage::Event { session: "s".into(), event: Event { seq, time: 0, kind } }
    }

    fn delta(text: &str) -> ServerMessage {
        ServerMessage::Delta { session: "s".into(), text: text.into() }
    }

    #[test]
    fn streamed_text_is_not_printed_twice() {
        let mut r = Renderer::new(Lang::En, false);
        assert_eq!(r.handle(&delta("Hello\nwor")), ["Hello"]);
        assert!(r.handle(&delta("ld")).is_empty());
        assert_eq!(r.handle(&event(1, EventKind::AssistantText { text: "Hello\nworld".into() })), ["world"]);
        // Without stream (a replay), the full text is printed.
        assert_eq!(r.handle(&event(2, EventKind::AssistantText { text: "Again".into() })), ["Again"]);
    }

    #[test]
    fn own_messages_are_not_echoed_but_others_are() {
        let mut r = Renderer::new(Lang::En, false);
        r.sent("mine");
        assert!(r.handle(&event(1, EventKind::Queued { id: 1, text: "mine".into(), attachments: vec![] })).is_empty());
        let other = r.handle(&event(2, EventKind::Queued { id: 2, text: "theirs".into(), attachments: vec![] }));
        assert_eq!(other[0], "› theirs");
        assert_eq!(r.queued, [1, 2]);
        r.handle(&event(3, EventKind::TurnStarted { messages: vec![1, 2], model: "m".into(), mode: Mode::Auto }));
        assert!(r.queued.is_empty() && r.working);
    }

    #[test]
    fn the_cost_grows_while_the_turn_runs_and_is_not_counted_twice() {
        let mut r = Renderer::new(Lang::Fr, false);
        r.handle(&event(1, EventKind::TurnStarted { messages: vec![1], model: "m".into(), mode: Mode::Auto }));
        let usage = Usage { input_tokens: 100, output_tokens: 10, requests: 1, ..Usage::default() };
        let spent = |role: &str, cost| EventKind::Spent { role: role.into(), model: "p/m".into(), usage, cost_usd: Some(cost) };
        assert!(r.handle(&event(2, spent("lead", 0.5))).is_empty());
        r.handle(&event(3, spent("developer", 0.25)));
        r.handle(&event(4, spent("developer", 0.25)));
        assert!((r.cost - 1.0).abs() < 1e-9);
        assert_eq!(r.turn_cost_lines(), ["    chef d'équipe · p/m · 0,50 $", "    développeur · p/m · 0,50 $"]);
        r.handle(&event(5, EventKind::TurnEnded { reason: EndReason::Done, usage, cost_usd: Some(1.01), by_role: Vec::new() }));
        assert!((r.cost - 1.01).abs() < 1e-9);
        assert!(r.turn_cost_lines().is_empty());
    }

    #[test]
    fn the_end_of_a_turn_shows_its_cost() {
        let mut r = Renderer::new(Lang::Fr, false);
        let usage = Usage { input_tokens: 12000, cached_tokens: 8000, output_tokens: 300, requests: 2, ..Usage::default() };
        let lines = r.handle(&event(1, EventKind::TurnEnded { reason: EndReason::Done, usage, cost_usd: Some(0.0042), by_role: Vec::new() }));
        assert_eq!(lines, ["■ terminé · 12\u{202f}000 jetons en entrée (8\u{202f}000 en cache) · 300 en sortie · 0,0042 $"]);
        assert!(!r.working);
        assert!(r.cost_line().contains("0,0042 $"));
    }

    #[test]
    fn the_team_shows_as_quiet_stages() {
        let mut r = Renderer::new(Lang::Fr, false);
        let stage = EventKind::Stage { role: "developer".into(), title: "1/2 Corriger le total".into(), model: "mistral/mistral-5-flash".into(), effort: Some("high".into()), at: Default::default() };
        assert_eq!(r.handle(&event(1, stage)), ["◆ développeur · mistral/mistral-5-flash (high) · 1/2 Corriger le total"]);
        assert_eq!(r.handle(&event(2, EventKind::AgentText { role: "developer".into(), text: "\nChanged a.py.\nRan tests.".into() })), ["    Changed a.py."]);
        assert_eq!(r.handle(&event(3, EventKind::Check { command: "make test".into(), ok: false, summary: "exit 2".into(), tests: None })), ["  ✗ $ make test — exit 2"]);
        // The plan of the lead, then where each stage stands in it.
        let at = serge_code_core::protocol::Place { step: Some(2), steps: Some(3), round: Some(2), rounds: Some(3), ..Default::default() };
        let handed = EventKind::Delegated { tasks: vec![], checks: vec![], criteria: vec![], steps: vec!["Modèle".into(), "Recherche".into(), "Affichage".into()], step: Some(2) };
        assert_eq!(r.handle(&event(10, handed)), ["  ✓ 1. Modèle", "  ▶ 2. Recherche", "    3. Affichage"]);
        let reading = EventKind::Stage { role: "reviewer".into(), title: String::new(), model: "m".into(), effort: None, at: at.clone() };
        assert!(r.handle(&event(11, reading))[0].ends_with("· étape 2/3 · relecture 2/3"));
        let fixing = EventKind::Stage { role: "developer".into(), title: "fix 2".into(), model: "m".into(), effort: None, at };
        assert!(r.handle(&event(12, fixing))[0].ends_with("· m · étape 2/3 · correction 2"));
        let review = r.handle(&event(4, EventKind::Review { approved: false, remarks: vec!["a.py: off by one".into()], suggestions: vec![] }));
        assert_eq!(review, ["  ✗ relecture : à reprendre", "    - a.py: off by one"]);
        assert_eq!(r.handle(&event(5, EventKind::Review { approved: true, remarks: vec![], suggestions: vec!["a.py: a test of the empty list would help".into()] })), ["  ✓ relecture : accord", "    ~ a.py: a test of the empty list would help"]);
    }

    #[test]
    fn questions_survive_a_load_and_do_not_outlive_their_turn() {
        let mut r = Renderer::new(Lang::En, false);
        // Two developers ask at the same time: both stay answerable, oldest first.
        r.handle(&event(1, EventKind::Question { id: 1, text: "x".into(), path: Some("/srv/a".into()), options: vec![] }));
        r.handle(&event(2, EventKind::Question { id: 2, text: "x".into(), path: Some("/srv/b".into()), options: vec![] }));
        assert_eq!(r.question, Some((1, None)));
        r.handle(&event(3, EventKind::Answered { id: 1, allow: Some(true), text: None }));
        assert_eq!(r.question, Some((2, None)));
        // Withdrawn by the service when the work stops.
        r.handle(&event(4, EventKind::Answered { id: 2, allow: None, text: None }));
        assert!(r.question.is_none());

        // A session loaded while it asks: the question is shown again at the end of the replay.
        let mut r = Renderer::new(Lang::En, false);
        r.replay_until = 6;
        r.handle(&event(5, EventKind::Question { id: 3, text: "Blue or red?".into(), path: None, options: vec![] }));
        let last = r.handle(&event(6, EventKind::ToolCall { call_id: "c".into(), name: "x".into(), summary: "y".into(), role: None }));
        assert!(last.iter().any(|line| line.contains("Blue or red?")), "{last:?}");
        assert_eq!(r.question, Some((3, Some(vec![]))));
        // A turn that ended waits for nothing, whatever was left.
        r.handle(&event(7, EventKind::TurnEnded { reason: EndReason::Stopped, usage: Usage::default(), cost_usd: None, by_role: Vec::new() }));
        assert!(r.question.is_none());
    }

    #[test]
    fn a_question_of_the_model_waits_for_an_answer() {
        let mut r = Renderer::new(Lang::Fr, false);
        let asked = r.handle(&event(1, EventKind::Question { id: 4, text: "Bleu ou rouge ?".into(), path: None, options: vec!["bleu".into(), "rouge".into()] }));
        assert_eq!(asked[..3], ["❓ Bleu ou rouge ?", "  1. bleu", "  2. rouge"]);
        assert_eq!(r.question, Some((4, Some(vec!["bleu".to_string(), "rouge".to_string()]))));
        assert_eq!(r.handle(&event(2, EventKind::Answered { id: 4, allow: None, text: Some("rouge".into()) })), ["→ rouge"]);
        assert!(r.question.is_none());
        // An authorization asks for a yes or a no.
        r.handle(&event(3, EventKind::Question { id: 5, text: "x".into(), path: Some("/srv/app".into()), options: vec![] }));
        assert_eq!(r.question, Some((5, None)));
    }

    #[test]
    fn a_failed_tool_shows_but_a_successful_one_stays_quiet() {
        let mut r = Renderer::new(Lang::En, false);
        assert_eq!(r.handle(&event(1, EventKind::ToolCall { call_id: "c".into(), name: "grep".into(), summary: "grep x".into(), role: None })), ["  · grep x"]);
        assert!(r.handle(&event(2, EventKind::ToolResult { call_id: "c".into(), ok: true, summary: "3 matches".into(), tests: None })).is_empty());
        assert_eq!(r.handle(&event(3, EventKind::ToolResult { call_id: "c".into(), ok: false, summary: "exit 1".into(), tests: None })), ["    ✗ exit 1"]);
    }

    #[test]
    fn a_report_is_shown_once_and_is_what_copy_takes() {
        let mut r = Renderer::new(Lang::En, false);
        r.handle(&event(1, EventKind::TurnStarted { messages: vec![], model: "m".into(), mode: Mode::Auto }));
        // What the reporter says before looking something up came as it was written.
        assert_eq!(r.handle(&delta("Let me check.")), Vec::<String>::new());
        assert_eq!(r.handle(&event(2, EventKind::AgentText { role: "reporter".into(), text: "Let me check.".into() })), ["Let me check."]);
        assert_eq!(r.handle(&delta("# Report\nAll good.")), ["# Report"]);
        let shown = r.handle(&event(3, EventKind::Report { text: "# Report\nAll good.".into(), model: "m".into(), exchanges: 2 }));
        assert_eq!(shown[0], "All good.");
        assert!(shown[1].contains("2 exchange(s) read"));
        assert_eq!(r.last_answer, "# Report\nAll good.");
        // Replayed from the journal, without the text having streamed: printed whole.
        let mut again = Renderer::new(Lang::En, false);
        assert_eq!(again.handle(&event(1, EventKind::Report { text: "# Report\nAll good.".into(), model: "m".into(), exchanges: 1 }))[..2], ["# Report", "All good."]);
    }

    #[test]
    fn the_tests_of_a_command_show_while_it_runs_and_at_its_end() {
        use serge_code_core::protocol::Tally;
        let mut r = Renderer::new(Lang::En, false);
        r.handle(&ServerMessage::Progress { session: "s".into(), command: "cargo test".into(), tests: Tally { done: 42, total: Some(300), failed: 1, failures: vec![] }, seconds: 72 });
        assert_eq!(r.progress.as_deref(), Some("$ cargo test · 42 / 300 · 1 failed · 1 min 12"));
        let tests = Some(Tally { done: 300, total: Some(300), failed: 1, failures: vec!["a::b".into()] });
        let lines = r.handle(&event(1, EventKind::Check { command: "cargo test".into(), ok: false, summary: "exit 101".into(), tests }));
        assert_eq!(lines, ["  ✗ $ cargo test — exit 101", "    300 / 300 · 1 failed", "      ✗ a::b"]);
        assert!(r.progress.is_none());
    }
}
