//! One model working alone: it answers, calls tools, reads their results, and
//! goes on until it has nothing left to call.

use crate::protocol::{EndReason, EventKind, Usage};
use crate::provider::{ChatRequest, Message, Provider, ToolCall, ToolSpec};
use crate::tools::{self, ToolContext};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Where a turn reports what happens.
pub trait Sink: Send + Sync {
    fn event(&self, kind: EventKind);
    fn delta(&self, text: &str);
    /// The conversation as it stands, at a moment where it could be resumed
    /// from: every tool call has its result. Only the sink that owns the
    /// conversation of a session keeps it.
    fn checkpoint(&self, _history: &[Message]) {}
}

/// Tells what one request cost.
fn spent(sink: &dyn Sink, role: &str, model: &str, usage: &Usage) {
    if usage.requests > 0 {
        sink.event(EventKind::Spent { role: role.into(), model: model.into(), usage: *usage, cost_usd: crate::catalog::cost_usd(model, usage) });
    }
}

pub struct Turn {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    /// Who the requests are billed to, as ("role", "provider/model"): told
    /// after each request, so that the cost shows while the turn runs.
    pub bills: (&'static str, String),
    pub effort: Option<String>,
    pub tools: ToolContext,
    pub max_steps: u32,
    pub cancel: CancellationToken,
    /// When and how the conversation is replaced by its summary.
    pub compaction: Option<Compaction>,
    /// Size of the conversation at the end of the previous turn, as the
    /// provider counted it; 0 when unknown.
    pub start_tokens: u64,
    /// Tools the turn does not run itself: calling one ends the turn and hands
    /// the call to whoever started it.
    pub handoff_tools: Vec<ToolSpec>,
    /// What the user writes while this turn works: read at its next step.
    pub inbox: Option<Inbox>,
}

/// Messages waiting for a model at work.
pub type Inbox = Arc<std::sync::Mutex<Vec<String>>>;

/// What the user writes while a turn works, and how it reaches the team.
#[derive(Default)]
pub struct Mail {
    /// For the model that talks to the user, when it has the hand.
    pub lead: Inbox,
    /// For the developers at work: what the lead's stand-in passes on.
    pub developers: Inbox,
    /// Set while a delegation runs: stops it without stopping the turn.
    pub delegation: std::sync::Mutex<Option<CancellationToken>>,
    /// Why the delegation was stopped: told to the lead when it takes the hand back.
    pub interrupted: std::sync::Mutex<Option<String>>,
    /// What was passed on to the developers, for the lead to know.
    pub passed: std::sync::Mutex<Vec<String>>,
}

/// Puts what the user wrote meanwhile in the conversation. Two messages of
/// the user in a row are refused by some providers: it joins the last one.
fn add_mail(history: &mut Vec<Message>, added: &[String]) {
    let text = format!("[The user adds, while you work:\n{}\n]", added.join("\n\n"));
    match history.last_mut() {
        Some(Message::User { content, .. }) => {
            content.push_str("\n\n");
            content.push_str(&text);
        }
        _ => history.push(Message::user(text)),
    }
}

fn take_mail(turn: &Turn) -> Vec<String> {
    turn.inbox.as_ref().map(|inbox| std::mem::take(&mut *inbox.lock().unwrap())).unwrap_or_default()
}

/// Replaces a conversation that grew too long by its summary.
#[derive(Clone)]
pub struct Compaction {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    /// "provider/model" of the summarizer, for the cost.
    pub reference: String,
    /// Size of the conversation, in tokens, at which it is summarized.
    pub limit: u64,
}

const SUMMARIZE: &str = "Summarize the transcript inside <summary></summary> tags. Include relevant information in the summary such that this conversation will be continued by a new context window without needing to redo work or be reprovided with relevant constraints or context. Be sure to preserve: (1) any difficulties or problems that came up, and how they were handled or resolved; (2) any possibilities, options, or approaches that were raised, tried, or set aside, and why; (3) anything that was asked for, decided, agreed, ruled out, or established as a preference, constraint, or boundary - stated exactly; (4) exactly where things stand now - what has been covered, settled, or completed so far; (5) anything still open, unresolved, promised, or expected to happen next; (6) specific details that would be hard to reconstruct - names, paths, commands, numbers, exact wording - kept exactly. Be complete on these even at the cost of length; keep everything else concise. Keep what the user said or asked for close to their own words; your own explanations can be condensed to what they concluded or produced. Do not call any tools while writing this summary; respond with text only.";

/// A rough size of a conversation in tokens, for when no provider has measured it yet.
pub fn estimate_tokens(history: &[Message]) -> u64 {
    let characters: usize = history
        .iter()
        .map(|m| match m {
            Message::System { content } | Message::User { content, .. } | Message::Tool { content, .. } => content.len(),
            Message::Assistant { content, tool_calls, .. } => content.len() + tool_calls.iter().map(|c| c.arguments.len() + c.name.len()).sum::<usize>(),
        })
        .sum();
    (characters / 3) as u64
}

/// Summarizes the conversation and starts it again from the summary alone.
/// Nothing else is carried over: it is the shape providers recommend, and the
/// only one that never replays a message out of the context it was written in.
/// Returns what the summary cost, and whether the conversation was replaced.
async fn compact(compaction: &Compaction, history: &mut Vec<Message>, tokens: u64, notes: &[String], sink: &dyn Sink, cancel: &CancellationToken) -> (Usage, bool) {
    // A message of the user that is still waiting for its answer is not
    // summarized away: it comes back whole after the summary.
    let waiting = match history.last() {
        Some(Message::User { .. }) => history.pop(),
        _ => None,
    };
    let mut messages: Vec<Message> = history.clone();
    messages.push(Message::user(SUMMARIZE));
    let request = ChatRequest { model: compaction.model.clone(), effort: None, messages, tools: Vec::new() };
    // Stopping the work stops the summary too: it may take minutes.
    let asked = tokio::select! {
        answer = compaction.provider.chat(request, None) => Some(answer),
        _ = cancel.cancelled() => None,
    };
    let answer = match asked {
        Some(Ok(answer)) if !answer.content.trim().is_empty() => answer,
        failed => {
            let spent = match failed {
                Some(Err(error)) => {
                    sink.event(EventKind::Notice { text: format!("the conversation could not be summarized: {error}") });
                    Usage::default()
                }
                // An empty summary was paid for all the same.
                Some(Ok(empty)) => empty.usage,
                None => Usage::default(),
            };
            history.extend(waiting);
            return (spent, false);
        }
    };
    let summary = match (answer.content.find("<summary>"), answer.content.rfind("</summary>")) {
        (Some(start), Some(end)) if end > start => answer.content[start + 9..end].trim().to_string(),
        _ => answer.content.trim().to_string(),
    };
    let system = history.first().filter(|m| matches!(m, Message::System { .. })).cloned();
    history.clear();
    history.extend(system);
    let mut recap = format!("This session continues from an earlier conversation that was too long to keep. Here is its summary.\n\n<summary>\n{summary}\n</summary>");
    // What the model wrote down for itself comes back as it wrote it: a
    // summary rounds off exactly what a note is there to keep.
    if !notes.is_empty() {
        recap.push_str("\n\nYour own notes, word for word. Trust them and work from them: do not read again what they already tell you.\n");
        for note in notes {
            recap.push_str(&format!("- {note}\n"));
        }
    }
    history.push(match waiting {
        Some(Message::User { content, attachments }) => Message::User { content: format!("{recap}\n\nThe user's new message, to answer now:\n\n{content}"), attachments },
        _ => Message::user(format!("{recap}\n\nGo on from where things stand, without asking the user to repeat anything.")),
    });
    sink.event(EventKind::Compacted { tokens });
    (answer.usage, true)
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub reason: EndReason,
    pub usage: Usage,
    /// What summarizing the conversation cost, billed to the summarizer's model.
    pub summary_usage: Usage,
    /// Size of the conversation at the last request, for the next turn.
    pub context_tokens: u64,
    /// Set when the turn ended on a hand-off tool: the calls of the last
    /// message and the position of the hand-off among them. The caller owes
    /// one tool result per call; see [`answer_handoff`].
    pub handoff: Option<(Vec<ToolCall>, usize)>,
}

impl Outcome {
    fn ended(reason: EndReason, usage: Usage) -> Self {
        Self { reason, usage, summary_usage: Usage::default(), context_tokens: 0, handoff: None }
    }
}

/// Appends the results a hand-off owes: `result` for the hand-off itself, a
/// refusal for any other call made in the same message.
pub fn answer_handoff(history: &mut Vec<Message>, calls: &[ToolCall], index: usize, result: String) {
    for (position, call) in calls.iter().enumerate() {
        let content = if position == index { result.clone() } else { format!("Not run: call {} alone.", calls[index].name) };
        history.push(Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content });
    }
}

