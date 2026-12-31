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

/// The longest side of an image sent to a provider, in pixels. Beyond it
/// providers shrink the image, and refuse it when a request holds many.
const LONGEST_SIDE: u32 = 2000;

/// An image ready for a provider: its parts as (media type, base64), and
/// what the model is told when it is not the file as it is.
pub struct Pictures {
    pub parts: Vec<(String, String)>,
    pub note: Option<String>,
}

/// Cuts an image too large into PNG parts no side of which is over the
/// limit: made narrower first when it is too wide, then cut from top to
/// bottom. The parts are kept on disk: a conversation is sent again at
/// every step, and an image is cut once.
fn cut(path: &std::path::Path) -> anyhow::Result<Vec<Vec<u8>>> {
    use anyhow::Context;
    use sha2::Digest;
    let meta = std::fs::metadata(path)?;
    let stamp = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let key = sha2::Sha256::digest(format!("{}|{}|{stamp}|{LONGEST_SIDE}", path.display(), meta.len()).as_bytes());
    let name: String = key.iter().take(12).map(|byte| format!("{byte:02x}")).collect();
    let store = dirs::cache_dir().context("no cache folder")?.join("serge-code").join("parts");
    let folder = store.join(&name);
    let read = |folder: &std::path::Path| -> Option<Vec<Vec<u8>>> {
        let mut parts = Vec::new();
        while let Ok(bytes) = std::fs::read(folder.join(format!("{}.png", parts.len()))) {
            parts.push(bytes);
        }
        (!parts.is_empty()).then_some(parts)
    };
    if let Some(parts) = read(&folder) {
        return Ok(parts);
    }
    let mut picture = image::ImageReader::open(path)?.with_guessed_format()?.decode()?;
    if picture.width() > LONGEST_SIDE {
        let height = (picture.height() as u64 * LONGEST_SIDE as u64 / picture.width() as u64).max(1) as u32;
        picture = picture.resize_exact(LONGEST_SIDE, height, image::imageops::FilterType::Triangle);
    }
    let count = picture.height().div_ceil(LONGEST_SIDE).max(1);
    let each = picture.height().div_ceil(count);
    // Written aside then renamed: a folder that exists holds every part.
    let draft = store.join(format!(".{name}-{}", std::process::id()));
    std::fs::create_dir_all(&draft)?;
    for index in 0..count {
        let top = index * each;
        let part = picture.crop_imm(0, top, picture.width(), each.min(picture.height() - top));
        part.save_with_format(draft.join(format!("{index}.png")), image::ImageFormat::Png)?;
    }
    if std::fs::rename(&draft, &folder).is_err() {
        // Another request cut the same image meanwhile.
        let _ = std::fs::remove_dir_all(&draft);
    }
    read(&folder).context("the parts of the image could not be read back")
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

    /// The image as a provider is sent it: whole when it is small enough, else
    /// in parts. A page photographed whole is many screens tall: providers
    /// refuse such an image or shrink it until nothing can be read, so it is
    /// cut into parts a model reads as well as a person does, from top to
    /// bottom. `None` when the file cannot be read.
    pub fn pictures(&self) -> Option<Pictures> {
        use base64::Engine;
        let encode = |bytes: Vec<u8>| base64::engine::general_purpose::STANDARD.encode(bytes);
        let whole = |this: &Self| std::fs::read(&this.path).ok().map(|bytes| Pictures { parts: vec![(this.media_type.clone(), encode(bytes))], note: None });
        // Read from the header alone: most images need nothing more.
        let Ok((width, height)) = image::image_dimensions(&self.path) else {
            return whole(self);
        };
        if width <= LONGEST_SIDE && height <= LONGEST_SIDE {
            return whole(self);
        }
        let parts = match cut(&self.path) {
            Ok(parts) => parts,
            Err(error) => {
                tracing::warn!("{}: too large to send and it could not be cut: {error:#}", self.path.display());
                return Some(Pictures { parts: Vec::new(), note: Some(format!("[{}: an image of {width}×{height} pixels, too large to be shown and it could not be cut into parts]", self.name)) });
            }
        };
        let note = if parts.len() > 1 {
            format!("[{}: an image of {width}×{height} pixels, too tall to be shown whole. It follows in {} parts, from top to bottom.]", self.name, parts.len())
        } else {
            format!("[{}: an image of {width}×{height} pixels, shown smaller.]", self.name)
        };
        Some(Pictures { parts: parts.into_iter().map(|bytes| ("image/png".to_string(), encode(bytes))).collect(), note: Some(note) })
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
    // Ollama's own servers, paid by the token with a key of ollama.com: proposed
    // before the Ollama of the machine, which few have.
    ("ollama-cloud", "https://ollama.com/v1"),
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
    // Ollama's cloud says what each model can do in its own list, not in the OpenAI-shaped one.
    let address = match (provider.kind.as_str(), base.strip_suffix("/v1")) {
        ("ollama-cloud", Some(root)) => format!("{root}/api/tags"),
        _ => format!("{base}/models{limit}"),
    };
    // That list is open to anyone: the key is tried on the balance of the account, which is not.
    if let ("ollama-cloud", Some(root), Some(key)) = (provider.kind.as_str(), base.strip_suffix("/v1"), &key) {
        let tried = http.get(format!("{root}/api/balance")).bearer_auth(key).send().await.with_context(|| format!("cannot reach {root}"))?;
        if matches!(tried.status().as_u16(), 401 | 403) {
            bail!("the provider refused the API key");
        }
    }
    // The same goes for OpenRouter, which tells about a key at an address of its own.
    if let ("openrouter", Some(key)) = (provider.kind.as_str(), &key) {
        let tried = http.get(format!("{base}/key")).bearer_auth(key).send().await.with_context(|| format!("cannot reach {base}"))?;
        if matches!(tried.status().as_u16(), 401 | 403) {
            bail!("the provider refused the API key");
        }
    }
    let mut request = http.get(address);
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
            // Ollama lists what a model can do as words; one that does not converse is not offered.
            let words = item["capabilities"].as_array();
            if words.is_some_and(|words| !words.iter().any(|word| word == "completion")) {
                return None;
            }
            let images = images.or_else(|| words.map(|words| words.iter().any(|word| word == "vision")));
            Some(Listed { id, context, images })
        })
        .collect();
    listed.sort_by(|a, b| a.id.cmp(&b.id));
    listed.dedup_by(|a, b| a.id == b.id);
    Ok(listed)
}

