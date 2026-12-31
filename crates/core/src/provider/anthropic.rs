//! Anthropic's Messages API, for the Claude models.

use super::{ChatRequest, ChatResponse, Message, Provider, ProviderError, ToolCall};
use crate::protocol::Usage;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub const VERSION: &str = "2026-10-21";
/// Lets the API hand a request that a safety check declines to another model.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const IDLE: Duration = Duration::from_secs(600);
const RETRIES: u32 = 4;
/// Streaming removes the need for a low ceiling: give the model room.
const MAX_TOKENS: u64 = 64_000;

pub struct Anthropic {
    base: String,
    key: String,
    http: reqwest::Client,
}

impl Anthropic {
    pub fn new(base: String, key: String) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent(concat!("serge-code/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP client");
        Self { base: base.trim_end_matches('/').to_string(), key, http }
    }

    async fn attempt(&self, body: &Value, fallbacks: bool, deltas: &Option<UnboundedSender<String>>, sent_text: &mut bool) -> Result<ChatResponse, ProviderError> {
        let mut request = self.http.post(format!("{}/messages", self.base)).header("x-api-key", &self.key).header("anthropic-version", VERSION);
        if fallbacks {
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }
        let response = request.json(body).send().await.map_err(|e| ProviderError::Network(e.to_string()))?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(ProviderError::Auth);
        }
        if !status.is_success() {
            let body: String = response.text().await.unwrap_or_default().chars().take(900).collect();
            return Err(ProviderError::Http { status: status.as_u16(), body });
        }
        let mut stream = response.bytes_stream();
        let mut buffer: Vec<u8> = Vec::new();
        let mut accumulator = Accumulator::default();
        loop {
            let chunk = match tokio::time::timeout(IDLE, stream.next()).await {
                Err(_) => return Err(ProviderError::Network("the provider stopped answering".into())),
                Ok(None) => break,
                Ok(Some(Err(e))) => return Err(ProviderError::Network(e.to_string())),
                Ok(Some(Ok(bytes))) => bytes,
            };
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:") else {
                    continue;
                };
                let event: Value = serde_json::from_str(data.trim()).map_err(|e| ProviderError::Protocol(format!("{e}: {data}")))?;
                if event["type"] == "error" {
                    let kind = event["error"]["type"].as_str().unwrap_or("error");
                    let message = event["error"]["message"].as_str().unwrap_or("");
                    // An overloaded server mid-stream is worth another try, like a 529.
                    let status = if kind == "overloaded_error" { 529 } else { 500 };
                    return Err(ProviderError::Http { status, body: format!("{kind}: {message}") });
                }
                if let Some(text) = accumulator.push(&event) {
                    *sent_text = true;
                    if let Some(deltas) = deltas {
                        let _ = deltas.send(text);
                    }
                }
            }
        }
        accumulator.finish()
    }
}