/// How many times a request whose answer came back empty is sent again.
const EMPTY_RETRIES: u32 = 2;

/// Runs a turn. `history` already ends with the user's message; the model's
/// messages and the tool results are appended to it.
pub async fn run_turn(turn: &Turn, history: &mut Vec<Message>, sink: &dyn Sink) -> Outcome {
    let mut usage = Usage::default();
    let mut summary_usage = Usage::default();
    let mut specs = tools::specs(&turn.tools);
    specs.extend(turn.handoff_tools.iter().cloned());
    // Size of the conversation at the last request, as the provider counted it.
    let mut measured = turn.start_tokens;
    // A summary that failed is not asked for again at every step of the turn.
    let mut summarize = true;
    // Answers in a row with neither text nor tool call.
    let mut empty = 0;
    for _ in 0..turn.max_steps.max(1) {
        let added = take_mail(turn);
        if !added.is_empty() {
            add_mail(history, &added);
        }
        if let Some(compaction) = turn.compaction.as_ref().filter(|_| summarize) {
            let size = measured.max(estimate_tokens(history));
            // Never in the middle of a tool round: here every call has its result.
            // And only when there is a real conversation to summarize, not a long system prompt alone.
            if size > compaction.limit && history.len() > 2 && estimate_tokens(&history[1..]) > compaction.limit / 4 {
                let notes = turn.tools.notes.lock().unwrap().clone();
                let (summary, replaced) = compact(compaction, history, size, &notes, sink, &turn.cancel).await;
                spent(sink, "summary", &compaction.reference, &summary);
                summary_usage.add(&summary);
                if replaced {
                    measured = 0;
                    sink.checkpoint(history);
                } else {
                    summarize = false;
                }
                if turn.cancel.is_cancelled() {
                    return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Stopped, usage) };
                }
            }
        }
        let request = ChatRequest {
            model: turn.model.clone(),
            effort: turn.effort.clone(),
            messages: history.clone(),
            tools: specs.clone(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let call = turn.provider.chat(request, Some(tx));
        tokio::pin!(call);
        let answer = loop {
            tokio::select! {
                answer = &mut call => {
                    while let Ok(text) = rx.try_recv() {
                        sink.delta(&text);
                    }
                    break answer;
                }
                Some(text) = rx.recv() => sink.delta(&text),
                _ = turn.cancel.cancelled() => return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Stopped, usage) },
            }
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                sink.event(EventKind::Error { message: error.to_string() });
                return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Error, usage) };
            }
        };
        usage.add(&answer.usage);
        spent(sink, turn.bills.0, &turn.bills.1, &answer.usage);
        measured = answer.usage.input_tokens + answer.usage.output_tokens;
        if !answer.content.trim().is_empty() {
            sink.event(EventKind::AssistantText { text: answer.content.clone() });
        }
        // An answer with neither text nor tool call is not kept: providers
        // refuse a conversation that holds one, and every later turn would fail.
        if answer.tool_calls.is_empty() && answer.content.trim().is_empty() {
            // It happens now and then for no reason: the same request is sent again, twice at most.
            empty += 1;
            if empty <= EMPTY_RETRIES {
                continue;
            }
            sink.event(EventKind::Error { message: "the model returned an empty answer".into() });
            return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Error, usage) };
        }
        empty = 0;
        history.push(Message::Assistant { content: answer.content.clone(), tool_calls: answer.tool_calls.clone(), raw: answer.raw.clone() });
        if answer.tool_calls.is_empty() {
            sink.checkpoint(history);
            // The user wrote while this last answer was being written: it is read before the turn ends.
            if turn.inbox.as_ref().is_some_and(|inbox| !inbox.lock().unwrap().is_empty()) {
                continue;
            }
            return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Done, usage) };
        }
        if let Some(index) = answer.tool_calls.iter().position(|c| turn.handoff_tools.iter().any(|t| t.name == c.name)) {
            return Outcome { reason: EndReason::Done, usage, summary_usage, context_tokens: measured, handoff: Some((answer.tool_calls, index)) };
        }
        let mut stopped = false;
        let mut images = Vec::new();
        for call in &answer.tool_calls {
            // A stopped turn still answers every call: the provider refuses a
            // conversation where a tool call has no result.
            if stopped || turn.cancel.is_cancelled() {
                stopped = true;
                history.push(Message::Tool {
                    tool_call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: "Not run: the user stopped the work.".into(),
                });
                continue;
            }
            sink.event(EventKind::ToolCall {
                call_id: call.id.clone(),
                name: call.name.clone(),
                summary: tools::call_summary(&turn.tools, &call.name, &call.arguments),
                role: None,
            });
            let output = tools::run(&turn.tools, &call.name, &call.arguments, &turn.cancel).await;
            sink.event(EventKind::ToolResult { call_id: call.id.clone(), ok: output.ok, summary: output.summary.clone(), tests: output.tests.clone() });
            history.push(Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content: output.content });
            images.extend(output.images);
        }
        // Tool results are text everywhere: images follow them in a message of their own.
        if !images.is_empty() {
            let names: Vec<String> = images.iter().map(|i| i.name.clone()).collect();
            history.push(Message::User { content: format!("The images you asked to view: {}.", names.join(", ")), attachments: images });
        }
        // Every call has its result: from here the work could be taken up again.
        sink.checkpoint(history);
        if stopped || turn.cancel.is_cancelled() {
            return Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::Stopped, usage) };
        }
    }
    Outcome { summary_usage, context_tokens: measured, ..Outcome::ended(EndReason::StepLimit, usage) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::provider::scripted::Scripted;
    use crate::provider::{ChatResponse, ToolCall};
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Recorder {
        pub events: Mutex<Vec<EventKind>>,
        pub text: Mutex<String>,
    }

    impl Sink for Recorder {
        fn event(&self, kind: EventKind) {
            self.events.lock().unwrap().push(kind);
        }
        fn delta(&self, text: &str) {
            self.text.lock().unwrap().push_str(text);
        }
    }

    pub fn call(id: &str, name: &str, arguments: &str) -> ChatResponse {
        ChatResponse {
            tool_calls: vec![ToolCall { id: id.into(), name: name.into(), arguments: arguments.into() }],
            usage: Usage { input_tokens: 10, cached_tokens: 0, output_tokens: 5, requests: 1, ..Usage::default() },
            ..ChatResponse::default()
        }
    }

    pub fn say(text: &str) -> ChatResponse {
        ChatResponse {
            content: text.into(),
            usage: Usage { input_tokens: 20, cached_tokens: 0, output_tokens: 3, requests: 1, ..Usage::default() },
            ..ChatResponse::default()
        }
    }

    fn turn(dir: &std::path::Path, provider: Arc<Scripted>, max_steps: u32) -> Turn {
        Turn {
            provider,
            model: "test".into(),
            bills: ("solo", "test/test".into()),
            effort: None,
            tools: crate::tools::test_context(dir),
            max_steps,
            cancel: CancellationToken::new(),
            compaction: None,
            start_tokens: 0,
            handoff_tools: Vec::new(),
            inbox: None,
        }
    }

    #[tokio::test]
    async fn a_model_edits_a_file_then_reports() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let provider = Arc::new(Scripted::new(vec![
            call("c1", "read_file", "{\"path\":\"a.txt\"}"),
            call("c2", "edit_file", "{\"path\":\"a.txt\",\"old_string\":\"hello\",\"new_string\":\"bonjour\"}"),
            say("Done."),
        ]));
        let turn = turn(dir.path(), provider.clone(), 50);
        let mut history = vec![Message::user("translate")];
        let sink = Recorder::default();
        let outcome = run_turn(&turn, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Done);
        assert_eq!(outcome.usage.requests, 3);
        assert_eq!(outcome.usage.input_tokens, 40);
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "bonjour\n");
        assert_eq!(history.len(), 6);
        assert_eq!(*sink.text.lock().unwrap(), "Done.");
        // The second request carries the result of the first call.
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(&requests[1].messages[2], Message::Tool { content, .. } if content.contains("hello")));
    }

    #[tokio::test]
    async fn a_handoff_tool_ends_the_turn_and_is_answered_by_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let both = ChatResponse {
            tool_calls: vec![
                ToolCall { id: "c1".into(), name: "list_dir".into(), arguments: "{}".into() },
                ToolCall { id: "c2".into(), name: "delegate".into(), arguments: "{\"x\":1}".into() },
            ],
            ..ChatResponse::default()
        };
        let mut turn = turn(dir.path(), Arc::new(Scripted::new(vec![both])), 5);
        turn.handoff_tools = vec![ToolSpec { name: "delegate", description: "d", parameters: serde_json::json!({"type": "object"}) }];
        let mut history = vec![Message::user("go")];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        let (calls, index) = outcome.handoff.expect("a hand-off");
        assert_eq!((calls.len(), index), (2, 1));
        answer_handoff(&mut history, &calls, index, "report".into());
        assert!(matches!(&history[2], Message::Tool { content, .. } if content.starts_with("Not run")));
        assert!(matches!(&history[3], Message::Tool { content, .. } if content == "report"));
    }

    #[tokio::test]
    async fn a_conversation_too_long_goes_on_from_its_summary() {
        let dir = tempfile::tempdir().unwrap();
        let summarizer = Arc::new(Scripted::new(vec![say("<summary>The user wants X. Step 1 is done.</summary>")]));
        let worker = Arc::new(Scripted::new(vec![say("Continuing with step 2.")]));
        let mut turn = turn(dir.path(), worker.clone(), 5);
        turn.compaction = Some(Compaction { provider: summarizer.clone(), model: "s".into(), reference: "test/s".into(), limit: 50 });
        let mut history = vec![
            Message::System { content: "system".into() },
            Message::user("x".repeat(400)),
            Message::assistant("y".repeat(400), vec![]),
            Message::user("and now step 2"),
        ];
        let sink = Recorder::default();
        let outcome = run_turn(&turn, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Done);
        assert_eq!(outcome.summary_usage.requests, 1);
        assert!(sink.events.lock().unwrap().iter().any(|e| matches!(e, EventKind::Compacted { .. })));
        // The summarizer read what came before the new message, without tools.
        let asked = summarizer.requests.lock().unwrap();
        assert_eq!(asked[0].messages.len(), 4);
        assert!(asked[0].tools.is_empty());
        // The worker starts again from the system prompt, the summary, and the
        // user's new message word for word: it is what must be answered.
        let sent = worker.requests.lock().unwrap();
        assert_eq!(sent[0].messages.len(), 2);
        assert!(matches!(&sent[0].messages[1], Message::User { content, .. } if content.contains("The user wants X. Step 1 is done.") && content.ends_with("and now step 2")));
        assert_eq!(history.len(), 3);
    }

    #[tokio::test]
    async fn the_notes_of_a_model_come_back_word_for_word_after_a_summary() {
        let dir = tempfile::tempdir().unwrap();
        let summarizer = Arc::new(Scripted::new(vec![say("<summary>Labels are being moved.</summary>")]));
        let worker = Arc::new(Scripted::new(vec![call("c1", "note", "{\"text\":\"styles.css:2296-2318 holds the mobile labels\"}"), say(&"z".repeat(400)), say("Done.")]));
        let mut turn = turn(dir.path(), worker.clone(), 5);
        let mut history = vec![Message::System { content: "system".into() }, Message::user("x".repeat(400))];
        let sink = Recorder::default();
        run_turn(&turn, &mut history, &sink).await;
        turn.compaction = Some(Compaction { provider: summarizer, model: "s".into(), reference: "test/s".into(), limit: 50 });
        history.push(Message::user("go on"));
        run_turn(&turn, &mut history, &sink).await;
        let sent = worker.requests.lock().unwrap();
        assert!(matches!(&sent.last().unwrap().messages[1], Message::User { content, .. } if content.contains("Labels are being moved.") && content.contains("- styles.css:2296-2318 holds the mobile labels")));
    }

    #[tokio::test]
    async fn an_image_asked_for_follows_the_tool_results() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shot.png"), [0x89, b'P', b'N', b'G']).unwrap();
        let provider = Arc::new(Scripted::new(vec![call("c1", "view_image", "{\"path\":\"shot.png\"}"), say("I see it.")]));
        let mut turn = turn(dir.path(), provider.clone(), 5);
        turn.tools.sees = true;
        let mut history = vec![Message::user("look at shot.png")];
        run_turn(&turn, &mut history, &Recorder::default()).await;
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(&requests[1].messages[2], Message::Tool { .. }));
        assert!(matches!(&requests[1].messages[3], Message::User { attachments, .. } if attachments.len() == 1 && attachments[0].name == "shot.png"));
    }

    #[tokio::test]
    async fn a_turn_pauses_at_the_step_limit() {
        let dir = tempfile::tempdir().unwrap();
        let provider = Arc::new(Scripted::new(vec![call("c1", "list_dir", "{}"), call("c2", "list_dir", "{}"), say("never")]));
        let turn = turn(dir.path(), provider, 2);
        let mut history = vec![Message::user("loop")];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::StepLimit);
    }

    #[tokio::test]
    async fn a_provider_error_ends_the_turn_with_a_message() {
        let dir = tempfile::tempdir().unwrap();
        let turn = turn(dir.path(), Arc::new(Scripted::new(vec![])), 5);
        let mut history = vec![Message::user("hi")];
        let sink = Recorder::default();
        let outcome = run_turn(&turn, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Error);
        assert!(matches!(&sink.events.lock().unwrap()[0], EventKind::Error { .. }));
    }

    #[tokio::test]
    async fn a_stopped_turn_leaves_a_valid_history() {
        let dir = tempfile::tempdir().unwrap();
        let both = ChatResponse {
            tool_calls: vec![
                ToolCall { id: "c1".into(), name: "run_command".into(), arguments: "{\"command\":\"sleep 30\"}".into() },
                ToolCall { id: "c2".into(), name: "list_dir".into(), arguments: "{}".into() },
            ],
            ..ChatResponse::default()
        };
        let turn = turn(dir.path(), Arc::new(Scripted::new(vec![both])), 5);
        let cancel = turn.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            cancel.cancel();
        });
        let mut history = vec![Message::user("wait")];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Stopped);
        let results = history.iter().filter(|m| matches!(m, Message::Tool { .. })).count();
        assert_eq!(results, 2);
    }
}
