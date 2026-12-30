//! The chat-completions wire format, as Mistral speaks it. OpenAI-compatible
//! services use the same format with another base address.

use super::{ChatRequest, ChatResponse, Message, Provider, ProviderError, ToolCall};
use crate::protocol::Usage;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub const MISTRAL_BASE: &str = "https://api.mistral.ai";

/// Requests that start alike share the provider's prompt cache under this key.
const CACHE_KEY: &str = "serge-code";
/// A stream that stays silent this long is given up.
const IDLE: Duration = Duration::from_secs(180);
const RETRIES: u32 = 4;

pub struct ChatCompletions {
    base: String,
    key: String,
    http: reqwest::Client,
}

impl ChatCompletions {
    pub fn new(base: String, key: String) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent(concat!("serge-code/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP client");
        Self { base: base.trim_end_matches('/').to_string(), key, http }
    }

    fn url(&self) -> String {
        if self.base.ends_with("/v1") {
            format!("{}/chat/completions", self.base)
        } else {
            format!("{}/v1/chat/completions", self.base)
        }
    }

    async fn attempt(
        &self,
        body: &Value,
        deltas: &Option<UnboundedSender<String>>,
        sent_text: &mut bool,
    ) -> Result<ChatResponse, ProviderError> {
        let response = self
            .http
            .post(self.url())
            .bearer_auth(&self.key)
            .json(body)
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(ProviderError::Auth);
        }
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let body = body.chars().take(600).collect();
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
                let data = data.trim();
                if data == "[DONE]" {
                    return Ok(accumulator.finish());
                }
                let value: Value = serde_json::from_str(data)
                    .map_err(|e| ProviderError::Protocol(format!("{e}: {data}")))?;
                if let Some(text) = accumulator.push(&value) {
                    *sent_text = true;
                    if let Some(deltas) = deltas {
                        let _ = deltas.send(text);
                    }
                }
            }
        }
        Ok(accumulator.finish())
    }
}

#[async_trait]
impl Provider for ChatCompletions {
    async fn chat(
        &self,
        request: ChatRequest,
        deltas: Option<UnboundedSender<String>>,
    ) -> Result<ChatResponse, ProviderError> {
        let body = request_body(&request);
        let mut tries = 0;
        loop {
            let mut sent_text = false;
            let error = match self.attempt(&body, &deltas, &mut sent_text).await {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            // Once text has reached the screen, a retry would show it twice.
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

/// True for the models that set their own temperature and accept only some efforts.
fn is_mistral_5(model: &str) -> bool {
    model.starts_with("mistral-5")
}

pub fn request_body(request: &ChatRequest) -> Value {
    let messages: Vec<Value> = request.messages.iter().map(wire_message).collect();
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        "prompt_cache_key": CACHE_KEY,
    });
    if !is_mistral_5(&request.model) {
        body["temperature"] = json!(0.2);
    }
    if let Some(effort) = &request.effort {
        body["reasoning_effort"] = json!(effort);
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
            .collect();
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = json!("auto");
    }
    body
}

fn wire_message(message: &Message) -> Value {
    match message {
        Message::System { content } => json!({"role": "system", "content": content}),
        Message::User { content } => json!({"role": "user", "content": content}),
        Message::Assistant { content, tool_calls } if tool_calls.is_empty() => {
            json!({"role": "assistant", "content": content})
        }
        Message::Assistant { content, tool_calls } => {
            let calls: Vec<Value> = tool_calls
                .iter()
                .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}}))
                .collect();
            json!({"role": "assistant", "content": content, "tool_calls": calls})
        }
        Message::Tool { tool_call_id, name, content } => {
            json!({"role": "tool", "tool_call_id": tool_call_id, "name": name, "content": content})
        }
    }
}

/// The visible text of a `content` field: a string, or a list of parts in
/// which only the text parts are shown (thinking parts are not).
fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect(),
        _ => String::new(),
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub struct Accumulator {
    content: String,
    calls: Vec<PartialCall>,
    usage: Usage,
    finish_reason: Option<String>,
}

