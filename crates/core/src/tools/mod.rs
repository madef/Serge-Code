//! The tools a model works with: read, search, edit, run a command.

mod fs;
mod search;
pub(crate) mod shell;

use crate::protocol::Mode;
use crate::provider::ToolSpec;
use crate::skills::{self, Skill};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// What a tool may touch, for one session.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub cwd: PathBuf,
    /// Authorized folders, canonical. A folder covers all its sub-folders.
    pub roots: Vec<PathBuf>,
    /// Never readable nor writable, even inside a root: Serge Code's own keys.
    pub denied: Vec<PathBuf>,
    pub access: Access,
    /// Folders outside the roots that may be read but not written: the skills.
    pub readable: Vec<PathBuf>,
    pub skills: Arc<Vec<Skill>>,
    /// Folders the user authorized while the turn was running.
    pub granted: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    /// Asks the user when a tool wants to write outside the authorized folders.
    pub asker: Option<Arc<dyn Asker>>,
    /// Whether the model reads images: only then is `view_image` offered.
    pub sees: bool,
    /// Whether this role may put questions to the user: the lead, or a model
    /// working alone. Developers report to the lead instead.
    pub asks: bool,
    /// Where what the model is asked to remember across sessions is kept.
    pub memory_dir: Option<PathBuf>,
    /// When set, commands are run through this program, which confines their writes.
    pub sandbox: Option<Sandbox>,
    /// Set when the user switches to plan mode during a turn: writes and
    /// commands stop at once, for every role of that turn.
    pub frozen: Arc<std::sync::atomic::AtomicBool>,
    /// Keeps the versions of the session's screenshots, when it has a session.
    pub watch: Option<crate::captures::Watch>,
    /// Arms a wake-up of the session: the `watch` tool, for the role that
    /// talks to the user.
    pub waker: Option<Arc<dyn Waker>>,
    /// Told how far a running command is, when its output counts.
    pub tell: Option<Tell>,
    /// What the model wrote down for itself with the `note` tool: given back
    /// word for word when its conversation is replaced by a summary.
    pub notes: Arc<std::sync::Mutex<Vec<String>>>,
    /// The connectors whose tools are offered beside Serge Code's own: to the
    /// role that talks to the user, and to no other.
    pub mcp: Option<Arc<crate::mcp::Hub>>,
}

/// Where the progress of a running command goes: the command, its count,
/// the seconds it has run.
#[derive(Clone)]
pub struct Tell(pub Arc<TellFn>);

type TellFn = dyn Fn(&str, &crate::progress::Tally, u64) + Send + Sync;

impl std::fmt::Debug for Tell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tell")
    }
}

/// What the `watch` tool asks: come back to the work later.
#[derive(Debug, Clone)]
pub struct WakeRequest {
    pub reason: String,
    /// Seconds between two looks.
    pub every: u64,
    /// A command that tells when it is time: the session is woken the first
    /// time it succeeds. Without one, it is woken after `every` seconds.
    pub command: Option<String>,
}

/// Arms the wake-ups of a session.
pub trait Waker: Send + Sync {
    /// Returns the number of the watch and the seconds before its first look.
    fn arm(&self, request: WakeRequest) -> Result<(u64, u64), String>;
}

impl std::fmt::Debug for dyn Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

/// The confinement of commands: the program that applies it, and where writing stays allowed.
#[derive(Debug, Clone)]
pub struct Sandbox {
    pub program: PathBuf,
    pub writable: Vec<PathBuf>,
}

/// Puts a question to the user's screens and waits for the answer.
#[async_trait::async_trait]
pub trait Asker: Send + Sync {
    /// Asks to authorize `folder`, wanted to reach `path`. True: authorized.
    async fn authorize(&self, folder: &Path, path: &Path) -> bool;
    /// Puts a question of the model to the user. None: nobody answered
    /// before the work was stopped.
    async fn ask(&self, question: &str, options: &[String]) -> Option<String>;
}

impl std::fmt::Debug for dyn Asker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Asker")
    }
}

/// What a role may do with the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read and search only: plan mode, and the reviewer.
    Read,
    /// Read, and run commands to inspect and to check: the lead.
    ReadAndRun,
    /// Everything: a developer, or a model working alone.
    Full,
}

