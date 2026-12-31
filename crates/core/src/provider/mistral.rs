//! The chat-completions wire format, as Mistral speaks it. OpenAI-compatible
//! services use the same format with another base address.

use super::{ChatRequest, ChatResponse, Message, Provider, ProviderError, ToolCall};
use crate::protocol::Usage;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The dialects of the chat-completions format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Mistral,
    OpenAi,
    /// Ollama, OpenRouter, Z.ai and any other service that speaks the format.
    Compatible,
}

/// Requests that start alike share the provider's prompt cache under this key.
const CACHE_KEY: &str = "serge-code";
/// A stream that stays silent this long is given up. A model thinking hard
/// sends nothing for minutes: a short limit cuts real work off.
const IDLE: Duration = Duration::from_secs(600);
const RETRIES: u32 = 4;

pub struct ChatCompletions {
    base: String,
    key: String,
    flavor: Flavor,
    /// Name of the provider in the configuration, to look models up in the catalogue.
    name: String,
    http: reqwest::Client,
}

impl ChatCompletions {
    pub fn new(base: String, key: String, flavor: Flavor, name: &str) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent(concat!("serge-code/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP client");
        Self { base: base.trim_end_matches('/').to_string(), key, flavor, name: name.to_string(), http }
    }

    fn url(&self) -> String {
        format!("{}/chat/completions", self.base)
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
        let sees = crate::catalog::lookup(&format!("{}/{}", self.name, request.model)).map(|m| m.images).unwrap_or(true);
        let mut body = request_body(&request, self.flavor, sees);
        let mut tries = 0;
        loop {
            let mut sent_text = false;
            let error = match self.attempt(&body, &deltas, &mut sent_text).await {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            // OpenRouter refuses a request whose longest possible answer the
            // credits left would not pay, and says how long an answer they do
            // pay: asked again within that, the work goes on to the last cent.
            if let (ProviderError::Http { status: 402, body: refusal }, true) = (&error, body["max_tokens"].is_null()) {
                if let Some(afforded) = afforded_tokens(refusal) {
                    tracing::warn!("credits pay {afforded} tokens of answer at most: asked again within that");
                    body["max_tokens"] = json!(afforded);
                    continue;
                }
            }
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

/// The length of answer the credits left pay, as a refusal 402 of OpenRouter
/// states it ("... but can only afford 124053 ...").
fn afforded_tokens(refusal: &str) -> Option<u64> {
    let rest = refusal.split_once("can only afford ")?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|tokens| *tokens > 0)
}

/// True for the models that set their own temperature and accept only some efforts.
fn is_mistral_5(model: &str) -> bool {
    model.starts_with("mistral-5")
}

/// `sees`: whether the model takes images; when it does not, it is told where they are.
/// Mistral refuses a request holding more than 100 images.
const MOST_IMAGES: usize = 90;

/// Keeps the newest images and puts a line of text where the older ones were:
/// an agent that looks at many screenshots must not end on a refused request.
fn drop_oldest_images(messages: &mut [Value], most: usize) {
    let mut kept = 0;
    for message in messages.iter_mut().rev() {
        let Some(parts) = message["content"].as_array_mut() else {
            continue;
        };
        for part in parts.iter_mut().rev() {
            if part["type"] == "image_url" {
                kept += 1;
                if kept > most {
                    *part = json!({"type": "text", "text": "[An image shown here earlier was left out to make room for newer ones. View the file again if you need it.]"});
                }
            }
        }
    }
}

pub fn request_body(request: &ChatRequest, flavor: Flavor, sees: bool) -> Value {
    let mut messages: Vec<Value> = request.messages.iter().map(|m| wire_message(m, flavor, sees)).collect();
    if matches!(flavor, Flavor::Mistral) {
        drop_oldest_images(&mut messages, MOST_IMAGES);
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
    });
    match flavor {
        Flavor::Mistral => {
            body["prompt_cache_key"] = json!(CACHE_KEY);
            if !is_mistral_5(&request.model) {
                body["temperature"] = json!(0.2);
            }
        }
        // Reasoning models refuse a temperature; usage must be asked for in a stream.
        Flavor::OpenAi | Flavor::Compatible => body["stream_options"] = json!({"include_usage": true}),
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

fn wire_message(message: &Message, flavor: Flavor, sees: bool) -> Value {
    match message {
        Message::System { content } => json!({"role": "system", "content": content}),
        Message::User { content, attachments } if attachments.is_empty() => json!({"role": "user", "content": content}),
        Message::User { content, attachments } => {
            let mut text = content.clone();
            let mut parts: Vec<Value> = Vec::new();
            for attachment in attachments {
                if attachment.is_image() && sees {
                    if let Some(pictures) = attachment.pictures() {
                        parts.extend(pictures.note.map(|note| json!({"type": "text", "text": note})));
                        for (media_type, data) in pictures.parts {
                            let url = format!("data:{media_type};base64,{data}");
                            parts.push(match flavor {
                                Flavor::Mistral => json!({"type": "image_url", "image_url": url}),
                                _ => json!({"type": "image_url", "image_url": {"url": url}}),
                            });
                        }
                        continue;
                    }
                }
                let data = attachment.base64().map(|b64| format!("data:{};base64,{b64}", attachment.media_type));
                match data {
                    Some(url) if attachment.is_pdf() && flavor == Flavor::OpenAi => parts.push(json!({"type": "file", "file": {"file_data": url, "filename": attachment.name}})),
                    _ => text.push_str(&format!("\n\n{}", attachment.as_text())),
                }
            }
            parts.insert(0, json!({"type": "text", "text": text}));
            json!({"role": "user", "content": parts})
        }
        Message::Assistant { content, tool_calls, .. } if tool_calls.is_empty() => {
            json!({"role": "assistant", "content": content})
        }
        Message::Assistant { content, tool_calls, .. } => {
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
                    cache_write_tokens: usage["prompt_tokens_details"]["cache_write_tokens"].as_u64().unwrap_or(0),
                    output_tokens: output,
                    requests: 1,
                    // OpenRouter tells what it charged, in dollars.
                    billed_nanos: usage["cost"].as_f64().filter(|cost| *cost > 0.0).map(|cost| (cost * 1e9).round() as u64).unwrap_or(0),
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
                // No answer holds hundreds of calls: an absurd index is a broken stream, not a size to allocate.
                let index = call["index"].as_u64().map(|i| i as usize).unwrap_or(position).min(255);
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
            raw: None,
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
            messages: vec![Message::user("hi")],
            tools: vec![],
        };
        let body = request_body(&request, Flavor::Mistral, true);
        assert!(body.get("temperature").is_none());
        assert_eq!(body["reasoning_effort"], "high");
        assert!(body.get("tools").is_none());
        request.model = "mistral-large-4".into();
        assert_eq!(request_body(&request, Flavor::Mistral, true)["temperature"], 0.2);
        // OpenAI: no temperature, and the usage asked for in the stream.
        let openai = request_body(&request, Flavor::OpenAi, true);
        assert!(openai.get("temperature").is_none() && openai.get("prompt_cache_key").is_none());
        assert_eq!(openai["stream_options"]["include_usage"], true);
    }

    #[test]
    fn tool_calls_keep_their_wire_shape() {
        let request = ChatRequest {
            model: "m".into(),
            effort: None,
            messages: vec![
                Message::assistant("", vec![ToolCall { id: "abc".into(), name: "read_file".into(), arguments: "{\"path\":\"a\"}".into() }]),
                Message::Tool { tool_call_id: "abc".into(), name: "read_file".into(), content: "x".into() },
            ],
            tools: vec![ToolSpec { name: "read_file", description: "d", parameters: json!({"type": "object"}) }],
        };
        let body = request_body(&request, Flavor::Mistral, true);
        assert_eq!(body["messages"][0]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(body["messages"][1]["tool_call_id"], "abc");
        assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    }

    #[test]
    fn an_image_goes_as_an_image_only_to_a_model_that_sees() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("shot.png");
        std::fs::write(&picture, [0x89, b'P', b'N', b'G']).unwrap();
        let notes = dir.path().join("notes.txt");
        std::fs::write(&notes, "remember the milk").unwrap();
        let attachments = vec![
            crate::provider::Attachment { name: "shot.png".into(), media_type: "image/png".into(), path: picture },
            crate::provider::Attachment { name: "notes.txt".into(), media_type: "text/plain".into(), path: notes },
        ];
        let request = ChatRequest { model: "m".into(), effort: None, messages: vec![Message::User { content: "look".into(), attachments }], tools: vec![] };
        let seeing = request_body(&request, Flavor::OpenAi, true);
        let parts = seeing["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0]["text"].as_str().unwrap().contains("remember the milk"));
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,iVBORw==");
        assert_eq!(request_body(&request, Flavor::Mistral, true)["messages"][0]["content"][1]["image_url"], "data:image/png;base64,iVBORw==");
        let blind = request_body(&request, Flavor::Mistral, false);
        let parts = blind["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        assert!(parts[0]["text"].as_str().unwrap().contains("shot.png (image/png, 4 bytes), saved at"));
    }

    #[test]
    fn mistral_gets_the_newest_images_only_past_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("shot.png");
        std::fs::write(&picture, [0x89, b'P', b'N', b'G']).unwrap();
        let messages: Vec<Message> = (0..120)
            .map(|n| Message::User {
                content: format!("shot {n}"),
                attachments: vec![crate::provider::Attachment { name: "shot.png".into(), media_type: "image/png".into(), path: picture.clone() }],
            })
            .collect();
        let request = ChatRequest { model: "m".into(), effort: None, messages, tools: vec![] };
        let count = |body: &Value| body["messages"].as_array().unwrap().iter().flat_map(|m| m["content"].as_array().unwrap().iter()).filter(|p| p["type"] == "image_url").count();
        let body = request_body(&request, Flavor::Mistral, true);
        assert_eq!(count(&body), MOST_IMAGES);
        assert_eq!(body["messages"][119]["content"][1]["type"], "image_url");
        assert!(body["messages"][0]["content"][1]["text"].as_str().unwrap().contains("left out"));
        assert_eq!(count(&request_body(&request, Flavor::OpenAi, true)), 120);
    }

    #[test]
    fn the_cost_a_provider_tells_counts_instead_of_the_price_list() {
        let mut acc = Accumulator::default();
        acc.push(&json!({"choices": [], "usage": {"prompt_tokens": 194, "completion_tokens": 2, "cost": 0.000484, "prompt_tokens_details": {"cached_tokens": 10, "cache_write_tokens": 100}}}));
        let usage = acc.finish().usage;
        assert_eq!((usage.billed_nanos, usage.cached_tokens, usage.cache_write_tokens), (484_000, 10, 100));
        let cost = crate::catalog::cost_usd("openrouter/some/unknown-model", &usage).unwrap();
        assert!((cost - 0.000484).abs() < 1e-12);
        assert_eq!(crate::catalog::cost_usd("openrouter/some/unknown-model", &Usage { input_tokens: 5, requests: 1, ..Usage::default() }), None);
    }

    #[test]
    fn a_refusal_for_lack_of_credits_says_what_they_pay() {
        let refusal = r#"{"error":{"message":"This request requires more credits, or fewer max_tokens. You requested up to 131072 tokens, but can only afford 124053. To increase, visit https://openrouter.ai/settings/credits","code":402}}"#;
        assert_eq!(afforded_tokens(refusal), Some(124053));
        assert_eq!(afforded_tokens(r#"{"error":{"message":"Insufficient credits"}}"#), None);
        assert_eq!(afforded_tokens("can only afford 0."), None);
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
