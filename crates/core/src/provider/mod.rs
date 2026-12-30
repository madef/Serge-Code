//! Model providers. One trait, one implementation per wire format.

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
    User { content: String },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool { tool_call_id: String, name: String, content: String },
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
            let Some(key) = resolve_key(paths, name, provider) else {
                continue;
            };
            let base = match (provider.kind.as_str(), &provider.base_url) {
                (_, Some(url)) => url.clone(),
                ("mistral", None) => mistral::MISTRAL_BASE.to_string(),
                _ => continue,
            };
            map.insert(name.clone(), Arc::new(mistral::ChatCompletions::new(base, key)));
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