impl Access {
    pub fn of(mode: Mode) -> Self {
        match mode {
            Mode::Auto => Access::Full,
            Mode::Plan => Access::Read,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub ok: bool,
    /// What the model reads.
    pub content: String,
    /// One line for the screen.
    pub summary: String,
    /// Images to show the model after the results of the step.
    pub images: Vec<crate::provider::Attachment>,
    /// The count of tests a command printed, when it printed one.
    pub tests: Option<crate::progress::Tally>,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>, summary: impl Into<String>) -> Self {
        Self { ok: true, content: content.into(), summary: summary.into(), images: Vec::new(), tests: None }
    }

    pub fn error(message: impl Into<String>) -> Self {
        let message = message.into();
        Self { ok: false, summary: first_line(&message, 120), content: format!("Error: {message}"), images: Vec::new(), tests: None }
    }
}

/// Longest output handed back to a model, in characters.
const MAX_OUTPUT: usize = 30_000;

pub fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > max {
        let cut: String = line.chars().take(max).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

/// Keeps the start and the end of a long text; the end is where errors are.
pub fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_OUTPUT {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX_OUTPUT * 2 / 5).collect();
    let tail: String = text.chars().skip(count - MAX_OUTPUT * 3 / 5).collect();
    format!("{head}\n[… {} characters left out …]\n{tail}", count - MAX_OUTPUT)
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Turns a path given by a model into a canonical path inside the authorized
/// folders, or explains why it is refused. The file itself may not exist yet.
pub fn resolve(ctx: &ToolContext, raw: &str) -> Result<PathBuf, String> {
    resolve_in(ctx, raw, &[]).map_err(Refusal::into_message)
}

/// Why a path is refused. Only one reason can be lifted by the user.
enum Refusal {
    /// A real place, outside every authorized folder: the user may authorize it.
    Outside(PathBuf),
    Other(String),
}

impl Refusal {
    fn into_message(self) -> String {
        match self {
            Refusal::Outside(path) => format!("{} is outside the authorized folders. Tell the user; they can authorize the folder.", path.display()),
            Refusal::Other(message) => message,
        }
    }
}

/// Like [`resolve`], for reading: the read-only folders are accepted too.
pub fn resolve_read(ctx: &ToolContext, raw: &str) -> Result<PathBuf, String> {
    resolve_in(ctx, raw, &ctx.readable).map_err(Refusal::into_message)
}

fn resolve_in(ctx: &ToolContext, raw: &str, also: &[PathBuf]) -> Result<PathBuf, Refusal> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Refusal::Other("the path is empty".into()));
    }
    let joined = if Path::new(raw).is_absolute() { PathBuf::from(raw) } else { ctx.cwd.join(raw) };
    let joined = lexical(&joined);
    let mut existing = joined.as_path();
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    // A link that points nowhere exists as a link: it must be resolved, and
    // refused, rather than taken for a file to create where it points.
    while existing.symlink_metadata().is_err() {
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent;
            }
            _ => break,
        }
    }
    let mut path = existing.canonicalize().map_err(|e| Refusal::Other(format!("{}: {e}", existing.display())))?;
    for name in rest.into_iter().rev() {
        path.push(name);
    }
    if ctx.denied.iter().any(|d| path.starts_with(d)) {
        return Err(Refusal::Other(format!("{} is not accessible", path.display())));
    }
    let granted = ctx.granted.lock().unwrap().clone();
    if !ctx.roots.iter().chain(also).chain(granted.iter()).any(|r| path.starts_with(r)) {
        return Err(Refusal::Outside(path));
    }
    Ok(path)
}