#[cfg(test)]
mod picture_tests {
    use super::*;
    use base64::Engine;

    fn picture(dir: &std::path::Path, name: &str, width: u32, height: u32) -> Attachment {
        let path = dir.join(name);
        image::RgbImage::from_fn(width, height, |_, y| image::Rgb([(y % 251) as u8, 40, 90])).save(&path).unwrap();
        Attachment { name: name.into(), media_type: "image/png".into(), path }
    }

    fn sizes(pictures: &Pictures) -> Vec<(u32, u32)> {
        pictures
            .parts
            .iter()
            .map(|(_, data)| {
                let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
                let image = image::load_from_memory(&bytes).unwrap();
                (image.width(), image.height())
            })
            .collect()
    }

    #[test]
    fn a_page_photographed_whole_is_sent_in_parts_a_model_can_read() {
        let dir = tempfile::tempdir().unwrap();
        // An ordinary image goes as the file it is.
        let small = picture(dir.path(), "small.png", 300, 400);
        let sent = small.pictures().unwrap();
        assert!(sent.note.is_none() && sent.parts.len() == 1);
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(&sent.parts[0].1).unwrap(), std::fs::read(&small.path).unwrap());
        // A page of several screens: cut from top to bottom, nothing lost, and the model is told.
        let tall = picture(dir.path(), "home-390.png", 390, 8881);
        let sent = tall.pictures().unwrap();
        let parts = sizes(&sent);
        assert_eq!(parts.len(), 5);
        assert!(parts.iter().all(|(width, height)| *width == 390 && *height <= LONGEST_SIDE));
        assert_eq!(parts.iter().map(|(_, height)| height).sum::<u32>(), 8881);
        assert!(sent.note.as_deref().unwrap().contains("390×8881") && sent.note.as_deref().unwrap().contains("5 parts"));
        // Cut once: the second time the parts come from the disk, the same.
        assert_eq!(sizes(&tall.pictures().unwrap()), parts);
        // Too wide: made narrower, in one part.
        let wide = picture(dir.path(), "wide.png", 5000, 500);
        assert_eq!(sizes(&wide.pictures().unwrap()), [(2000, 200)]);
    }
}
