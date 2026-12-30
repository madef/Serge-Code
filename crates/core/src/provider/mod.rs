//! Model providers. One trait, one implementation per wire format.

pub mod anthropic;
pub mod mistral;
pub mod scripted;

use crate::config::{resolve_key, split_model, Config, Paths};
use crate::protocol::Usage;
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum Message {
    System { content: String },
    User {
        content: String,
        /// Files the user joined to the message: images, documents, anything.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
    },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        /// The answer as the provider sent it, when it must be sent back
        /// unchanged (Anthropic's thinking blocks are signed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<Value>,
    },
    Tool { tool_call_id: String, name: String, content: String },
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Message::User { content: content.into(), attachments: Vec::new() }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Message::Assistant { content: content.into(), tool_calls, raw: None }
    }
}

/// A file joined to a message, kept on disk with the session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub media_type: String,
    pub path: std::path::PathBuf,
}

/// Longest text file put whole into a message, in bytes.
const INLINE_TEXT: u64 = 200_000;

impl Attachment {
    pub fn is_image(&self) -> bool {
        matches!(self.media_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
    }

    pub fn is_pdf(&self) -> bool {
        self.media_type == "application/pdf"
    }

    pub fn base64(&self) -> Option<String> {
        use base64::Engine;
        std::fs::read(&self.path).ok().map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// What a model that cannot take the file itself is told about it: the
    /// text of a text file, or where the file is so that tools can read it.
    pub fn as_text(&self) -> String {
        let size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if !self.is_image() && !self.is_pdf() && size <= INLINE_TEXT {
            if let Ok(text) = std::fs::read_to_string(&self.path) {
                return format!("[Attached file: {}]\n{text}\n[End of {}]", self.name, self.name);
            }
        }
        format!("[Attached file: {} ({}, {size} bytes), saved at {}. Read it with your tools if you need it.]", self.name, self.media_type, self.path.display())
    }
}

/// The media type of a file, from its name.
pub fn media_type_of(name: &str) -> &'static str {
    let extension = name.rsplit('.').next().unwrap_or("").to_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "md" | "txt" | "log" | "csv" | "toml" | "yaml" | "yml" | "html" | "css" | "js" | "ts" | "py" | "rs" | "php" | "sh" | "xml" | "sql" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON text, as the model wrote it.
    pub arguments: String,
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    /// Model name as the provider knows it, without the provider prefix.
    pub model: String,
    pub effort: Option<String>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub finish_reason: Option<String>,
    /// See [`Message::Assistant::raw`].
    pub raw: Option<Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("the provider refused the API key")]
    Auth,
    #[error("the provider answered {status}: {body}")]
    Http { status: u16, body: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected answer from the provider: {0}")]
    Protocol(String),
}

#[async_trait]
pub trait Provider: Send + Sync {
    /// Sends one request. Text is pushed to `deltas` as it is written.
    async fn chat(
        &self,
        request: ChatRequest,
        deltas: Option<UnboundedSender<String>>,
    ) -> Result<ChatResponse, ProviderError>;
}

/// The providers of the configuration, by name.
#[derive(Default, Clone)]
pub struct Providers {
    map: HashMap<String, Arc<dyn Provider>>,
}

impl Providers {
    pub fn from_config(paths: &Paths, config: &Config) -> Self {
        let mut map: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        for (name, provider) in &config.providers {
            if let Some(built) = build(paths, name, provider) {
                map.insert(name.clone(), built);
            }
        }
        Self { map }
    }

    /// Every model goes to the same provider: for tests.
    pub fn single(name: &str, provider: Arc<dyn Provider>) -> Self {
        let mut map = HashMap::new();
        map.insert(name.to_string(), provider);
        Self { map }
    }

