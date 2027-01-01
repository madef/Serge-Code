//! Connectors: the MCP servers whose tools are handed to the model that talks
//! to the user, beside Serge Code's own tools.
//!
//! A connector is an address. Serge Code speaks to it in JSON-RPC sent by
//! `POST` (the "Streamable HTTP" transport): `initialize`, `tools/list`,
//! `tools/call`. The server answers in JSON, or with a stream of events one
//! `data:` line of which carries the answer.
//!
//! A server that wants to know who calls is reached either with a token the
//! user gives, or by signing in (OAuth 2.1): the server's own card says where
//! its authorization server is, Serge Code registers there as an application
//! without a secret, the user signs in with a browser, and the code the
//! browser comes back with is exchanged for an access token and a token to
//! renew it. The browser need not be on this machine: whoever holds the
//! address it ended on hands it back with `finish`.
//!
//! Everything is kept in one file of the configuration folder, readable by
//! its owner only, and out of the reach of the tools.

use crate::config::{write_whole, Paths};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The revision of the protocol Serge Code asks for; the server may answer with another.
const PROTOCOL: &str = "2025-06-18";
/// An access token that ends sooner than this is renewed before it is used.
const MARGIN: i64 = 120;
/// The longest name a provider accepts for a tool.
const LONGEST_NAME: usize = 64;

/// A tool a server offers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub schema: Value,
    /// The server says the tool only reads. Without that word it is taken
    /// for a tool that changes something.
    #[serde(default)]
    pub read_only: bool,
}

impl Tool {
    fn from_definition(value: &Value) -> Option<Tool> {
        let name = value["name"].as_str()?.trim().to_string();
        if name.is_empty() {
            return None;
        }
        let title = value["title"].as_str().or_else(|| value["annotations"]["title"].as_str()).unwrap_or_default();
        let schema = if value["inputSchema"].is_object() { value["inputSchema"].clone() } else { json!({"type": "object", "properties": {}}) };
        Some(Tool {
            name,
            title: title.trim().to_string(),
            description: value["description"].as_str().unwrap_or_default().to_string(),
            schema,
            read_only: value["annotations"]["readOnlyHint"] == true,
        })
    }
}

/// What signing in left: where tokens are renewed, and the tokens.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Signed {
    pub issuer: String,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// The address the registration was made for: another one registers again.
    #[serde(default)]
    pub redirect: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    /// End of the access token, in seconds since 1970. 0: not told.
    #[serde(default)]
    pub expires_at: i64,
}

fn yes() -> bool {
    true
}

fn writes() -> String {
    "writes".into()
}

/// When the user is asked before a tool is called.
pub const CONFIRMS: [&str; 3] = ["writes", "always", "never"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub name: String,
    pub url: String,
    /// "writes" (the default): asked before a tool that is not marked as
    /// read-only. "always": before every tool. "never": no question.
    #[serde(default = "writes")]
    pub confirm: String,
    /// The tools the user said never to ask about again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// A token given by the user, sent as it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<Signed>,
    /// The tools as the server last listed them.
    #[serde(default)]
    pub tools: Vec<Tool>,
    /// Why the server could not be used the last time, when it could not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// The server refused whoever called: signing in, or a token, is needed.
    #[serde(default)]
    pub locked: bool,
}

impl Connector {
    /// "off", "sign_in" (the server wants to know who calls), "error" or "ready".
    pub fn state(&self) -> &'static str {
        if !self.enabled {
            "off"
        } else if self.locked {
            "sign_in"
        } else if !self.error.is_empty() {
            "error"
        } else {
            "ready"
        }
    }

    fn auth(&self) -> &'static str {
        if !self.token.is_empty() {
            "token"
        } else if self.signed.as_ref().is_some_and(|s| !s.access_token.is_empty() || !s.refresh_token.is_empty()) {
            "oauth"
        } else {
            "none"
        }
    }

    /// What the screens are told: everything but the tokens.
    pub fn described(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|tool| {
                json!({"name": tool.name, "title": tool.title, "description": crate::tools::first_line(&tool.description, 200),
                       "read_only": tool.read_only, "trusted": self.trusted.contains(&tool.name)})
            })
            .collect();
        json!({"name": self.name, "url": self.url, "state": self.state(), "auth": self.auth(), "confirm": self.confirm,
               "enabled": self.enabled, "error": self.error, "tools": tools})
    }
}

