//! Configuration file, data locations and API keys.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where Serge Code keeps its files. `SERGE_CODE_HOME` moves everything under
/// one directory, which is how a second instance runs on the same machine.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub socket: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        if let Some(home) = std::env::var_os("SERGE_CODE_HOME") {
            return Ok(Self::under(Path::new(&home)));
        }
        let config_dir = dirs::config_dir()
            .context("no configuration directory")?
            .join("serge-code");
        let data_dir = dirs::data_dir()
            .context("no data directory")?
            .join("serge-code");
        let socket = match dirs::runtime_dir() {
            Some(dir) => dir.join("serge-code.sock"),
            None => data_dir.join("serge-code.sock"),
        };
        Ok(Self { config_dir, data_dir, socket })
    }

    pub fn under(home: &Path) -> Self {
        Self {
            config_dir: home.join("config"),
            data_dir: home.join("data"),
            socket: home.join("serge-code.sock"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn keys_file(&self) -> PathBuf {
        self.config_dir.join("keys.toml")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    /// Where is kept how each project is shown, as the models said it.
    pub fn previews_dir(&self) -> PathBuf {
        self.data_dir.join("previews")
    }

    /// Keys of remote access: this installation's identity, the devices it
    /// accepts, the hosts it knows.
    pub fn remote_dir(&self) -> PathBuf {
        self.config_dir.join("remote")
    }

    /// Worktrees made for sessions. On disk, never in /tmp.
    pub fn worktrees_dir(&self) -> PathBuf {
        self.data_dir.join("worktrees")
    }

    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("service.log")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Interface language: "fr" or "en". Unset: taken from the environment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<Folder>,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub roles: Roles,
    pub chain: Chain,
    pub console: Console,
    pub remote: Remote,
    pub context: ContextLimits,
    pub site: Site,
    pub commands: Commands,
    pub watch: Watches,
    pub mcp: Mcp,
}

/// How Serge Code signs in to the connectors.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Mcp {
    /// Where a server sends the browser back once the user has signed in,
    /// when whoever asks names no other address. An address of this machine
    /// (`http://127.0.0.1:PORT/…`) is served by Serge Code itself.
    pub redirect: String,
}

impl Default for Mcp {
    fn default() -> Self {
        Self { redirect: "http://127.0.0.1:4783/callback".into() }
    }
}

/// How the watches of the sessions wait.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Watches {
    /// True: a wait that lasts is looked at less and less often (every two
    /// minutes at most after half an hour, every five after an hour, every
    /// quarter of an hour after six hours, every hour after a day, twice a
    /// day after a week). False: always as often as the model asked.
    pub slow_down: bool,
}

impl Default for Watches {
    fn default() -> Self {
        Self { slow_down: true }
    }
}

/// How the commands run by models are confined.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    /// "none": a command can do what the account can. "landlock": a command
    /// reads everything but writes only in the authorized folders, in /tmp
    /// and in the folders of `writable`.
    pub isolation: String,
    /// Folders commands may also write in when isolated: caches of the tools they run.
    pub writable: Vec<String>,
}

impl Default for Commands {
    fn default() -> Self {
        Self { isolation: "none".into(), writable: vec!["~/.cache".into(), "~/.npm".into(), "~/.cargo/registry".into(), "~/.cargo/git".into()] }
    }
}

/// How long conversations are kept within what a model can read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextLimits {
    /// Share of a model's context window at which the conversation is
    /// replaced by its summary.
    pub compact_at: f64,
    /// Summarize earlier than the share above says: at this many tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_at_tokens: Option<u64>,
}

impl Default for ContextLimits {
    fn default() -> Self {
        Self { compact_at: 0.7, compact_at_tokens: None }
    }
}

/// The follow-up site: before/after screenshots, documents, mock-ups.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Site {
    pub port: u16,
    /// Address the site listens on: plain HTTP, local by default.
    pub bind: String,
    /// Address of the site as seen from outside, when a tunnel or a proxy
    /// publishes it. Unset: links use the local address everywhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    pub enabled: bool,
}

