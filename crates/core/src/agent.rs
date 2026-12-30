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
}

pub struct Turn {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub effort: Option<String>,
    pub tools: ToolContext,
    pub max_steps: u32,
    pub cancel: CancellationToken,
    /// Tools the turn does not run itself: calling one ends the turn and hands
    /// the call to whoever started it.
    pub handoff_tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub reason: EndReason,
    pub usage: Usage,
    /// Set when the turn ended on a hand-off tool: the calls of the last
    /// message and the position of the hand-off among them. The caller owes
    /// one tool result per call; see [`answer_handoff`].
    pub handoff: Option<(Vec<ToolCall>, usize)>,
}

impl Outcome {
    fn ended(reason: EndReason, usage: Usage) -> Self {
        Self { reason, usage, handoff: None }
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

/// Runs a turn. `history` already ends with the user's message; the model's
/// messages and the tool results are appended to it.
pub async fn run_turn(turn: &Turn, history: &mut Vec<Message>, sink: &dyn Sink) -> Outcome {
    let mut usage = Usage::default();
    let mut specs = tools::specs(turn.tools.access);
    specs.extend(turn.handoff_tools.iter().cloned());
    for _ in 0..turn.max_steps.max(1) {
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
                _ = turn.cancel.cancelled() => return Outcome::ended(EndReason::Stopped, usage),
            }
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                sink.event(EventKind::Error { message: error.to_string() });
                return Outcome::ended(EndReason::Error, usage);
            }
        };
        usage.add(&answer.usage);
        if !answer.content.trim().is_empty() {
            sink.event(EventKind::AssistantText { text: answer.content.clone() });
        }
        history.push(Message::Assistant { content: answer.content.clone(), tool_calls: answer.tool_calls.clone() });
        if answer.tool_calls.is_empty() {
            if answer.content.trim().is_empty() {
                sink.event(EventKind::Error { message: "the model returned an empty answer".into() });
                return Outcome::ended(EndReason::Error, usage);
            }
            return Outcome::ended(EndReason::Done, usage);
        }
        if let Some(index) = answer.tool_calls.iter().position(|c| turn.handoff_tools.iter().any(|t| t.name == c.name)) {
            return Outcome { reason: EndReason::Done, usage, handoff: Some((answer.tool_calls, index)) };
        }
        let mut stopped = false;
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
            });
            let output = tools::run(&turn.tools, &call.name, &call.arguments, &turn.cancel).await;
            sink.event(EventKind::ToolResult { call_id: call.id.clone(), ok: output.ok, summary: output.summary.clone() });
            history.push(Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content: output.content });
        }
        if stopped || turn.cancel.is_cancelled() {
            return Outcome::ended(EndReason::Stopped, usage);
        }
    }
    Outcome::ended(EndReason::StepLimit, usage)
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
            usage: Usage { input_tokens: 10, cached_tokens: 0, output_tokens: 5, requests: 1 },
            ..ChatResponse::default()
        }
    }

    pub fn say(text: &str) -> ChatResponse {
        ChatResponse {
            content: text.into(),
            usage: Usage { input_tokens: 20, cached_tokens: 0, output_tokens: 3, requests: 1 },
            ..ChatResponse::default()
        }
    }

    fn turn(dir: &std::path::Path, provider: Arc<Scripted>, max_steps: u32) -> Turn {
        Turn {
            provider,
            model: "test".into(),
            effort: None,
            tools: crate::tools::test_context(dir),
            max_steps,
            cancel: CancellationToken::new(),
            handoff_tools: Vec::new(),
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
        let mut history = vec![Message::User { content: "translate".into() }];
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
        let mut history = vec![Message::User { content: "go".into() }];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        let (calls, index) = outcome.handoff.expect("a hand-off");
        assert_eq!((calls.len(), index), (2, 1));
        answer_handoff(&mut history, &calls, index, "report".into());
        assert!(matches!(&history[2], Message::Tool { content, .. } if content.starts_with("Not run")));
        assert!(matches!(&history[3], Message::Tool { content, .. } if content == "report"));
    }

    #[tokio::test]
    async fn a_turn_pauses_at_the_step_limit() {
        let dir = tempfile::tempdir().unwrap();
        let provider = Arc::new(Scripted::new(vec![call("c1", "list_dir", "{}"), call("c2", "list_dir", "{}"), say("never")]));
        let turn = turn(dir.path(), provider, 2);
        let mut history = vec![Message::User { content: "loop".into() }];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::StepLimit);
    }

    #[tokio::test]
    async fn a_provider_error_ends_the_turn_with_a_message() {
        let dir = tempfile::tempdir().unwrap();
        let turn = turn(dir.path(), Arc::new(Scripted::new(vec![])), 5);
        let mut history = vec![Message::User { content: "hi".into() }];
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
        let mut history = vec![Message::User { content: "wait".into() }];
        let outcome = run_turn(&turn, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Stopped);
        let results = history.iter().filter(|m| matches!(m, Message::Tool { .. })).count();
        assert_eq!(results, 2);
    }
}