/// A tool as a model is offered it.
#[derive(Debug, Clone)]
pub struct Offered {
    /// `mcp__connector__tool`, within what a provider accepts.
    pub name: String,
    pub connector: String,
    pub tool: Tool,
}

/// Why a request to a server failed.
#[derive(Debug, PartialEq)]
enum Failure {
    /// 401 or 403: the server does not know who calls.
    Refused,
    Other(String),
}

#[derive(Clone)]
struct Session {
    id: Option<String>,
    version: String,
}

/// A sign-in under way: what is needed to end it when the browser comes back.
struct Pending {
    connector: String,
    verifier: String,
    redirect: String,
    card: Card,
    client_id: String,
    client_secret: String,
}

/// The addresses of an authorization server.
#[derive(Debug, Clone, PartialEq)]
struct Card {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    scopes: Vec<String>,
}

pub struct Hub {
    file: PathBuf,
    http: reqwest::Client,
    connectors: Mutex<Vec<Connector>>,
    sessions: Mutex<HashMap<String, Session>>,
    next_id: AtomicU64,
    /// Sign-ins under way, by their `state`.
    pending: Mutex<HashMap<String, Pending>>,
    /// One renewal at a time: some servers change the renewal token at each
    /// use, and two renewals at once would lose it.
    renewing: tokio::sync::Mutex<()>,
    /// The page that waits for the browser on this machine, when there is one.
    waiting: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn random(bytes: usize) -> Result<String, String> {
    use std::io::Read;
    let mut buffer = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buffer)).map_err(|_| "no random source".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer))
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| bytes.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (_, Some(byte)) => {
                out.push(byte);
                i += 2;
            }
            (b'+', _) => out.push(b' '),
            (other, _) => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect::<Vec<_>>().join("&")
}

/// The parameters of the address a browser ended on: the whole address, or
/// only what follows its question mark.
fn parameters(callback: &str) -> HashMap<String, String> {
    let callback = callback.trim();
    let query = callback.split_once('?').map(|(_, query)| query).unwrap_or(callback);
    let query = query.split('#').next().unwrap_or("");
    query.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (decode(name), decode(value))).collect()
}

fn origin(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").unwrap_or(("https", address));
    format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest))
}

/// `https://host/.well-known/<kind>/<path>`: where the card of a resource is.
fn well_known(address: &str, kind: &str) -> String {
    let base = origin(address);
    let path = address.trim_end_matches('/').strip_prefix(&base).unwrap_or("");
    format!("{base}/.well-known/{kind}{path}")
}

/// Whether a sign-in may come back to this address with a page of this machine.
fn local_port(redirect: &str) -> Option<u16> {
    let rest = redirect.strip_prefix("http://127.0.0.1:").or_else(|| redirect.strip_prefix("http://localhost:"))?;
    rest.split('/').next()?.parse().ok()
}

fn reach(error: &reqwest::Error) -> String {
    // Never the address: it may carry a secret.
    if error.is_timeout() {
        "the server did not answer in time".into()
    } else if error.is_connect() {
        "the server cannot be reached".into()
    } else {
        "the exchange with the server failed".into()
    }
}

/// The name a model calls a tool by. What a provider would refuse is
/// replaced, and a name too long is cut and told apart by a mark of its own.
pub fn full_name(connector: &str, tool: &str) -> String {
    let clean = |text: &str| text.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>();
    let name = format!("mcp__{}__{}", clean(connector), clean(tool));
    if name.len() <= LONGEST_NAME {
        return name;
    }
    let mark: String = Sha256::digest(format!("{connector}\n{tool}").as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}_{mark}", &name[..LONGEST_NAME - 9])
}