impl Default for Site {
    fn default() -> Self {
        Self { port: 4781, bind: "127.0.0.1".into(), public_url: None, enabled: true }
    }
}

/// Remote access: other machines reach this service through an encrypted channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub port: u16,
    /// Address the port listens on. The default suits a tunnel or a proxy
    /// running on the same machine; "0.0.0.0" opens it to the network.
    pub bind: String,
    /// Devices that may be connected at the same time.
    pub max_devices: usize,
    /// Minutes a pairing token stays valid.
    pub token_minutes: u64,
    /// Whether the port is open; set by `remote open` and `remote close`.
    pub open: bool,
    /// The address devices are told to use, when it is not the listening one
    /// (a tunnel or a proxy in front of the port). Only shown, never used.
    pub address: Option<String>,
}

impl Default for Remote {
    fn default() -> Self {
        Self { port: 4780, bind: "127.0.0.1".into(), max_devices: 3, token_minutes: 10, open: false, address: None }
    }
}

impl Default for Config {
    fn default() -> Self {
        let mut providers = BTreeMap::new();
        providers.insert(
            "mistral".to_string(),
            ProviderConfig {
                kind: "mistral".into(),
                key: Some("env:MISTRAL_API_KEY".into()),
                base_url: None,
                models: Vec::new(),
            },
        );
        Self {
            language: None,
            folders: Vec::new(),
            providers,
            roles: Roles::default(),
            chain: Chain::default(),
            console: Console::default(),
            remote: Remote::default(),
            context: ContextLimits::default(),
            site: Site::default(),
            commands: Commands::default(),
            watch: Watches::default(),
            mcp: Mcp::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    #[serde(default)]
    pub kind: FolderKind,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FolderKind {
    /// A working directory: every Git repository below it is a project.
    #[default]
    Workspace,
    /// One precise repository.
    Repo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// "mistral" or "openai-compatible".
    pub kind: String,
    /// "env:NAME" reads an environment variable. Unset: the keys file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Models kept for this provider. Empty: no restriction yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Role {
    /// "provider/model".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// For developers: the models the lead may pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// For developers: what `effort` means for the lead, who picks the
    /// effort of each task. "only": always that one. "at_most": that one or
    /// a cheaper one. "at_least": that one or a more careful one. "auto":
    /// any effort of the model, and no `effort` is set. Absent: "only" when
    /// an effort is set, "auto" when none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_mode: Option<String>,
}

/// The ways an effort can be meant, as `effort_mode` names them.
pub const EFFORT_MODES: &[&str] = &["only", "at_most", "at_least", "auto"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Roles {
    /// The single model used when the chain is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solo: Option<Role>,
    pub lead: Role,
    pub developer: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrator: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Role>,
}

impl Default for Roles {
    fn default() -> Self {
        Self {
            solo: None,
            lead: Role {
                model: "mistral/mistral-large-4".into(),
                effort: Some("high".into()),
                ..Role::default()
            },
            developer: Role {
                models: vec!["mistral/mistral-5-flash".into()],
                efforts: vec!["low".into(), "high".into(), "max".into()],
                ..Role::default()
            },
            reviewer: None,
            integrator: None,
            summary: None,
        }
    }
}

/// Roles set for one project or one session: only what is given replaces
/// the level above. A session wins over its project, which wins over the
/// general configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RoleOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solo: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrator: Option<Role>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Role>,
}

/// The name of a role as written in the configuration, from what a user types.
pub fn role_name(typed: &str) -> Option<&'static str> {
    Some(match typed {
        "lead" | "chef" => "lead",
        "developer" | "developpeur" | "développeur" => "developer",
        "reviewer" | "relecteur" => "reviewer",
        "integrator" | "integrateur" | "intégrateur" => "integrator",
        "summary" | "resume" | "résumé" => "summary",
        "solo" => "solo",
        _ => return None,
    })
}

/// Puts a model or an effort into a role. Developers are lists the lead
/// picks from: what is chosen here becomes the whole list, so that the model
/// and the effort a user sets are the ones that work, and no other. A list
/// of several is written in the configuration file.
pub fn set_role(target: &mut Role, role: &str, model: Option<String>, effort: Option<String>, mode: Option<String>) {
    if role == "developer" {
        if let Some(model) = model {
            target.model.clear();
            target.models = vec![model];
        }
        // "auto" leaves every effort to the lead: none is kept.
        if mode.as_deref() == Some("auto") {
            target.efforts.clear();
            target.effort = None;
            target.effort_mode = mode;
        } else if let Some(effort) = effort {
            target.efforts.clear();
            target.effort = Some(effort);
            target.effort_mode = Some(mode.unwrap_or_else(|| "only".into()));
        } else if mode.is_some() && target.effort.is_some() {
            // The meaning of the effort in place changes, not the effort.
            target.efforts.clear();
            target.effort_mode = mode;
        }
        return;
    }
    if let Some(model) = model {
        target.model = model;
    }
    // The reviewer and the integrator may have their effort picked by the
    // lead too; for the others an effort is just that effort.
    if mode.as_deref() == Some("auto") {
        target.effort = None;
        target.effort_mode = mode;
    } else if effort.is_some() {
        target.effort = effort;
        target.effort_mode = mode;
    } else if mode.is_some() && target.effort.is_some() {
        target.effort_mode = mode;
    }
}

fn merge(base: &mut Role, over: &Role) {
    if !over.model.is_empty() {
        base.model = over.model.clone();
    }
    if !over.models.is_empty() {
        base.models = over.models.clone();
    }
    if !over.efforts.is_empty() {
        base.efforts = over.efforts.clone();
    }
    if over.effort.is_some() {
        base.effort = over.effort.clone();
    }
    // How an effort is meant goes with it: a level that says one says it for
    // the effort the role ends up with, and replaces a list written below it.
    if over.effort_mode.is_some() {
        base.effort_mode = over.effort_mode.clone();
        if over.effort_mode.as_deref() == Some("auto") {
            base.effort = None;
        }
        if over.efforts.is_empty() {
            base.efforts.clear();
        }
    }
}

impl RoleOverrides {
    pub fn slot(&mut self, role: &str) -> Option<&mut Option<Role>> {
        Some(match role {
            "solo" => &mut self.solo,
            "lead" => &mut self.lead,
            "developer" => &mut self.developer,
            "reviewer" => &mut self.reviewer,
            "integrator" => &mut self.integrator,
            "summary" => &mut self.summary,
            _ => return None,
        })
    }

    pub fn has(&self, role: &str) -> bool {
        self.clone().slot(role).map(|slot| slot.is_some()).unwrap_or(false)
    }

    /// Lays these overrides over the roles of the level above.
    pub fn apply(&self, roles: &mut Roles) {
        if let Some(over) = &self.lead {
            merge(&mut roles.lead, over);
        }
        if let Some(over) = &self.developer {
            merge(&mut roles.developer, over);
        }
        // A role the level above leaves unset starts from what it falls back to.
        if let Some(over) = &self.solo {
            let mut role = roles.solo_role();
            merge(&mut role, over);
            roles.solo = Some(role);
        }
        if let Some(over) = &self.reviewer {
            let mut role = roles.reviewer_role();
            merge(&mut role, over);
            roles.reviewer = Some(role);
        }
        for (slot, over) in [(&mut roles.integrator, &self.integrator), (&mut roles.summary, &self.summary)] {
            if let Some(over) = over {
                let mut role = slot.clone().unwrap_or_default();
                merge(&mut role, over);
                *slot = Some(role);
            }
        }
    }
}

impl Roles {
    /// The role that works alone when the chain is off.
    pub fn solo_role(&self) -> Role {
        self.solo.clone().unwrap_or_else(|| self.lead.clone())
    }

    /// The reviewer; by default the lead's model, which is not the
    /// developers', at a middle effort: a review reads a diff, it does not
    /// need the effort of planning the work.
    pub fn reviewer_role(&self) -> Role {
        self.reviewer.clone().unwrap_or_else(|| Role { effort: Some("medium".into()), ..self.lead.clone() })
    }

    /// The developer models, and the efforts the lead may ask of them.
    pub fn developer_choices(&self) -> (Vec<String>, Vec<String>) {
        let mut models = self.developer.models.clone();
        if !self.developer.model.is_empty() && !models.contains(&self.developer.model) {
            models.insert(0, self.developer.model.clone());
        }
        if models.is_empty() {
            models.push(self.lead.model.clone());
        }
        let efforts = effort_choices(&models, &self.developer);
        (models, efforts)
    }

    /// The reviewer or the integrator as it works, and the efforts the lead
    /// may ask of it for one delegation.
    pub fn member(&self, name: &str) -> (Role, Vec<String>) {
        let role = match name {
            "reviewer" => self.reviewer_role(),
            // The integrator is the role set for it, else the lead.
            _ => self.integrator.clone().filter(|r| !r.model.is_empty()).unwrap_or_else(|| Role { effort_mode: None, ..self.lead.clone() }),
        };
        let efforts = effort_choices(std::slice::from_ref(&role.model), &role);
        (role, efforts)
    }
}

/// The efforts the lead may pick for a role whose `effort` and `effort_mode`
/// say what is allowed, among those its models know.
pub fn effort_choices(models: &[String], role: &Role) -> Vec<String> {
    {
        // Every effort the models know, from the cheapest up.
        let mut scale: Vec<String> = Vec::new();
        for model in models {
            for effort in crate::catalog::efforts(model) {
                if !scale.contains(&effort) {
                    scale.push(effort);
                }
            }
        }
        scale.sort_by_key(|effort| crate::catalog::effort_rank(effort));
        let rank = |effort: &String| crate::catalog::effort_rank(effort);
        let efforts = match (role.effort_mode.as_deref(), &role.effort) {
            (Some("at_most"), Some(chosen)) => scale.into_iter().filter(|e| rank(e) <= rank(chosen)).collect(),
            (Some("at_least"), Some(chosen)) => scale.into_iter().filter(|e| rank(e) >= rank(chosen)).collect(),
            (Some("auto"), _) => scale,
            (Some(_), Some(chosen)) => vec![chosen.clone()],
            // A list written by hand in the configuration is followed as it is.
            (None, _) if !role.efforts.is_empty() => role.efforts.clone(),
            (None, Some(chosen)) => vec![chosen.clone()],
            _ => scale,
        };
        // A bound no effort of the models reaches leaves the one that was chosen.
        if efforts.is_empty() { role.effort.clone().into_iter().collect() } else { efforts }
    }
}

/// The effort a member works at: the one the lead asked for when it is among
/// those allowed, else the one set for the role, else a careful one.
pub fn effort_picked(asked: Option<&str>, role: &Role, choices: &[String]) -> Option<String> {
    let allowed = |effort: &&str| choices.iter().any(|choice| choice == effort);
    asked.filter(allowed).or(role.effort.as_deref().filter(allowed)).or(Some("high").filter(allowed)).map(str::to_string).or_else(|| choices.last().cloned()).or_else(|| role.effort.clone())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Chain {
    /// Review rounds before the chain hands back to the user. A default, not a cap.
    pub review_rounds: u32,
    /// Model calls one member makes in a turn before Serge Code pauses and says so.
    pub max_steps: u32,
    /// True: lead, developers, reviewer, checks. False: one model works alone.
    pub team: bool,
}

impl Default for Chain {
    fn default() -> Self {
        Self { review_rounds: 3, max_steps: 200, team: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Console {
    pub send: SendMode,
    /// Whether the console takes the mouse, so that the wheel scrolls the
    /// conversation. Text is then selected with Shift held down, as in any
    /// full-screen terminal program. Without it, PgUp and PgDn scroll.
    pub mouse: bool,
}

impl Default for Console {
    fn default() -> Self {
        Self { send: SendMode::default(), mouse: true }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SendMode {
    /// Enter sends the message and starts the work.
    #[default]
    Direct,
    /// Enter only queues the message; `/go` starts the work.
    Queue,
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.config_file();
        if !file.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("cannot read {}", file.display()))?;
        toml::from_str(&text).with_context(|| format!("invalid configuration in {}", file.display()))
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        // For its owner only: a provider may carry its key in this file.
        write_whole(&paths.config_file(), toml::to_string_pretty(self)?.as_bytes(), true)
    }

    /// Adds a folder unless a listed folder already contains it. Returns true when added.
    pub fn authorize(&mut self, path: &Path) -> bool {
        if self.folders.iter().any(|f| path.starts_with(&f.path)) {
            return false;
        }
        self.folders.push(Folder { path: path.to_path_buf(), kind: FolderKind::Workspace });
        true
    }

    pub fn allowed_roots(&self) -> Vec<PathBuf> {
        self.folders
            .iter()
            .map(|f| f.path.canonicalize().unwrap_or_else(|_| f.path.clone()))
            .collect()
    }

    pub fn is_allowed(&self, path: &Path) -> bool {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.allowed_roots().iter().any(|root| path.starts_with(root))
    }
}

/// Splits "provider/model" at the first slash.
pub fn split_model(reference: &str) -> Result<(&str, &str)> {
    reference
        .split_once('/')
        .filter(|(p, m)| !p.is_empty() && !m.is_empty())
        .with_context(|| format!("model \"{reference}\" should be written provider/model"))
}

#[derive(Debug, Default, Deserialize)]
struct KeysFile {
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

/// Writes a file whole: the new content is written beside it, flushed to the
/// disk, then put in its place, so that a crash or a full disk leaves either
/// the former file or the new one, never half of one. `private` creates it
/// readable by its owner only, from its first byte.
pub fn write_whole(path: &Path, content: &[u8], private: bool) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = path.parent().context("a file needs a folder")?;
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().context("a file needs a name")?.to_string_lossy();
    let turn = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let beside = parent.join(format!(".{name}.{}.{turn}.tmp", std::process::id()));
    let written = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(if private { 0o600 } else { 0o644 }).open(&beside)?;
        file.write_all(content)?;
        file.sync_all()?;
        std::fs::rename(&beside, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written.with_context(|| format!("cannot write {}", path.display()))
}

/// Writes the API key of a provider in the keys file, readable by its owner only.
pub fn store_key(paths: &Paths, name: &str, key: &str) -> Result<()> {
    let file = paths.keys_file();
    // A file that exists but cannot be understood holds other keys: it is not written over.
    let mut stored: toml::Table = match std::fs::read_to_string(&file) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("{} cannot be understood; fix it or remove it first", file.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    crate::secrets::register(key);
    let keys = stored.entry("keys").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(keys) = keys.as_table_mut() {
        keys.insert(name.to_string(), toml::Value::String(key.to_string()));
    }
    write_whole(&file, toml::to_string(&stored)?.as_bytes(), true)
}

/// Whether the keys file holds a key for this provider.
pub fn has_stored_key(paths: &Paths, name: &str) -> bool {
    std::fs::read_to_string(paths.keys_file()).ok().and_then(|text| toml::from_str::<KeysFile>(&text).ok()).map(|file| file.keys.get(name).map(|k| !k.is_empty()).unwrap_or(false)).unwrap_or(false)
}

/// Finds the API key of a provider: `env:NAME`, a literal, or the keys file.
pub fn resolve_key(paths: &Paths, name: &str, provider: &ProviderConfig) -> Option<String> {
    let key = find_key(paths, name, provider);
    if let Some(key) = &key {
        crate::secrets::register(key);
    }
    key
}

fn find_key(paths: &Paths, name: &str, provider: &ProviderConfig) -> Option<String> {
    if let Some(key) = &provider.key {
        if let Some(var) = key.strip_prefix("env:") {
            if let Ok(value) = std::env::var(var) {
                if !value.is_empty() {
                    return Some(value);
                }
            }
        } else if !key.is_empty() {
            return Some(key.clone());
        }
    }
    let text = std::fs::read_to_string(paths.keys_file()).ok()?;
    let file: KeysFile = toml::from_str(&text).ok()?;
    file.keys.get(name).cloned().filter(|k| !k.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_that_no_longer_exists_does_not_stop_the_file_from_being_read() {
        let config: Config = toml::from_str("[chain]\nreview_rounds = 2\nmax_delegations = 4\n").unwrap();
        assert_eq!(config.chain.review_rounds, 2);
    }

    #[test]
    fn default_config_round_trips() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.roles.lead.model, "mistral/mistral-large-4");
        assert_eq!(back.console.send, SendMode::Direct);
        assert_eq!(back.chain.review_rounds, 3);
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let config: Config = toml::from_str("[console]\nsend = \"queue\"\n").unwrap();
        assert_eq!(config.console.send, SendMode::Queue);
        assert!(config.providers.contains_key("mistral"));
    }

    #[test]
    fn authorize_skips_nested_folders() {
        let mut config = Config::default();
        assert!(config.authorize(Path::new("/work")));
        assert!(!config.authorize(Path::new("/work/project")));
        assert!(config.authorize(Path::new("/other")));
        assert_eq!(config.folders.len(), 2);
    }

    #[test]
    fn a_session_wins_over_its_project_which_wins_over_the_general_roles() {
        let mut roles = Roles::default();
        let mut project = RoleOverrides::default();
        set_role(project.slot("lead").unwrap().get_or_insert_with(Role::default), "lead", Some("anthropic/claude-opus-5-5".into()), None, None);
        set_role(project.slot("developer").unwrap().get_or_insert_with(Role::default), "developer", Some("mistral/mistral-5-nano".into()), None, None);
        let mut session = RoleOverrides::default();
        set_role(session.slot("lead").unwrap().get_or_insert_with(Role::default), "lead", None, Some("low".into()), None);
        set_role(session.slot("reviewer").unwrap().get_or_insert_with(Role::default), "reviewer", Some("mistral/zai-glm-5-4".into()), None, None);
        project.apply(&mut roles);
        session.apply(&mut roles);
        // The project chose the model, the session only the effort.
        assert_eq!((roles.lead.model.as_str(), roles.lead.effort.as_deref()), ("anthropic/claude-opus-5-5", Some("low")));
        assert_eq!(roles.developer.models, ["mistral/mistral-5-nano"]);
        assert_eq!(roles.reviewer.as_ref().unwrap().model, "mistral/zai-glm-5-4");
        assert!(session.has("reviewer") && !session.has("developer"));
        assert_eq!(role_name("chef"), Some("lead"));
        assert_eq!(role_name("boss"), None);
    }

    /// The developer a user chooses is the one that works: the lead is left
    /// no other model and no other effort to pick, whatever was listed before.
    #[test]
    fn a_developer_chosen_replaces_the_list_the_lead_picked_from() {
        let mut roles = Roles::default();
        let mut session = RoleOverrides::default();
        let slot = session.slot("developer").unwrap().get_or_insert_with(Role::default);
        set_role(slot, "developer", Some("anthropic/claude-opus-5-5".into()), None, None);
        set_role(slot, "developer", Some("mistral/mistral-5-flash".into()), Some("max".into()), None);
        session.apply(&mut roles);
        assert_eq!(roles.developer_choices(), (vec!["mistral/mistral-5-flash".to_string()], vec!["max".to_string()]));
    }

    #[test]
    fn model_reference_needs_a_provider() {
        assert_eq!(split_model("mistral/mistral-5-flash").unwrap(), ("mistral", "mistral-5-flash"));
        assert!(split_model("mistral-5-flash").is_err());
    }

    #[test]
    fn the_effort_of_the_developer_is_one_a_bound_or_free() {
        let mut roles = Roles::default();
        let choices = |roles: &Roles| roles.developer_choices().1;
        let set = |roles: &mut Roles, effort: Option<&str>, mode: Option<&str>| set_role(&mut roles.developer, "developer", Some("mistral/mistral-5-flash".into()), effort.map(str::to_string), mode.map(str::to_string));
        // An effort alone is the only one, as it always was.
        set(&mut roles, Some("high"), None);
        assert_eq!(choices(&roles), ["high"]);
        set(&mut roles, Some("high"), Some("at_most"));
        assert_eq!(choices(&roles), ["low", "high"]);
        set(&mut roles, Some("high"), Some("at_least"));
        assert_eq!(choices(&roles), ["high", "max"]);
        // Free: every effort of the model, and none is kept.
        set(&mut roles, None, Some("auto"));
        assert_eq!(choices(&roles), ["low", "high", "max"]);
        assert_eq!(roles.developer.effort, None);
        // The meaning alone can change, for the effort in place.
        set(&mut roles, Some("low"), None);
        set_role(&mut roles.developer, "developer", None, None, Some("at_least".into()));
        assert_eq!(choices(&roles), ["low", "high", "max"]);
        // A model reached through OpenRouter has the efforts it has at its maker; an unknown one the usual ones.
        set_role(&mut roles.developer, "developer", Some("openrouter/mistralai/mistral-5-flash".into()), Some("high".into()), Some("at_most".into()));
        assert_eq!(choices(&roles), ["low", "high"]);
        set_role(&mut roles.developer, "developer", Some("openrouter/somebody/some-model".into()), None, Some("auto".into()));
        assert_eq!(choices(&roles), ["low", "medium", "high", "max"]);
    }

    #[test]
    fn a_session_that_frees_the_effort_replaces_the_list_of_the_general_setting() {
        let mut roles = Roles::default();
        roles.developer.models = vec!["mistral/mistral-5-flash".into()];
        roles.developer.efforts = vec!["max".into()];
        roles.developer.effort = Some("max".into());
        assert_eq!(roles.developer_choices().1, ["max"]);
        let mut session = RoleOverrides::default();
        set_role(session.slot("developer").unwrap().get_or_insert_with(Role::default), "developer", None, Some("high".into()), Some("at_most".into()));
        session.apply(&mut roles);
        assert_eq!(roles.developer_choices().1, ["low", "high"]);
    }

    #[test]
    fn the_lead_picks_the_effort_of_the_reviewer_and_the_integrator_where_it_is_left_to_it() {
        let mut roles = Roles::default();
        roles.lead.model = "mistral/mistral-large-4".into();
        // Not set: the reviewer is the lead's model at a fixed, middle effort.
        assert_eq!(roles.member("reviewer").1, ["medium"]);
        set_role(roles.reviewer.get_or_insert_with(Role::default), "reviewer", Some("mistral/mistral-5-flash".into()), Some("high".into()), Some("at_most".into()));
        let (role, choices) = roles.member("reviewer");
        assert_eq!(choices, ["low", "high"]);
        // What the lead asks counts when it is allowed; else the effort set for the role.
        assert_eq!(effort_picked(Some("low"), &role, &choices).as_deref(), Some("low"));
        assert_eq!(effort_picked(Some("max"), &role, &choices).as_deref(), Some("high"));
        assert_eq!(effort_picked(None, &role, &choices).as_deref(), Some("high"));
        set_role(roles.integrator.get_or_insert_with(Role::default), "integrator", Some("mistral/mistral-5-flash".into()), None, Some("auto".into()));
        assert_eq!(roles.member("integrator").1, ["low", "high", "max"]);
    }
}