#[async_trait]
impl Provider for Anthropic {
    async fn chat(&self, request: ChatRequest, deltas: Option<UnboundedSender<String>>) -> Result<ChatResponse, ProviderError> {
        let mut fallbacks = wants_fallbacks(&request.model);
        let mut body = request_body(&request, fallbacks, true);
        let mut tries = 0;
        loop {
            let mut sent_text = false;
            let error = match self.attempt(&body, fallbacks, &deltas, &mut sent_text).await {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            if let ProviderError::Http { status: 400, body: reason } = &error {
                // Thinking blocks are signed for the conversation that produced
                // them. When the conversation was rewritten since (a new system
                // prompt, a summary), they are dropped and the request sent again.
                if reason.contains("thinking") && reason.contains("signature") && body["messages"].to_string().contains("\"thinking\"") {
                    body = request_body(&request, fallbacks, false);
                    continue;
                }
                if fallbacks && reason.contains("fallback") {
                    fallbacks = false;
                    body = request_body(&request, false, true);
                    continue;
                }
            }
            let transient = match &error {
                ProviderError::Network(_) => true,
                ProviderError::Http { status, .. } => *status == 429 || *status >= 500,
                _ => false,
            };
            tries += 1;
            if !transient || sent_text || tries > RETRIES {
                return Err(error);
            }
            tracing::warn!("provider error, retry {tries}: {error}");
            tokio::time::sleep(Duration::from_secs(1 << tries)).await;
        }
    }
}

/// The models on which a safety check may decline a request, and for which
/// the API can then run it on another model.
fn wants_fallbacks(model: &str) -> bool {
    ["claude-fable-5-1", "claude-fable-5-2", "claude-opus-5", "claude-sonnet-5-5"].iter().any(|prefix| model.starts_with(prefix))
}

/// The most images one request may hold: the API refuses more than a hundred.
const MOST_IMAGES: usize = 90;

/// Keeps the newest images of a conversation and tells, in place of the
/// older ones, that they were there: a long work on screenshots would
/// otherwise end on a request the API refuses.
fn drop_oldest_images(messages: &mut [Value], most: usize) {
    let mut kept = 0;
    for message in messages.iter_mut().rev() {
        let Some(blocks) = message["content"].as_array_mut() else {
            continue;
        };
        for block in blocks.iter_mut().rev() {
            if block["type"] == "image" {
                kept += 1;
                if kept > most {
                    *block = json!({"type": "text", "text": "[An image shown here earlier was left out to make room for newer ones. View the file again if you need it.]"});
                }
            }
        }
    }
}

/// `keep_thinking`: send the signed thinking blocks back as they came.
pub fn request_body(request: &ChatRequest, fallbacks: bool, keep_thinking: bool) -> Value {
    let mut system: Vec<Value> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    // Consecutive blocks of one role go in one message: tool results must all
    // come back together, followed by anything else the user side adds.
    let mut add = |role: &str, blocks: Vec<Value>| match messages.last_mut() {
        Some(last) if last["role"] == role => {
            if let Some(content) = last["content"].as_array_mut() {
                content.extend(blocks);
            }
        }
        _ => messages.push(json!({"role": role, "content": blocks})),
    };
    for message in &request.messages {
        match message {
            Message::System { content } => system.push(json!({"type": "text", "text": content})),
            Message::User { content, attachments } => {
                let mut text = content.clone();
                let mut blocks: Vec<Value> = Vec::new();
                for attachment in attachments {
                    if attachment.is_image() {
                        if let Some(pictures) = attachment.pictures() {
                            blocks.extend(pictures.note.map(|note| json!({"type": "text", "text": note})));
                            blocks.extend(pictures.parts.into_iter().map(|(media_type, data)| json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}})));
                            continue;
                        }
                    }
                    match attachment.base64() {
                        Some(data) if attachment.is_pdf() => blocks.push(json!({"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": data}})),
                        _ => text.push_str(&format!("\n\n{}", attachment.as_text())),
                    }
                }
                if !text.is_empty() || blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": if text.is_empty() { " ".to_string() } else { text }}));
                }
                add("user", blocks);
            }
            Message::Assistant { content, tool_calls, raw } => {
                let blocks = match raw.as_ref().and_then(Value::as_array) {
                    Some(raw) => raw.iter().filter(|block| keep_thinking || !matches!(block["type"].as_str(), Some("thinking" | "redacted_thinking"))).cloned().collect(),
                    None => {
                        let mut blocks: Vec<Value> = Vec::new();
                        if !content.trim().is_empty() {
                            blocks.push(json!({"type": "text", "text": content}));
                        }
                        for call in tool_calls {
                            let input: Value = serde_json::from_str(&call.arguments).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
                            blocks.push(json!({"type": "tool_use", "id": call.id, "name": call.name, "input": input}));
                        }
                        blocks
                    }
                };
                if !blocks.is_empty() {
                    add("assistant", blocks);
                }
            }
            Message::Tool { tool_call_id, content, .. } => {
                let mut block = json!({"type": "tool_result", "tool_use_id": tool_call_id, "content": content});
                if content.starts_with("Error:") {
                    block["is_error"] = json!(true);
                }
                add("user", vec![block]);
            }
        }
    }
    drop_oldest_images(&mut messages, MOST_IMAGES);
    let mut body = json!({
        "model": request.model,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        "messages": messages,
        // Placed by the API on the last block that can be cached: the stable
        // start of the conversation is then read from the cache at each step.
        // Kept one hour: a lead waits for its developers longer than the five
        // minutes of the default, and would pay its whole conversation again.
        "cache_control": {"type": "ephemeral", "ttl": "1h"},
    });
    if !system.is_empty() {
        body["system"] = Value::Array(system);
    }
    if let Some(effort) = &request.effort {
        body["output_config"] = json!({"effort": effort});
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> =
            request.tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters, "eager_input_streaming": true})).collect();
        body["tools"] = Value::Array(tools);
    }
    if fallbacks {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Rebuilds the answer from the stream: text, tool calls, and the blocks as
/// they must be sent back.
#[derive(Default)]
pub struct Accumulator {
    blocks: Vec<Value>,
    /// The JSON of each tool call's input, as it arrives in pieces.
    partial: Vec<String>,
    usage: Usage,
    stop_reason: Option<String>,
    refusal: Option<String>,
}

impl Accumulator {
    /// Takes one event; returns the text it adds to the answer, if any.
    pub fn push(&mut self, event: &Value) -> Option<String> {
        match event["type"].as_str()? {
            "message_start" => {
                let usage = &event["message"]["usage"];
                let read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
                let written = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                // `input_tokens` is only what was neither read from nor written to the cache.
                self.usage.input_tokens = usage["input_tokens"].as_u64().unwrap_or(0) + read + written;
                self.usage.cached_tokens = read;
                self.usage.cache_write_tokens = written;
                self.usage.requests = 1;
                None
            }
            "content_block_start" => {
                let index = event["index"].as_u64()? as usize;
                while self.blocks.len() <= index {
                    self.blocks.push(Value::Null);
                    self.partial.push(String::new());
                }
                self.blocks[index] = event["content_block"].clone();
                None
            }
            "content_block_delta" => {
                let index = event["index"].as_u64()? as usize;
                let block = self.blocks.get_mut(index)?;
                let delta = &event["delta"];
                match delta["type"].as_str()? {
                    "text_delta" => {
                        let text = delta["text"].as_str()?.to_string();
                        let whole = format!("{}{text}", block["text"].as_str().unwrap_or(""));
                        block["text"] = json!(whole);
                        Some(text)
                    }
                    "input_json_delta" => {
                        self.partial[index].push_str(delta["partial_json"].as_str().unwrap_or(""));
                        None
                    }
                    "thinking_delta" => {
                        let whole = format!("{}{}", block["thinking"].as_str().unwrap_or(""), delta["thinking"].as_str().unwrap_or(""));
                        block["thinking"] = json!(whole);
                        None
                    }
                    "signature_delta" => {
                        let whole = format!("{}{}", block["signature"].as_str().unwrap_or(""), delta["signature"].as_str().unwrap_or(""));
                        block["signature"] = json!(whole);
                        None
                    }
                    _ => None,
                }
            }
            "content_block_stop" => {
                let index = event["index"].as_u64()? as usize;
                if self.blocks.get(index).map(|b| b["type"] == "tool_use").unwrap_or(false) {
                    // Input streamed without server-side validation may be cut short or invalid:
                    // it is kept as text and refused later by the tool, never guessed.
                    let text = std::mem::take(&mut self.partial[index]);
                    let parsed: Option<Value> = if text.trim().is_empty() { Some(json!({})) } else { serde_json::from_str(&text).ok().filter(Value::is_object) };
                    match parsed {
                        Some(input) => self.blocks[index]["input"] = input,
                        None => {
                            self.blocks[index]["input"] = json!({});
                            self.blocks[index]["_invalid_input"] = json!(text);
                        }
                    }
                }
                None
            }
            "message_delta" => {
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_string());
                }
                if event["delta"]["stop_details"].is_object() {
                    self.refusal = Some(event["delta"]["stop_details"]["category"].as_str().unwrap_or("unspecified").to_string());
                }
                if let Some(output) = event["usage"]["output_tokens"].as_u64() {
                    self.usage.output_tokens = output;
                }
                None
            }
            _ => None,
        }
    }

    pub fn finish(self) -> Result<ChatResponse, ProviderError> {
        if self.stop_reason.as_deref() == Some("refusal") {
            return Err(ProviderError::Protocol(format!("the model declined this request (category: {})", self.refusal.unwrap_or_else(|| "unspecified".into()))));
        }
        let mut content = String::new();
        let mut tool_calls = Vec::new();
        let mut raw = Vec::new();
        for mut block in self.blocks.into_iter().filter(|b| !b.is_null()) {
            match block["type"].as_str() {
                Some("text") => content.push_str(block["text"].as_str().unwrap_or("")),
                Some("tool_use") => {
                    let invalid = block.as_object_mut().and_then(|o| o.remove("_invalid_input"));
                    let arguments = match invalid.as_ref().and_then(Value::as_str) {
                        Some(text) => text.to_string(),
                        None => block["input"].to_string(),
                    };
                    tool_calls.push(ToolCall { id: block["id"].as_str().unwrap_or("").to_string(), name: block["name"].as_str().unwrap_or("").to_string(), arguments });
                }
                _ => {}
            }
            // An empty text block is refused when sent back.
            if block["type"] == "text" && block["text"].as_str().unwrap_or("").is_empty() {
                continue;
            }
            raw.push(block);
        }
        Ok(ChatResponse { content, tool_calls, usage: self.usage, finish_reason: self.stop_reason, raw: Some(Value::Array(raw)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_images_leave_room_for_the_newest() {
        let image = |name: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": name}});
        let mut messages = vec![
            json!({"role": "user", "content": [image("a"), image("b"), {"type": "text", "text": "look"}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "seen"}]}),
            json!({"role": "user", "content": [image("c"), image("d")]}),
        ];
        drop_oldest_images(&mut messages, 3);
        let kinds: Vec<&str> = messages.iter().flat_map(|m| m["content"].as_array().unwrap()).map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "image", "text", "text", "image", "image"]);
        assert_eq!(messages[0]["content"][1]["source"]["data"], "b");
        assert!(messages[0]["content"][0]["text"].as_str().unwrap().contains("left out"));
    }
    use crate::provider::ToolSpec;

    fn request(messages: Vec<Message>) -> ChatRequest {
        ChatRequest {
            model: "claude-opus-5-5".into(),
            effort: Some("high".into()),
            messages,
            tools: vec![ToolSpec { name: "read_file", description: "d", parameters: json!({"type": "object"}) }],
        }
    }

    #[test]
    fn the_request_has_the_shape_the_messages_api_expects() {
        let body = request_body(
            &request(vec![
                Message::System { content: "You are helpful.".into() },
                Message::user("read a.txt"),
                Message::assistant("Reading.", vec![ToolCall { id: "toolu_1".into(), name: "read_file".into(), arguments: "{\"path\":\"a.txt\"}".into() }]),
                Message::Tool { tool_call_id: "toolu_1".into(), name: "read_file".into(), content: "hello".into() },
                Message::user("[image from view_image]"),
            ]),
            true,
            true,
        );
        assert_eq!(body["system"][0]["text"], "You are helpful.");
        assert_eq!(body["output_config"]["effort"], "high");
        assert_eq!(body["fallbacks"], "default");
        assert!(body.get("temperature").is_none() && body.get("thinking").is_none());
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3, "the tool result and what follows it are one user message");
        assert_eq!(messages[1]["content"][1]["input"]["path"], "a.txt");
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "toolu_1");
        assert_eq!(messages[2]["content"][1]["type"], "text");
    }

    #[test]
    fn the_stream_gives_text_tool_calls_and_blocks_to_send_back() {
        let mut acc = Accumulator::default();
        let events = [
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 10, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 90}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIG"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Let me "}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "look."}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_9", "name": "read_file", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":"}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "\"a.txt\"}"}}),
            json!({"type": "content_block_stop", "index": 2}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 42}}),
        ];
        let text: String = events.iter().filter_map(|e| acc.push(e)).collect();
        assert_eq!(text, "Let me look.");
        let answer = acc.finish().unwrap();
        assert_eq!(answer.content, "Let me look.");
        assert_eq!(answer.tool_calls[0].arguments, "{\"path\":\"a.txt\"}");
        assert_eq!((answer.usage.input_tokens, answer.usage.cached_tokens, answer.usage.cache_write_tokens, answer.usage.output_tokens), (1000, 900, 90, 42));
        let raw = answer.raw.unwrap();
        assert_eq!(raw[0]["signature"], "SIG");
        assert_eq!(raw[2]["input"]["path"], "a.txt");

        // Sent back: with the thinking block as it came, or without it.
        let history = vec![Message::user("go"), Message::Assistant { content: answer.content, tool_calls: answer.tool_calls, raw: Some(raw) }];
        assert_eq!(request_body(&request(history.clone()), false, true)["messages"][1]["content"][0]["type"], "thinking");
        assert_eq!(request_body(&request(history), false, false)["messages"][1]["content"][0]["type"], "text");
    }

    #[test]
    fn a_refusal_is_an_error_and_a_cut_tool_input_is_not_guessed() {
        let mut acc = Accumulator::default();
        acc.push(&json!({"type": "message_delta", "delta": {"stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"}}}));
        assert!(acc.finish().unwrap_err().to_string().contains("cyber"));

        let mut acc = Accumulator::default();
        acc.push(&json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "t", "name": "write_file", "input": {}}}));
        acc.push(&json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"a\",\"content\":\"cut"}}));
        acc.push(&json!({"type": "content_block_stop", "index": 0}));
        let answer = acc.finish().unwrap();
        assert!(serde_json::from_str::<Value>(&answer.tool_calls[0].arguments).is_err(), "the tool will refuse it as invalid JSON");
    }
}