/// The answer to request `id` in a stream of events.
fn from_events(text: &str, id: &Value) -> Option<Value> {
    let mut data = String::new();
    let mut found = None;
    for line in text.lines().chain(std::iter::once("")) {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(message) = serde_json::from_str::<Value>(&data) {
                if (message.get("result").is_some() || message.get("error").is_some()) && &message["id"] == id {
                    found = Some(message);
                }
            }
            data.clear();
        }
    }
    found
}

fn rpc_result(status: u16, message: Option<Value>) -> Result<Value, Failure> {
    let Some(message) = message else {
        return Err(Failure::Other(format!("the server's answer cannot be read (status {status})")));
    };
    if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
        return Err(Failure::Other(crate::tools::first_line(error["message"].as_str().unwrap_or("the server reported an error"), 300)));
    }
    message.get("result").cloned().ok_or_else(|| Failure::Other(format!("the server answered without a result (status {status})")))
}

/// What a call returned, as text for a model.
fn result_text(result: &Value) -> String {
    let mut parts = Vec::new();
    for item in result["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("text") => parts.push(item["text"].as_str().unwrap_or_default().to_string()),
            Some("resource") if item["resource"]["text"].is_string() => parts.push(item["resource"]["text"].as_str().unwrap_or_default().to_string()),
            Some(kind @ ("image" | "audio")) => parts.push(format!("[{kind} left out: {}]", item["mimeType"].as_str().unwrap_or("unknown type"))),
            _ => parts.push(item.to_string()),
        }
    }
    let text = parts.join("\n");
    if text.trim().is_empty() {
        if let Some(structured) = result.get("structuredContent").filter(|s| !s.is_null()) {
            return structured.to_string();
        }
    }
    text
}

fn error_text(value: &Value) -> String {
    let text = value["error_description"].as_str().or_else(|| value["error"].as_str()).unwrap_or("no reason given");
    crate::tools::first_line(text, 200)
}

impl Hub {
    pub fn load(paths: &Paths) -> Arc<Self> {
        let file = paths.config_dir.join("connectors.json");
        let connectors: Vec<Connector> = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                tracing::error!("{} cannot be understood, the connectors are left aside: {error}", file.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        for connector in &connectors {
            Self::hide(connector);
        }
        let http = reqwest::Client::builder().timeout(Duration::from_secs(120)).build().unwrap_or_default();
        Arc::new(Self {
            file,
            http,
            connectors: Mutex::new(connectors),
            sessions: Mutex::default(),
            next_id: AtomicU64::new(1),
            pending: Mutex::default(),
            renewing: tokio::sync::Mutex::new(()),
            waiting: Mutex::default(),
        })
    }

    /// The tokens of a connector are keys like the others: never shown.
    fn hide(connector: &Connector) {
        crate::secrets::register(&connector.token);
        if let Some(signed) = &connector.signed {
            crate::secrets::register(&signed.access_token);
            crate::secrets::register(&signed.refresh_token);
            crate::secrets::register(&signed.client_secret);
        }
    }

    fn save(&self, connectors: &[Connector]) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(connectors).map_err(|e| e.to_string())?;
        write_whole(&self.file, &text, true).map_err(|e| format!("{e:#}"))
    }

    pub fn list(&self) -> Vec<Connector> {
        self.connectors.lock().unwrap().clone()
    }

    fn get(&self, name: &str) -> Result<Connector, String> {
        self.connectors.lock().unwrap().iter().find(|c| c.name == name).cloned().ok_or_else(|| format!("unknown_connector: {name}"))
    }

    /// Changes a connector and writes the file.
    fn change<T>(&self, name: &str, change: impl FnOnce(&mut Connector) -> T) -> Result<T, String> {
        let mut connectors = self.connectors.lock().unwrap();
        let connector = connectors.iter_mut().find(|c| c.name == name).ok_or_else(|| format!("unknown_connector: {name}"))?;
        let out = change(connector);
        Self::hide(connector);
        self.save(&connectors)?;
        Ok(out)
    }

    pub fn describe(&self) -> Value {
        json!({"connectors": self.list().iter().map(Connector::described).collect::<Vec<_>>(), "confirms": CONFIRMS})
    }