/// A path as shown to models and users: relative to the working directory when inside it.
pub fn display(ctx: &ToolContext, path: &Path) -> String {
    match path.strip_prefix(&ctx.cwd) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".into(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

pub fn specs(ctx: &ToolContext) -> Vec<ToolSpec> {
    let access = ctx.access;
    let mut specs = vec![
        ToolSpec {
            name: "read_file",
            description: "Read a text file. Returns lines prefixed with their number and a tab. Read a file before editing it.",
            parameters: json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "File path, absolute or relative to the working directory"},
                "offset": {"type": "integer", "description": "First line to read, starting at 1"},
                "limit": {"type": "integer", "description": "Number of lines to read (default 2000)"}
            }, "required": ["path"]}),
        },
        ToolSpec {
            name: "list_dir",
            description: "List the entries of a directory. Directories end with a slash.",
            parameters: json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Directory path (default: the working directory)"}
            }}),
        },
        ToolSpec {
            name: "glob",
            description: "Find files by name pattern, for example \"**/*.rs\" or \"src/**/test_*.py\". Files ignored by Git are skipped.",
            parameters: json!({"type": "object", "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string", "description": "Directory to search (default: the working directory)"}
            }, "required": ["pattern"]}),
        },
        ToolSpec {
            name: "grep",
            description: "Search file contents with a regular expression. Returns matching lines as path:line: text. Files ignored by Git are skipped.",
            parameters: json!({"type": "object", "properties": {
                "pattern": {"type": "string", "description": "Regular expression (Rust syntax)"},
                "path": {"type": "string", "description": "File or directory to search (default: the working directory)"},
                "glob": {"type": "string", "description": "Only search files matching this pattern, for example \"*.ts\""},
                "ignore_case": {"type": "boolean"},
                "max_results": {"type": "integer", "description": "Default 200"}
            }, "required": ["pattern"]}),
        },
    ];
    if access == Access::Full {
        specs.extend([
            ToolSpec {
                name: "edit_file",
                description: "Replace an exact piece of text in a file. old_string must match the file exactly, including indentation, and must be unique unless replace_all is true. Do not include the line numbers shown by read_file.",
                parameters: json!({"type": "object", "properties": {
                    "path": {"type": "string"},
                    "old_string": {"type": "string", "description": "Exact text to replace"},
                    "new_string": {"type": "string", "description": "Text to put in its place"},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence (default false)"}
                }, "required": ["path", "old_string", "new_string"]}),
            },
            ToolSpec {
                name: "write_file",
                description: "Create a file, or replace its whole content. Prefer edit_file to change part of an existing file.",
                parameters: json!({"type": "object", "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                }, "required": ["path", "content"]}),
            },
        ]);
    }
    let names: Vec<&str> = ctx.skills.iter().filter(|s| s.model_invocable).map(|s| s.name.as_str()).collect();
    if !names.is_empty() {
        specs.push(ToolSpec {
            name: "skill",
            description: "Load the instructions of a skill. Call it before starting a task that a listed skill covers, then follow what it returns.",
            parameters: json!({"type": "object", "properties": {"name": {"type": "string", "enum": names}}, "required": ["name"]}),
        });
    }
    if ctx.asks && ctx.asker.is_some() {
        specs.push(ToolSpec {
            name: "ask_user",
            description: "Ask the user a question and wait for the answer. Use it when you cannot go on without the answer and a wrong guess would cost real work: a choice only the user can make, a missing piece of information. One short question at a time; give options when the choice is closed. Do not ask what you can find out with your tools.",
            parameters: json!({"type": "object", "properties": {
                "question": {"type": "string"},
                "options": {"type": "array", "items": {"type": "string"}, "description": "Suggested answers, when the choice is closed"}
            }, "required": ["question"]}),
        });
    }
    if ctx.asks && ctx.waker.is_some() {
        specs.push(ToolSpec {
            name: "watch",
            description: "Come back to this work later by yourself, without the user, when something it depends on is not ready yet: a release not published, an image not built, a deployment under way. With `command`, Serge Code runs that shell command every `every_seconds` without calling you, and wakes you the first time it exits with code 0: it costs nothing while it waits, so prefer it whenever a command can tell (curl piped into grep -q, git ls-remote, docker manifest inspect). Try the command once yourself first. Without `command`, you are woken after `every_seconds` and look for yourself. After calling it, end your turn by telling the user what you wait for. When you are woken and it is still too early, call watch again. Serge Code spaces out the looks of a long wait.",
            parameters: json!({"type": "object", "properties": {
                "reason": {"type": "string", "description": "What is awaited and what you will do then, in one or two sentences: you read it again when you are woken"},
                "every_seconds": {"type": "integer", "description": "Seconds between two looks, for example 900"},
                "command": {"type": "string", "description": "Shell command that exits with code 0 when it is time"}
            }, "required": ["reason", "every_seconds"]}),
        });
    }
    if ctx.sees {
        specs.push(ToolSpec {
            name: "view_image",
            description: "Look at an image file (PNG, JPEG, GIF, WebP), for example a screenshot you took. The image is shown to you after the results of this step.",
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
        });
    }
    if access != Access::Read && ctx.memory_dir.is_some() {
        specs.push(ToolSpec {
            name: "remember",
            description: "Keep a fact for future sessions: a preference the user stated, a decision, a trap of this project. One fact per call, in one or two sentences. Do not keep what the code or Git already records.",
            parameters: json!({"type": "object", "properties": {
                "text": {"type": "string"},
                "scope": {"type": "string", "enum": ["project", "user"], "description": "project: about this project. user: about the user, whatever the project."}
            }, "required": ["text", "scope"]}),
        });
    }
    if access != Access::Read {
        specs.push(ToolSpec {
            name: "note",
            description: "Write down, for yourself, something you must not have to find out twice during this task: where the things you change are (file and lines), a measure you took, what you tried and why it failed, what is left to do. Your notes are given back to you word for word when the conversation gets long and is replaced by a summary, so that you go on without reading everything again. One fact per note, short and exact.",
            parameters: json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}),
        });
    }
    if access != Access::Read && ctx.watch.is_some() {
        specs.push(ToolSpec {
            name: "set_preview",
            description: "Tell Serge Code how this project is shown in a browser, so that it takes the screenshots of its pages by itself (version 0 before the first change, then a version after each change). Call it once, before changing anything, when the project has pages to look at and Serge Code does not know how to show it, or when what it knows is wrong. Nothing is written in the project. Give either `serve` (plain pages that need no build) or `url` with `start`.",
            parameters: json!({"type": "object", "properties": {
                "serve": {"type": "string", "description": "Folder of plain HTML pages, relative to the working directory (\".\" for the project itself): Serge Code serves it itself"},
                "url": {"type": "string", "description": "Address where the started project answers, for example http://127.0.0.1:5173"},
                "start": {"type": "string", "description": "Command that starts the project when nothing answers at url, for example \"npm run dev\". It must keep running."},
                "pages": {"type": "array", "items": {"type": "string"}, "description": "Pages to follow, as paths: [\"/\", \"/contact\"]. The screens the user will want to compare."},
                "widths": {"type": "array", "items": {"type": "integer"}, "description": "Window widths in pixels (default 390, 768, 1440)"},
                "frame": {"type": "string", "enum": ["page", "screen"], "description": "What one screenshot holds. \"page\" (default): the whole page, from top to bottom. \"screen\": only what a window shows when the page opens. Use \"screen\" for a page whose scroll drives an animation (parallax, scenes pinned while scrolling, a tall scroll track that exists only for the effect): photographed whole, such a page is very tall and shows nothing a visitor sees. Then give one entry in `pages` per moment worth seeing, each an address that opens the page at that moment (a query string or an anchor the page reads)."}
            }, "required": ["pages"]}),
        });
    }
    if access != Access::Read {
        specs.push(
            ToolSpec {
                name: "run_command",
                description: "Run a shell command with bash in the working directory and return its output and exit code. Use it for tests, builds, linters and Git. The command cannot read the keyboard. Do not pipe a test or build command into tail, head or grep to shorten what it prints: a long output is already cut for you, keeping its beginning and its end, and the user follows the count of tests as it comes, which a pipe holds back until the command is over.",
                parameters: json!({"type": "object", "properties": {
                    "command": {"type": "string"},
                    "timeout_seconds": {"type": "integer", "description": "Default 120"}
                }, "required": ["command"]}),
            },
        );
    }
    for offered in connector_tools(ctx) {
        specs.push(ToolSpec { name: keep(&offered.name), description: keep(&format!("[connector {}] {}", offered.connector, offered.tool.description)), parameters: offered.tool.schema });
    }
    specs
}