impl Accumulator {
    /// Takes one stream chunk; returns the text it adds, if any.
    pub fn push(&mut self, chunk: &Value) -> Option<String> {
        let usage = &chunk["usage"];
        if usage.is_object() {
            let input = usage["prompt_tokens"].as_u64().unwrap_or(0);
            let output = usage["completion_tokens"].as_u64().unwrap_or(0);
            if input > 0 || output > 0 {
                self.usage = Usage {
                    input_tokens: input,
                    cached_tokens: usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
                    output_tokens: output,
                    requests: 1,
                };
            }
        }
        let choice = &chunk["choices"][0];
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish_reason = Some(reason.to_string());
        }
        let delta = if choice["delta"].is_object() { &choice["delta"] } else { &choice["message"] };
        if let Some(calls) = delta["tool_calls"].as_array() {
            for (position, call) in calls.iter().enumerate() {
                let index = call["index"].as_u64().map(|i| i as usize).unwrap_or(position);
                while self.calls.len() <= index {
                    self.calls.push(PartialCall::default());
                }
                let partial = &mut self.calls[index];
                if let Some(id) = call["id"].as_str() {
                    if !id.is_empty() && id != "null" {
                        partial.id = id.to_string();
                    }
                }
                if let Some(name) = call["function"]["name"].as_str() {
                    partial.name.push_str(name);
                }
                match &call["function"]["arguments"] {
                    Value::String(s) => partial.arguments.push_str(s),
                    Value::Null => {}
                    other => partial.arguments.push_str(&other.to_string()),
                }
            }
        }
        let text = content_text(&delta["content"]);
        if text.is_empty() {
            None
        } else {
            self.content.push_str(&text);
            Some(text)
        }
    }

    pub fn finish(mut self) -> ChatResponse {
        if self.usage.requests == 0 {
            self.usage.requests = 1;
        }
        ChatResponse {
            content: self.content,
            tool_calls: self
                .calls
                .into_iter()
                .filter(|c| !c.name.is_empty())
                .enumerate()
                .map(|(i, c)| ToolCall {
                    id: if c.id.is_empty() { format!("call{i:05}") } else { c.id },
                    name: c.name,
                    arguments: if c.arguments.trim().is_empty() { "{}".into() } else { c.arguments },
                })
                .collect(),
            usage: self.usage,
            finish_reason: self.finish_reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ToolSpec;

    #[test]
    fn mistral_5_gets_no_temperature() {
        let mut request = ChatRequest {
            model: "mistral-5-flash".into(),
            effort: Some("high".into()),
            messages: vec![Message::User { content: "hi".into() }],
            tools: vec![],
        };
        let body = request_body(&request);
        assert!(body.get("temperature").is_none());
        assert_eq!(body["reasoning_effort"], "high");
        assert!(body.get("tools").is_none());
        request.model = "mistral-large-4".into();
        assert_eq!(request_body(&request)["temperature"], 0.2);
    }

    #[test]
    fn tool_calls_keep_their_wire_shape() {
        let request = ChatRequest {
            model: "m".into(),
            effort: None,
            messages: vec![
                Message::Assistant {
                    content: String::new(),
                    tool_calls: vec![ToolCall { id: "abc".into(), name: "read_file".into(), arguments: "{\"path\":\"a\"}".into() }],
                },
                Message::Tool { tool_call_id: "abc".into(), name: "read_file".into(), content: "x".into() },
            ],
            tools: vec![ToolSpec { name: "read_file", description: "d", parameters: json!({"type": "object"}) }],
        };
        let body = request_body(&request);
        assert_eq!(body["messages"][0]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(body["messages"][1]["tool_call_id"], "abc");
        assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    }

    #[test]
    fn stream_chunks_add_up() {
        let mut acc = Accumulator::default();
        assert_eq!(acc.push(&json!({"choices": [{"delta": {"content": "Bon"}}]})).as_deref(), Some("Bon"));
        assert_eq!(
            acc.push(&json!({"choices": [{"delta": {"content": [{"type": "thinking", "thinking": []}, {"type": "text", "text": "jour"}]}}]})).as_deref(),
            Some("jour")
        );
        acc.push(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "a1", "function": {"name": "grep", "arguments": "{\"pat"}}]}}]}));
        acc.push(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "tern\":\"x\"}"}}]}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 64}}}));
        let response = acc.finish();
        assert_eq!(response.content, "Bonjour");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].arguments, "{\"pattern\":\"x\"}");
        assert_eq!(response.usage.cached_tokens, 64);
        assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
    }
}