    /// Resolves "provider/model" to the provider and the bare model name.
    pub fn resolve(&self, reference: &str) -> Result<(Arc<dyn Provider>, String)> {
        let (name, model) = split_model(reference)?;
        match self.map.get(name) {
            Some(provider) => Ok((provider.clone(), model.to_string())),
            None if self.map.is_empty() => bail!("no provider has an API key"),
            None => Err(anyhow::anyhow!("provider \"{name}\" is not configured or has no API key"))
                .context(format!("model {reference}")),
        }
    }
}

/// The kinds of provider Serge Code can talk to, with their usual address.
pub const KINDS: &[(&str, &str)] = &[
    ("mistral", "https://api.mistral.ai/v1"),
    ("anthropic", "https://api.anthropic.com/v1"),
    ("openai", "https://api.openai.com/v1"),
    ("openrouter", "https://openrouter.ai/api/v1"),
    ("zai", "https://api.z.ai/api/paas/v4"),
    ("ollama", "http://localhost:11434/v1"),
    ("openai-compatible", ""),
];

pub fn base_url(provider: &crate::config::ProviderConfig) -> Option<String> {
    let usual = KINDS.iter().find(|(kind, _)| *kind == provider.kind).map(|(_, url)| url.to_string()).filter(|url| !url.is_empty());
    provider.base_url.clone().filter(|url| !url.is_empty()).or(usual).map(|url| url.trim_end_matches('/').to_string())
}

fn build(paths: &Paths, name: &str, provider: &crate::config::ProviderConfig) -> Option<Arc<dyn Provider>> {
    let base = base_url(provider)?;
    // A local Ollama asks for no key; every other kind does.
    let key = resolve_key(paths, name, provider).or_else(|| (provider.kind == "ollama").then(|| "ollama".to_string()))?;
    Some(match provider.kind.as_str() {
        "anthropic" => Arc::new(anthropic::Anthropic::new(base, key)),
        "mistral" => Arc::new(mistral::ChatCompletions::new(base, key, mistral::Flavor::Mistral, name)),
        "openai" => Arc::new(mistral::ChatCompletions::new(base, key, mistral::Flavor::OpenAi, name)),
        _ => Arc::new(mistral::ChatCompletions::new(base, key, mistral::Flavor::Compatible, name)),
    })
}

/// A model as a provider lists it.
#[derive(Debug, Clone, Serialize)]
pub struct Listed {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
}

/// Asks a provider for its models. It is also the test that the key works.
pub async fn list_models(paths: &Paths, name: &str, provider: &crate::config::ProviderConfig) -> Result<Vec<Listed>> {
    let base = base_url(provider).context("this provider needs an address (base_url)")?;
    let key = resolve_key(paths, name, provider);
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build()?;
    let limit = if provider.kind == "anthropic" { "?limit=1000" } else { "" };
    let mut request = http.get(format!("{base}/models{limit}"));
    if provider.kind == "anthropic" {
        request = request.header("anthropic-version", anthropic::VERSION);
        if let Some(key) = &key {
            request = request.header("x-api-key", key);
        }
    } else if let Some(key) = &key {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.with_context(|| format!("cannot reach {base}"))?;
    let status = response.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        bail!("the provider refused the API key");
    }
    if !status.is_success() {
        bail!("the provider answered {status} to the list of models");
    }
    let body: Value = response.json().await.context("unreadable list of models")?;
    let items = body["data"].as_array().or_else(|| body["models"].as_array()).or_else(|| body.as_array()).cloned().unwrap_or_default();
    let mut listed: Vec<Listed> = items
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str().or_else(|| item["name"].as_str())?.to_string();
            let context = ["max_context_length", "max_input_tokens", "context_length"].iter().find_map(|field| item[*field].as_u64());
            let images = item["capabilities"]["vision"].as_bool().or_else(|| item["capabilities"]["image_input"]["supported"].as_bool());
            Some(Listed { id, context, images })
        })
        .collect();
    listed.sort_by(|a, b| a.id.cmp(&b.id));
    listed.dedup_by(|a, b| a.id == b.id);
    Ok(listed)
}