/// The tools of the connectors this role is offered. Who may only read is
/// offered only the ones their server marks as read-only.
fn connector_tools(ctx: &ToolContext) -> Vec<crate::mcp::Offered> {
    let Some(hub) = ctx.mcp.as_ref().filter(|_| ctx.asks) else {
        return Vec::new();
    };
    hub.offered().into_iter().filter(|offered| ctx.access != Access::Read || offered.tool.read_only).collect()
}

/// A tool is named and described by texts that live as long as the program:
/// those of a connector are kept once, however often they are offered.
fn keep(text: &str) -> &'static str {
    static KEPT: std::sync::Mutex<Option<std::collections::HashSet<&'static str>>> = std::sync::Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    let kept = kept.get_or_insert_with(Default::default);
    match kept.get(text) {
        Some(known) => known,
        None => {
            let leaked: &'static str = Box::leak(text.to_string().into_boxed_str());
            kept.insert(leaked);
            leaked
        }
    }
}

/// Calls a tool of a connector, after asking the user when the connector
/// wants it asked.
async fn connector_call(ctx: &ToolContext, name: &str, args: &Value) -> ToolOutput {
    let Some(hub) = ctx.mcp.as_ref().filter(|_| ctx.asks) else {
        return ToolOutput::error("the connectors are not available to you here.");
    };
    let Some(offered) = hub.find(name) else {
        return ToolOutput::error(format!("unknown tool \"{name}\": the connector may have been removed or turned off"));
    };
    if !offered.tool.read_only {
        if ctx.access == Access::Read {
            return ToolOutput::error("this tool may change something: it is not available in plan mode.");
        }
        if ctx.frozen.load(std::sync::atomic::Ordering::SeqCst) {
            return ToolOutput::error("the user just switched to plan mode: nothing more may be changed. Say what is done and what remains to be done.");
        }
    }
    if hub.asks(&offered) {
        let Some(asker) = &ctx.asker else {
            return ToolOutput::error("this tool needs the user's agreement, and there is nobody to ask here.");
        };
        let french = crate::prompt::language() == Some("French");
        let (yes, always, no) = if french { ("Oui", "Oui, et ne plus demander pour cet outil", "Non") } else { ("Yes", "Yes, and do not ask again for this tool", "No") };
        let shown = first_line(&args.to_string(), 600);
        let question = if french {
            format!("Le connecteur {} veut appeler « {} » avec {shown}. D'accord ?", offered.connector, offered.tool.name)
        } else {
            format!("The connector {} wants to call \"{}\" with {shown}. Agreed?", offered.connector, offered.tool.name)
        };
        match asker.ask(&question, &[yes.to_string(), always.to_string(), no.to_string()]).await {
            Some(answer) if answer == yes => {}
            Some(answer) if answer == always => {
                if let Err(error) = hub.trust(&offered.connector, &offered.tool.name, true) {
                    tracing::error!("the agreement could not be kept: {error}");
                }
            }
            Some(answer) if answer == no => return ToolOutput::error("the user refused this call."),
            // Anything else is the user's own words: the call is not made, and the model reads them.
            Some(answer) => return ToolOutput::error(format!("the user did not agree to this call and answered: {answer}")),
            None => return ToolOutput::error("the user did not answer: the work was stopped"),
        }
    }
    match hub.call(&offered, args).await {
        Ok((text, false)) => {
            let summary = format!("ok {}", first_line(text.trim(), 100));
            ToolOutput::ok(clip(&text), summary)
        }
        Ok((text, true)) => ToolOutput::error(clip(&text)),
        Err(error) => ToolOutput::error(error),
    }
}

pub(crate) fn text_arg<'a>(args: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|n| args[*n].as_str())
}

fn parse(arguments: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(arguments).map_err(|e| format!("the arguments are not valid JSON: {e}"))?;
    if value.is_object() {
        Ok(value)
    } else {
        Err("the arguments must be a JSON object".into())
    }
}

/// One line that tells the user what a call does.
pub fn call_summary(ctx: &ToolContext, name: &str, arguments: &str) -> String {
    let args = parse(arguments).unwrap_or(Value::Null);
    let path = display(ctx, Path::new(text_arg(&args, &["path", "file_path"]).unwrap_or(".")));
    match name {
        "read_file" => format!("read {path}"),
        "list_dir" => format!("list {path}"),
        "glob" => format!("glob {}", args["pattern"].as_str().unwrap_or("")),
        "grep" => format!("grep {}", first_line(args["pattern"].as_str().unwrap_or(""), 80)),
        "edit_file" => format!("edit {path}"),
        "write_file" => format!("write {path}"),
        "run_command" => format!("$ {}", first_line(args["command"].as_str().unwrap_or(""), 100)),
        "skill" => format!("skill {}", args["name"].as_str().unwrap_or("")),
        "view_image" => format!("view {path}"),
        "ask_user" => format!("question: {}", first_line(args["question"].as_str().unwrap_or(""), 100)),
        "remember" => format!("remember: {}", first_line(args["text"].as_str().unwrap_or(""), 80)),
        "set_preview" => format!("preview: {}", first_line(args["serve"].as_str().or(args["url"].as_str()).unwrap_or(""), 80)),
        "watch" => format!("watch: {}", first_line(args["reason"].as_str().unwrap_or(""), 100)),
        "note" => format!("note: {}", first_line(args["text"].as_str().unwrap_or(""), 100)),
        other => match other.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
            Some((connector, tool)) => format!("{connector}: {tool} {}", first_line(&args.to_string(), 100)),
            None => other.to_string(),
        },
    }
}