    /// The tools offered to a model: those of the connectors that can be used.
    pub fn offered(&self) -> Vec<Offered> {
        let mut offered = Vec::new();
        for connector in self.connectors.lock().unwrap().iter().filter(|c| c.enabled && !c.locked) {
            for tool in &connector.tools {
                offered.push(Offered { name: full_name(&connector.name, &tool.name), connector: connector.name.clone(), tool: tool.clone() });
            }
        }
        offered
    }

    pub fn find(&self, full: &str) -> Option<Offered> {
        self.offered().into_iter().find(|o| o.name == full)
    }

    /// Whether the user is asked before this tool is called.
    pub fn asks(&self, offered: &Offered) -> bool {
        let Ok(connector) = self.get(&offered.connector) else { return true };
        if connector.trusted.contains(&offered.tool.name) {
            return false;
        }
        match connector.confirm.as_str() {
            "never" => false,
            "always" => true,
            _ => !offered.tool.read_only,
        }
    }

    /// The user said not to ask about this tool again.
    pub fn trust(&self, connector: &str, tool: &str, trusted: bool) -> Result<(), String> {
        self.change(connector, |c| {
            c.trusted.retain(|t| t != tool);
            if trusted {
                c.trusted.push(tool.to_string());
            }
        })
    }

    /// Adds a connector, or replaces the one of that name, then lists its tools.
    pub async fn add(&self, name: &str, url: &str, token: Option<String>, confirm: Option<String>) -> Result<Value, String> {
        let (name, url) = (name.trim(), url.trim());
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("bad_name: the name of a connector is made of letters, digits and dashes".into());
        }
        // In the clear only towards this machine: a token would travel readable.
        if !url.starts_with("https://") && local_port(url).is_none() {
            return Err("bad_url: the address of a connector starts with https://".into());
        }
        let confirm = confirm.unwrap_or_else(writes);
        if !CONFIRMS.contains(&confirm.as_str()) {
            return Err(format!("bad_confirm: {confirm} (one of {})", CONFIRMS.join(", ")));
        }
        let connector = Connector {
            name: name.to_string(),
            url: url.to_string(),
            confirm,
            trusted: Vec::new(),
            enabled: true,
            token: token.map(|t| t.trim().to_string()).unwrap_or_default(),
            signed: None,
            tools: Vec::new(),
            error: String::new(),
            locked: false,
        };
        {
            let mut connectors = self.connectors.lock().unwrap();
            // The same server under the same name keeps what signing in left.
            let kept = connectors.iter().find(|c| c.name == name && c.url == url).and_then(|c| c.signed.clone());
            connectors.retain(|c| c.name != name);
            connectors.push(Connector { signed: kept, ..connector });
            connectors.sort_by(|a, b| a.name.cmp(&b.name));
            Self::hide(connectors.iter().find(|c| c.name == name).expect("just added"));
            self.save(&connectors)?;
        }
        self.sessions.lock().unwrap().remove(name);
        self.refresh(name).await;
        Ok(self.get(name)?.described())
    }

    pub fn remove(&self, name: &str) -> Result<(), String> {
        let mut connectors = self.connectors.lock().unwrap();
        if !connectors.iter().any(|c| c.name == name) {
            return Err(format!("unknown_connector: {name}"));
        }
        connectors.retain(|c| c.name != name);
        self.sessions.lock().unwrap().remove(name);
        self.save(&connectors)
    }

    /// Changes how a connector is used. A new token is tried at once.
    pub async fn set(&self, name: &str, confirm: Option<String>, enabled: Option<bool>, token: Option<String>) -> Result<Value, String> {
        if let Some(confirm) = &confirm {
            if !CONFIRMS.contains(&confirm.as_str()) {
                return Err(format!("bad_confirm: {confirm} (one of {})", CONFIRMS.join(", ")));
            }
        }
        let retry = token.is_some() || enabled == Some(true);
        self.change(name, |c| {
            if let Some(confirm) = confirm {
                c.confirm = confirm;
            }
            if let Some(enabled) = enabled {
                c.enabled = enabled;
            }
            if let Some(token) = token {
                c.token = token.trim().to_string();
            }
        })?;
        if retry {
            self.sessions.lock().unwrap().remove(name);
            self.refresh(name).await;
        }
        Ok(self.get(name)?.described())
    }

    /// Lists again the tools of every connector in use: at the start of the service.
    pub async fn refresh_all(&self) {
        for connector in self.list().into_iter().filter(|c| c.enabled) {
            self.refresh(&connector.name).await;
        }
    }

    /// Lists the tools of a connector again. What failed is written on the
    /// connector; the tools it had are kept, the server may only be away.
    pub async fn refresh(&self, name: &str) {
        let listed = self.list_tools(name).await;
        let _ = self.change(name, |c| match listed {
            Ok(tools) => {
                c.tools = tools;
                c.error.clear();
                c.locked = false;
            }
            Err(Failure::Refused) => {
                c.locked = true;
                c.error.clear();
            }
            Err(Failure::Other(text)) => c.error = text,
        });
    }

    async fn list_tools(&self, name: &str) -> Result<Vec<Tool>, Failure> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|c| json!({"cursor": c})).unwrap_or_else(|| json!({}));
            let page = self.request(name, "tools/list", params).await?;
            tools.extend(page["tools"].as_array().into_iter().flatten().filter_map(Tool::from_definition));
            let next = page["nextCursor"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
            // A server that hands the same page again would never end.
            if next.is_none() || next == cursor {
                return Ok(tools);
            }
            cursor = next;
        }
    }

    /// Calls a tool. Ok: what it returned, and whether the tool itself
    /// reported an error.
    pub async fn call(&self, offered: &Offered, arguments: &Value) -> Result<(String, bool), String> {
        let params = json!({"name": offered.tool.name, "arguments": arguments});
        match self.request(&offered.connector, "tools/call", params).await {
            Ok(result) => Ok((result_text(&result), result["isError"] == true)),
            Err(Failure::Refused) => {
                let _ = self.change(&offered.connector, |c| c.locked = true);
                Err(format!("the connector {} refused the call: the user has to sign in to it again (/mcp). Tell them.", offered.connector))
            }
            Err(Failure::Other(text)) => Err(text),
        }
    }

    /// The token to send: the one the user gave, else the one signing in
    /// left, renewed when it is about to end.
    async fn bearer(&self, name: &str, renew: bool) -> Result<String, Failure> {
        let connector = self.get(name).map_err(Failure::Other)?;
        if !connector.token.is_empty() {
            return Ok(connector.token);
        }
        let Some(signed) = connector.signed else { return Ok(String::new()) };
        let ending = signed.expires_at != 0 && signed.expires_at - now() < MARGIN;
        if !(renew || ending || signed.access_token.is_empty()) || signed.refresh_token.is_empty() {
            return Ok(signed.access_token);
        }
        let _one = self.renewing.lock().await;
        // Another call may have renewed it while this one waited.
        let signed = self.get(name).map_err(Failure::Other)?.signed.unwrap_or(signed);
        if !renew && signed.expires_at != 0 && signed.expires_at - now() >= MARGIN {
            return Ok(signed.access_token);
        }
        let mut pairs = vec![("grant_type", "refresh_token"), ("refresh_token", signed.refresh_token.as_str()), ("client_id", signed.client_id.as_str())];
        if !signed.client_secret.is_empty() {
            pairs.push(("client_secret", signed.client_secret.as_str()));
        }
        let response = self
            .http
            .post(&signed.token_endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(form(&pairs))
            .send()
            .await
            .map_err(|e| Failure::Other(reach(&e)))?;
        let refused = response.status().is_client_error();
        let value: Value = response.json().await.unwrap_or(Value::Null);
        let Some(access) = value["access_token"].as_str().filter(|t| !t.is_empty()) else {
            // The renewal token no longer holds: only signing in again will do.
            return Err(if refused { Failure::Refused } else { Failure::Other(format!("the token could not be renewed ({})", error_text(&value))) });
        };
        let renewed = Signed {
            access_token: access.to_string(),
            refresh_token: value["refresh_token"].as_str().filter(|t| !t.is_empty()).unwrap_or(&signed.refresh_token).to_string(),
            expires_at: value["expires_in"].as_i64().map(|seconds| now() + seconds).unwrap_or(0),
            ..signed
        };
        let token = renewed.access_token.clone();
        self.change(name, |c| c.signed = Some(renewed)).map_err(Failure::Other)?;
        Ok(token)
    }

    /// One request, its session opened when needed. A session the server
    /// forgot is opened again, and a token it refuses is renewed, once each.
    async fn request(&self, name: &str, method: &str, params: Value) -> Result<Value, Failure> {
        let url = self.get(name).map_err(Failure::Other)?.url;
        let mut renew = false;
        let mut reopened = false;
        loop {
            let token = self.bearer(name, renew).await?;
            let outcome = async {
                let session = self.session(name, &url, &token).await?;
                let id = self.next_id.fetch_add(1, Ordering::SeqCst);
                let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
                let (status, _, answer) = self.post(&url, &token, Some(&session), &body).await?;
                Ok::<_, Failure>((status, session.id.is_some(), answer))
            }
            .await;
            match outcome {
                Ok((404, true, _)) if !reopened => {
                    reopened = true;
                    self.sessions.lock().unwrap().remove(name);
                }
                Ok((status, _, answer)) => return rpc_result(status, answer),
                Err(Failure::Refused) if !renew => {
                    // Only a token that can be renewed is worth a second try.
                    let renewable = self.get(name).ok().is_some_and(|c| c.token.is_empty() && c.signed.is_some_and(|s| !s.refresh_token.is_empty()));
                    if !renewable {
                        return Err(Failure::Refused);
                    }
                    renew = true;
                    self.sessions.lock().unwrap().remove(name);
                }
                Err(failure) => return Err(failure),
            }
        }
    }

    async fn session(&self, name: &str, url: &str, token: &str) -> Result<Session, Failure> {
        if let Some(session) = self.sessions.lock().unwrap().get(name).cloned() {
            return Ok(session);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {
            "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Serge Code", "version": crate::VERSION}}});
        let (status, session_id, answer) = self.post(url, token, None, &body).await?;
        let result = rpc_result(status, answer)?;
        let session = Session { id: session_id, version: result["protocolVersion"].as_str().unwrap_or(PROTOCOL).to_string() };
        // The protocol wants this word before any other request; its answer says nothing.
        let _ = self.post(url, token, Some(&session), &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        self.sessions.lock().unwrap().insert(name.to_string(), session.clone());
        Ok(session)
    }

    /// One `POST`. Returns the status, the session the server named, and the
    /// JSON-RPC message it answered with, when it answered with one.
    async fn post(&self, url: &str, token: &str, session: Option<&Session>, body: &Value) -> Result<(u16, Option<String>, Option<Value>), Failure> {
        let mut request = self.http.post(url).header("Accept", "application/json, text/event-stream").json(body);
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(session) = session {
            request = request.header("MCP-Protocol-Version", &session.version);
            if let Some(id) = &session.id {
                request = request.header("Mcp-Session-Id", id);
            }
        }
        let response = request.send().await.map_err(|e| Failure::Other(reach(&e)))?;
        let status = response.status().as_u16();
        if status == 401 || status == 403 {
            return Err(Failure::Refused);
        }
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let session_id = header("mcp-session-id");
        let stream = header("content-type").is_some_and(|t| t.contains("text/event-stream"));
        let text = response.text().await.map_err(|e| Failure::Other(reach(&e)))?;
        let message = if stream { from_events(&text, &body["id"]) } else { serde_json::from_str(&text).ok() };
        Ok((status, session_id, message))
    }

    // --- Signing in ------------------------------------------------------

    async fn get_json(&self, url: &str) -> Option<Value> {
        let response = self.http.get(url).header("Accept", "application/json").send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json().await.ok()
    }

    /// Reads the card of the server and the one of its authorization server.
    async fn discover(&self, address: &str) -> Result<Card, String> {
        let resource = match self.get_json(&well_known(address, "oauth-protected-resource")).await {
            Some(card) => card,
            None => self.get_json(&format!("{}/.well-known/oauth-protected-resource", origin(address))).await.unwrap_or(Value::Null),
        };
        let server = resource["authorization_servers"][0].as_str().map(|s| s.trim_end_matches('/').to_string()).unwrap_or_else(|| origin(address));
        let mut card = None;
        for kind in ["oauth-authorization-server", "openid-configuration"] {
            card = self.get_json(&well_known(&server, kind)).await;
            if card.is_some() {
                break;
            }
        }
        let card = card.ok_or("no_sign_in: this server does not offer to sign in; give it a token instead")?;
        let text = |key: &str| card[key].as_str().unwrap_or_default().to_string();
        let scopes = |value: &Value| value["scopes_supported"].as_array().map(|list| list.iter().filter_map(|s| s.as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default();
        let found = Card {
            issuer: text("issuer"),
            authorization_endpoint: text("authorization_endpoint"),
            token_endpoint: text("token_endpoint"),
            registration_endpoint: text("registration_endpoint"),
            scopes: Some(scopes(&resource)).filter(|s| !s.is_empty()).unwrap_or_else(|| scopes(&card)),
        };
        if found.authorization_endpoint.is_empty() || found.token_endpoint.is_empty() {
            return Err("no_sign_in: the card of this server's authorization server is incomplete".into());
        }
        Ok(found)
    }

    async fn register(&self, card: &Card, redirect: &str) -> Result<(String, String), String> {
        if card.registration_endpoint.is_empty() {
            return Err("no_sign_in: this server does not let an application register by itself; give it a token instead".into());
        }
        let body = json!({"client_name": "Serge Code", "redirect_uris": [redirect], "grant_types": ["authorization_code", "refresh_token"],
                          "response_types": ["code"], "token_endpoint_auth_method": "none"});
        let response = self.http.post(&card.registration_endpoint).json(&body).send().await.map_err(|e| reach(&e))?;
        let status = response.status().as_u16();
        let value: Value = response.json().await.unwrap_or(Value::Null);
        match value["client_id"].as_str() {
            Some(id) if (200..300).contains(&status) => Ok((id.to_string(), value["client_secret"].as_str().unwrap_or_default().to_string())),
            _ => Err(format!("registration_refused: the server refused to register Serge Code with the return address {redirect} ({status}, {})", error_text(&value))),
        }
    }

    /// Starts signing in to a connector. Returns the page to open in a
    /// browser. `redirect` is where the browser is sent back with the code:
    /// a page of this machine is served by Serge Code itself; any other
    /// address is the caller's, who hands what it received to `finish`.
    pub async fn sign_in(self: &Arc<Self>, name: &str, redirect: &str) -> Result<String, String> {
        let connector = self.get(name)?;
        let redirect = redirect.trim().to_string();
        let card = self.discover(&connector.url).await?;
        // Registered already with this server for this return address: kept.
        let known = connector.signed.filter(|s| s.issuer == card.issuer && s.redirect == redirect && !s.client_id.is_empty());
        let (client_id, client_secret) = match known {
            Some(signed) => (signed.client_id, signed.client_secret),
            None => {
                let (client_id, client_secret) = self.register(&card, &redirect).await?;
                // Kept at once: a sign-in given up does not register again.
                let registered = Signed { issuer: card.issuer.clone(), token_endpoint: card.token_endpoint.clone(), client_id: client_id.clone(), client_secret: client_secret.clone(), redirect: redirect.clone(), ..Signed::default() };
                self.change(name, |c| c.signed = Some(registered))?;
                (client_id, client_secret)
            }
        };
        let verifier = random(48)?;
        let state = random(18)?;
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let scope = card.scopes.join(" ");
        let mut pairs = vec![
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("resource", connector.url.as_str()),
        ];
        if !scope.is_empty() {
            pairs.push(("scope", scope.as_str()));
        }
        let separator = if card.authorization_endpoint.contains('?') { '&' } else { '?' };
        let page = format!("{}{separator}{}", card.authorization_endpoint, form(&pairs));
        {
            let mut pending = self.pending.lock().unwrap();
            // A sign-in started again replaces the one that was waiting.
            pending.retain(|_, p| p.connector != name);
            pending.insert(state, Pending { connector: name.to_string(), verifier, redirect: redirect.clone(), card, client_id, client_secret });
        }
        if let Some(port) = local_port(&redirect) {
            self.wait_locally(port).await?;
        }
        Ok(page)
    }

    /// Serves the page the browser comes back to, on this machine.
    async fn wait_locally(self: &Arc<Self>, port: u16) -> Result<(), String> {
        if let Some(earlier) = self.waiting.lock().unwrap().take() {
            earlier.abort();
        }
        let mut listener = None;
        // The page of an earlier sign-in may take a moment to let go of the port.
        for _ in 0..20 {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(bound) => {
                    listener = Some(bound);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        let listener = listener.ok_or_else(|| format!("port_taken: port {port} of this machine is taken; choose another return address ([mcp] redirect)"))?;
        let hub = self.clone();
        let task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let mut buffer = vec![0u8; 8192];
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let target = request.split_whitespace().nth(1).unwrap_or("").to_string();
                if !target.contains("state=") {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    continue;
                }
                let told = match hub.finish(&target).await {
                    Ok(name) => format!("Serge Code is signed in to {name}. This page can be closed."),
                    Err(error) => format!("Signing in failed: {error}"),
                };
                let body = format!("<!doctype html><meta charset=\"utf-8\"><title>Serge Code</title><p style=\"font-family:sans-serif;padding:2em\">{}</p>", told.replace('<', "&lt;"));
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                if hub.pending.lock().unwrap().is_empty() {
                    return;
                }
            }
        });
        *self.waiting.lock().unwrap() = Some(task);
        Ok(())
    }

    /// Ends a sign-in with the address the browser was sent back to (whole,
    /// or only its parameters). Returns the name of the connector.
    pub async fn finish(&self, callback: &str) -> Result<String, String> {
        let given = parameters(callback);
        let state = given.get("state").cloned().unwrap_or_default();
        let Some(pending) = self.pending.lock().unwrap().remove(&state) else {
            return Err("unknown_sign_in: no sign-in waits for this address; start it again".into());
        };
        if let Some(error) = given.get("error") {
            return Err(format!("sign_in_refused: {}", crate::tools::first_line(given.get("error_description").unwrap_or(error), 200)));
        }
        let code = given.get("code").filter(|c| !c.is_empty()).ok_or("sign_in_refused: the address carries no code")?;
        let url = self.get(&pending.connector)?.url;
        let mut pairs = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", pending.redirect.as_str()),
            ("client_id", pending.client_id.as_str()),
            ("code_verifier", pending.verifier.as_str()),
            ("resource", url.as_str()),
        ];
        if !pending.client_secret.is_empty() {
            pairs.push(("client_secret", pending.client_secret.as_str()));
        }
        let response = self
            .http
            .post(&pending.card.token_endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(form(&pairs))
            .send()
            .await
            .map_err(|e| reach(&e))?;
        let value: Value = response.json().await.unwrap_or(Value::Null);
        let access = value["access_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| format!("sign_in_refused: the server gave no token ({})", error_text(&value)))?;
        let signed = Signed {
            issuer: pending.card.issuer.clone(),
            token_endpoint: pending.card.token_endpoint.clone(),
            client_id: pending.client_id.clone(),
            client_secret: pending.client_secret.clone(),
            redirect: pending.redirect.clone(),
            access_token: access.to_string(),
            refresh_token: value["refresh_token"].as_str().unwrap_or_default().to_string(),
            expires_at: value["expires_in"].as_i64().map(|seconds| now() + seconds).unwrap_or(0),
        };
        self.change(&pending.connector, |c| {
            c.signed = Some(signed);
            c.locked = false;
            c.error.clear();
        })?;
        self.sessions.lock().unwrap().remove(&pending.connector);
        self.refresh(&pending.connector).await;
        Ok(pending.connector)
    }

    /// Forgets what signing in left: the tokens and the registration.
    pub fn sign_out(&self, name: &str) -> Result<(), String> {
        self.sessions.lock().unwrap().remove(name);
        self.change(name, |c| {
            c.signed = None;
            c.tools.clear();
        })
    }
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hub")
    }
}

#[cfg(test)]
mod tests;