/// Runs a tool. Whatever it returns goes to a model, a journal and the
/// screens: the keys are taken out here, once, for every tool.
pub async fn run(ctx: &ToolContext, name: &str, arguments: &str, cancel: &CancellationToken) -> ToolOutput {
    // A tool that reads or searches may take long on a large tree: stopping the work stops it.
    let mut output = tokio::select! {
        output = run_tool(ctx, name, arguments, cancel) => output,
        _ = cancel.cancelled() => ToolOutput::error("stopped"),
    };
    output.content = crate::secrets::redact(&output.content);
    output.summary = crate::secrets::redact(&output.summary);
    output
}

async fn run_tool(ctx: &ToolContext, name: &str, arguments: &str, cancel: &CancellationToken) -> ToolOutput {
    let args = match parse(arguments) {
        Ok(args) => args,
        Err(message) => return ToolOutput::error(message),
    };
    if name.starts_with("mcp__") {
        return connector_call(ctx, name, &args).await;
    }
    let allowed = match name {
        "edit_file" | "write_file" => ctx.access == Access::Full,
        // The lead writes no file but is the one the user states a rule to:
        // it remembers. Only who is limited to reading does not.
        "remember" | "run_command" | "set_preview" => ctx.access != Access::Read,
        _ => true,
    };
    if !allowed {
        return ToolOutput::error("writing files and running commands are not available to you here.");
    }
    // The user switched to plan mode while this turn was working: from that
    // moment nothing is written and nothing is run.
    if ctx.frozen.load(std::sync::atomic::Ordering::SeqCst) && matches!(name, "edit_file" | "write_file" | "remember" | "run_command" | "set_preview") {
        return ToolOutput::error("the user just switched to plan mode: nothing more may be written or run. Say what is done and what remains to be done.");
    }
    // A write outside the authorized folders is put to the user rather than refused.
    if matches!(name, "edit_file" | "write_file") {
        if let (Some(asker), Some(path)) = (&ctx.asker, outside(ctx, &args)) {
            let folder = folder_to_ask(&path);
            if asker.authorize(&folder, &path).await {
                ctx.granted.lock().unwrap().push(folder);
            } else {
                return ToolOutput::error(format!("the user did not authorize writing in {}", folder.display()));
            }
        }
    }
    // The project as it was found is photographed before the first thing that may change it.
    if matches!(name, "edit_file" | "write_file" | "run_command") {
        if let Some(watch) = &ctx.watch {
            watch.before_change(ctx, cancel).await;
        }
    }
    if name == "set_preview" {
        return set_preview(ctx, &args, cancel).await;
    }
    if name == "note" {
        let Some(text) = text_arg(&args, &["text"]).map(str::trim).filter(|text| !text.is_empty()) else {
            return ToolOutput::error("missing \"text\"");
        };
        if ctx.access == Access::Read {
            return ToolOutput::error("notes are not available to you here.");
        }
        let mut notes = ctx.notes.lock().unwrap();
        notes.push(text.to_string());
        return ToolOutput::ok(format!("Noted ({} so far).", notes.len()), "noted");
    }
    if name == "watch" {
        let (Some(waker), Some(reason)) = (&ctx.waker, text_arg(&args, &["reason"])) else {
            return ToolOutput::error("missing \"reason\"");
        };
        let Some(every) = args["every_seconds"].as_u64().filter(|seconds| *seconds > 0) else {
            return ToolOutput::error("missing \"every_seconds\"");
        };
        let command = text_arg(&args, &["command"]).map(str::to_string).filter(|c| !c.trim().is_empty());
        // A command is run like any other: not by a role that may not run one.
        if command.is_some() && (ctx.access == Access::Read || ctx.frozen.load(std::sync::atomic::Ordering::SeqCst)) {
            return ToolOutput::error("commands are not available to you here: watch without a command, or leave plan mode.");
        }
        let with = if command.is_some() { "the command is run" } else { "you are woken" };
        return match waker.arm(WakeRequest { reason: reason.to_string(), every, command }) {
            Ok((id, seconds)) => ToolOutput::ok(format!("Watch {id} is set: {with} in {seconds} seconds. End your turn now, telling the user what you wait for."), format!("watch {id}, in {seconds} s")),
            Err(message) => ToolOutput::error(message),
        };
    }
    if name == "ask_user" {
        let (Some(asker), Some(question)) = (&ctx.asker, text_arg(&args, &["question"])) else {
            return ToolOutput::error("missing \"question\"");
        };
        let options: Vec<String> = args["options"].as_array().map(|list| list.iter().filter_map(|o| o.as_str().map(str::to_string)).collect()).unwrap_or_default();
        return match asker.ask(question, &options).await {
            Some(answer) => ToolOutput::ok(format!("The user answered: {answer}"), format!("answer: {}", first_line(&answer, 100))),
            None => ToolOutput::error("the user did not answer: the work was stopped"),
        };
    }
    match name {
        "view_image" => fs::view_image(ctx, &args).await,
        "remember" => fs::remember(ctx, &args).await,
        "read_file" => fs::read_file(ctx, &args).await,
        "list_dir" => fs::list_dir(ctx, &args).await,
        "edit_file" => fs::edit_file(ctx, &args).await,
        "write_file" => fs::write_file(ctx, &args).await,
        "glob" => search::glob(ctx, &args).await,
        "grep" => search::grep(ctx, &args).await,
        "run_command" => shell::run_command(ctx, &args, cancel).await,
        "skill" => {
            let name = args["name"].as_str().unwrap_or("");
            match ctx.skills.iter().find(|s| s.name == name) {
                Some(skill) => ToolOutput::ok(skills::load(skill), format!("skill {name}")),
                None => ToolOutput::error(format!("no skill named \"{name}\"")),
            }
        }
        other => ToolOutput::error(format!("unknown tool \"{other}\"")),
    }
}

async fn set_preview(ctx: &ToolContext, args: &Value, cancel: &CancellationToken) -> ToolOutput {
    let Some(watch) = &ctx.watch else {
        return ToolOutput::error("there are no screenshots here");
    };
    let texts = |name: &str| args[name].as_array().map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()).filter(|list| !list.is_empty());
    let widths = args["widths"].as_array().map(|list| list.iter().filter_map(|v| v.as_u64().map(|w| w as u32)).filter(|w| *w > 0).collect::<Vec<_>>()).filter(|list| !list.is_empty());
    let text = |name: &str| text_arg(args, &[name]).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let serve = text("serve");
    let preview = crate::project::Preview {
        // Plain pages are served, not started.
        start: if serve.is_some() { None } else { text("start") },
        url: if serve.is_some() { String::new() } else { text("url").unwrap_or_default() },
        serve,
        pages: texts("pages").unwrap_or_else(crate::project::root_page),
        widths: widths.unwrap_or_else(crate::project::usual_widths),
        frame: text("frame").filter(|frame| frame == "screen"),
    };
    if let Err(error) = crate::preview::tell(&watch.store, &ctx.cwd, &preview) {
        return ToolOutput::error(format!("{error:#}"));
    }
    let mut said = format!("Kept: {}.", crate::preview::describe(&preview));
    // What the project writes itself still wins.
    if crate::project::Project::load(&ctx.cwd).preview.is_some() {
        said.push_str(" But .serge-code/project.toml of the project has a [preview] section, and that one is used: change it there, or remove it.");
    }
    watch.declared(ctx, cancel).await;
    match crate::captures::versions(&watch.session_dir).last() {
        Some(last) => said.push_str(&format!(" The session has screenshots up to version {last}; the next version is taken by itself after your changes.")),
        None => said.push_str(" No screenshot could be taken yet: check the command and the address."),
    }
    ToolOutput::ok(said, "preview kept")
}

/// The path a write aims at, when it is outside every authorized folder:
/// its real place, links resolved. A path refused for another reason (empty,
/// a broken link, a closed folder) is not something to ask the user about.
fn outside(ctx: &ToolContext, args: &Value) -> Option<PathBuf> {
    let raw = text_arg(args, &["path", "file_path"])?;
    match resolve_in(ctx, raw, &[]) {
        Err(Refusal::Outside(path)) => Some(path),
        _ => None,
    }
}

/// The folder to authorize for a path: its Git repository when it is in one,
/// else the folder that holds it.
fn folder_to_ask(path: &Path) -> PathBuf {
    let mut folder = path.parent();
    while let Some(candidate) = folder {
        if candidate.join(".git").exists() {
            return candidate.to_path_buf();
        }
        folder = candidate.parent();
    }
    let mut parent = path.parent().unwrap_or(path);
    while !parent.exists() {
        parent = parent.parent().unwrap_or(parent);
    }
    parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf())
}

impl ToolContext {
    /// A context with nothing but a folder: the starting point of every other.
    pub fn new(cwd: PathBuf, roots: Vec<PathBuf>, access: Access) -> Self {
        Self { cwd, roots, denied: Vec::new(), access, readable: Vec::new(), skills: Arc::default(), granted: Arc::default(), asker: None, sees: false, asks: false, memory_dir: None, sandbox: None, frozen: Arc::default(), watch: None, waker: None, tell: None, notes: Arc::default(), mcp: None }
    }
}

#[cfg(test)]
pub(crate) fn test_context(dir: &Path) -> ToolContext {
    let root = dir.canonicalize().unwrap();
    ToolContext::new(root.clone(), vec![root], Access::Full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_authorized_folders() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::create_dir(ctx.cwd.join("src")).unwrap();
        assert_eq!(resolve(&ctx, "src/new.rs").unwrap(), ctx.cwd.join("src/new.rs"));
        assert_eq!(resolve(&ctx, "src/../a/b.txt").unwrap(), ctx.cwd.join("a/b.txt"));
        assert!(resolve(&ctx, "../outside.txt").is_err());
        assert!(resolve(&ctx, "/etc/passwd").is_err());
        assert!(resolve(&ctx, "").is_err());
    }

    #[test]
    fn a_symlink_cannot_lead_outside() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::os::unix::fs::symlink(outside.path(), ctx.cwd.join("link")).unwrap();
        assert!(resolve(&ctx, "link/secret.txt").is_err());
    }

    #[tokio::test]
    async fn a_link_to_nowhere_is_not_a_file_to_create_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let target = outside.path().join("planted.txt");
        std::os::unix::fs::symlink(&target, ctx.cwd.join("out")).unwrap();
        assert!(resolve(&ctx, "out").is_err());
        let written = run(&ctx, "write_file", r#"{"path":"out","content":"x"}"#, &CancellationToken::new()).await;
        assert!(!written.ok, "{}", written.content);
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn a_key_never_comes_back_from_a_tool_nor_reaches_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let key = "sk-test-key-that-must-not-be-shown-1234";
        crate::secrets::register(key);
        std::fs::write(ctx.cwd.join("notes.txt"), format!("token = {key}\n")).unwrap();
        // SAFETY: tests of this module do not read this variable elsewhere.
        unsafe { std::env::set_var("SERGE_CODE_TEST_KEY", key) };
        let cancel = CancellationToken::new();
        let read = run(&ctx, "read_file", r#"{"path":"notes.txt"}"#, &cancel).await;
        assert!(read.content.contains("[key hidden]") && !read.content.contains(key), "{}", read.content);
        let found = run(&ctx, "grep", r#"{"pattern":"token"}"#, &cancel).await;
        assert!(!found.content.contains(key), "{}", found.content);
        // The command does not even inherit the variable; what it prints is cleaned anyway.
        let env = run(&ctx, "run_command", r#"{"command":"echo \"[${SERGE_CODE_TEST_KEY:-absent}]\"; cat notes.txt"}"#, &cancel).await;
        assert!(env.content.contains("[absent]"), "{}", env.content);
        assert!(!env.content.contains(key) && !env.summary.contains(key), "{}", env.content);
    }

    #[tokio::test]
    async fn who_may_not_write_may_not_remember() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        ctx.access = Access::Read;
        let refused = run(&ctx, "remember", r#"{"text":"the build needs make"}"#, &CancellationToken::new()).await;
        assert!(!refused.ok);
        assert!(!ctx.cwd.join(".serge-code/memory.md").exists());
        // Who leads the team writes no file, and still remembers what the user asks to keep.
        ctx.access = Access::ReadAndRun;
        ctx.memory_dir = Some(dir.path().join("user-memory"));
        assert!(specs(&ctx).iter().any(|s| s.name == "remember"));
        let kept = run(&ctx, "remember", r#"{"text":"the build needs make","scope":"project"}"#, &CancellationToken::new()).await;
        assert!(kept.ok, "{}", kept.content);
        assert!(std::fs::read_to_string(ctx.cwd.join(".serge-code/memory.md")).unwrap().contains("the build needs make"));
        std::fs::remove_file(ctx.cwd.join(".serge-code/memory.md")).unwrap();
        // The memory of a project is a file of the project: a link does not take it elsewhere.
        ctx.access = Access::Full;
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ctx.cwd.join(".serge-code")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("memory.md"), ctx.cwd.join(".serge-code/memory.md")).unwrap();
        let refused = run(&ctx, "remember", r#"{"text":"the build needs make"}"#, &CancellationToken::new()).await;
        assert!(!refused.ok);
        assert!(!outside.path().join("memory.md").exists());
    }

    #[tokio::test]
    async fn one_read_never_brings_more_than_a_model_can_hold() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let line = "x".repeat(900);
        std::fs::write(ctx.cwd.join("big.csv"), format!("{line}\n").repeat(5000)).unwrap();
        let read = run(&ctx, "read_file", r#"{"path":"big.csv","limit":100000}"#, &CancellationToken::new()).await;
        assert!(read.ok);
        assert!(read.content.len() < 110_000, "{}", read.content.len());
        assert!(read.content.contains("use offset to read further"));
    }

    #[test]
    fn denied_folders_win_over_roots() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        std::fs::create_dir(ctx.cwd.join("keys")).unwrap();
        ctx.denied.push(ctx.cwd.join("keys"));
        assert!(resolve(&ctx, "keys/keys.toml").is_err());
    }

    #[test]
    fn plan_mode_offers_only_reading_tools() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        let names = |ctx: &ToolContext| specs(ctx).iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(&ctx).len(), 8);
        ctx.access = Access::of(Mode::Plan);
        assert_eq!(names(&ctx), ["read_file", "list_dir", "glob", "grep"]);
        // The lead may run commands but has no tool to write files.
        ctx.access = Access::ReadAndRun;
        assert_eq!(names(&ctx), ["read_file", "list_dir", "glob", "grep", "note", "run_command"]);
    }

    #[tokio::test]
    async fn a_skill_is_loaded_by_name_and_its_folder_is_readable_only() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let folder = elsewhere.path().canonicalize().unwrap().join("say-hi");
        std::fs::create_dir_all(folder.join("references")).unwrap();
        std::fs::write(folder.join("references/words.md"), "hello\n").unwrap();
        let skill = skills::parse("---\nname: say-hi\ndescription: Greets.\n---\nRead references/words.md.", Some(&folder), "user").unwrap();
        let mut ctx = test_context(dir.path());
        ctx.readable = vec![folder.clone()];
        ctx.skills = Arc::new(vec![skill]);
        assert!(specs(&ctx).iter().any(|s| s.name == "skill"));
        let cancel = CancellationToken::new();
        let loaded = run(&ctx, "skill", "{\"name\":\"say-hi\"}", &cancel).await;
        assert!(loaded.ok && loaded.content.contains("references/words.md"));
        let file = folder.join("references/words.md");
        let read = run(&ctx, "read_file", &json!({"path": file}).to_string(), &cancel).await;
        assert!(read.ok, "{}", read.content);
        let write = run(&ctx, "write_file", &json!({"path": file, "content": "x"}).to_string(), &cancel).await;
        assert!(!write.ok);
        assert!(!run(&ctx, "skill", "{\"name\":\"nope\"}", &cancel).await.ok);
    }

    #[tokio::test]
    async fn plan_mode_refuses_a_write_even_if_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        ctx.access = Access::Read;
        let out = run(&ctx, "write_file", "{\"path\":\"a\",\"content\":\"x\"}", &CancellationToken::new()).await;
        assert!(!out.ok);
        assert!(!ctx.cwd.join("a").exists());
    }

    struct Yes(std::sync::atomic::AtomicUsize, bool);

    #[async_trait::async_trait]
    impl Asker for Yes {
        async fn authorize(&self, _folder: &Path, _path: &Path) -> bool {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.1
        }

        async fn ask(&self, question: &str, options: &[String]) -> Option<String> {
            self.1.then(|| format!("{question} -> {}", options.first().cloned().unwrap_or_default()))
        }
    }

    #[tokio::test]
    async fn only_a_role_that_may_ask_gets_the_question_tool() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        ctx.asker = Some(Arc::new(Yes(Default::default(), true)));
        assert!(!specs(&ctx).iter().any(|s| s.name == "ask_user"), "a developer does not ask the user");
        ctx.asks = true;
        assert!(specs(&ctx).iter().any(|s| s.name == "ask_user"));
        let cancel = CancellationToken::new();
        let out = run(&ctx, "ask_user", "{\"question\":\"Blue or red?\",\"options\":[\"blue\",\"red\"]}", &cancel).await;
        assert_eq!(out.content, "The user answered: Blue or red? -> blue");
        ctx.asker = Some(Arc::new(Yes(Default::default(), false)));
        assert!(!run(&ctx, "ask_user", "{\"question\":\"?\"}", &cancel).await.ok);
    }

    #[tokio::test]
    async fn a_write_outside_is_asked_once_then_allowed_or_refused() {
        let (dir, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let target = elsewhere.path().canonicalize().unwrap();
        let cancel = CancellationToken::new();
        let write = |name: &str| json!({"path": target.join(name), "content": "x"}).to_string();

        let mut ctx = test_context(dir.path());
        let yes = Arc::new(Yes(Default::default(), true));
        ctx.asker = Some(yes.clone());
        assert!(run(&ctx, "write_file", &write("a.txt"), &cancel).await.ok);
        assert!(run(&ctx, "write_file", &write("b.txt"), &cancel).await.ok);
        assert_eq!(yes.0.load(std::sync::atomic::Ordering::SeqCst), 1, "the folder is asked for once");
        assert!(target.join("b.txt").exists());

        let mut ctx = test_context(dir.path());
        ctx.asker = Some(Arc::new(Yes(Default::default(), false)));
        let refused = run(&ctx, "write_file", &write("c.txt"), &cancel).await;
        assert!(!refused.ok && refused.content.contains("did not authorize"));
        assert!(!target.join("c.txt").exists());
    }

    #[tokio::test]
    async fn an_image_is_shown_only_to_a_model_that_sees_and_a_fact_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = test_context(dir.path());
        assert!(!specs(&ctx).iter().any(|s| s.name == "view_image" || s.name == "remember"));
        ctx.sees = true;
        ctx.memory_dir = Some(ctx.cwd.join("user-memory"));
        assert!(specs(&ctx).iter().any(|s| s.name == "view_image"));
        std::fs::write(ctx.cwd.join("shot.png"), [0x89, b'P', b'N', b'G']).unwrap();
        let cancel = CancellationToken::new();
        let seen = run(&ctx, "view_image", "{\"path\":\"shot.png\"}", &cancel).await;
        assert!(seen.ok && seen.images.len() == 1 && seen.images[0].media_type == "image/png");
        assert!(!run(&ctx, "view_image", "{\"path\":\"notes.txt\"}", &cancel).await.ok);

        assert!(run(&ctx, "remember", "{\"text\":\"Tests run with make check.\",\"scope\":\"project\"}", &cancel).await.ok);
        assert!(run(&ctx, "remember", "{\"text\":\"Answers in French.\",\"scope\":\"user\"}", &cancel).await.ok);
        assert!(std::fs::read_to_string(ctx.cwd.join(".serge-code/memory.md")).unwrap().contains("Tests run with make check."));
        assert!(std::fs::read_to_string(ctx.cwd.join("user-memory/memory.md")).unwrap().contains("Answers in French."));
    }

    #[test]
    fn a_call_is_shown_with_a_short_path() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let inside = format!("{{\"path\":\"{}/src/a.rs\"}}", ctx.cwd.display());
        assert_eq!(call_summary(&ctx, "read_file", &inside), "read src/a.rs");
        assert_eq!(call_summary(&ctx, "list_dir", "{}"), "list .");
        assert_eq!(call_summary(&ctx, "run_command", "{\"command\":\"make test\\nmake lint\"}"), "$ make test");
    }

    #[test]
    fn long_output_keeps_both_ends() {
        let text = format!("START{}END", "x".repeat(100_000));
        let clipped = clip(&text);
        assert!(clipped.starts_with("START") && clipped.ends_with("END"));
        assert!(clipped.chars().count() < 31_000);
    }
}
