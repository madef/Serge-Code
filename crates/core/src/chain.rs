//! The chain: a lead that understands the request and hands out the work,
//! developers that do it, a reviewer that compares the result with the
//! request, and the project's own checks. No code reaches the user without a
//! review and the checks.

use crate::agent::{answer_handoff, run_turn, Sink, Turn};
use crate::catalog;
use crate::config::Config;
use crate::prompt;
use crate::protocol::{Brief, EndReason, EventKind, Place, RoleUsage, Usage};
use crate::provider::{Message, Providers, ToolSpec};
use crate::skills;
use crate::tools::{self, clip, Access, ToolContext};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use tokio_util::sync::CancellationToken;

pub struct Chain {
    pub providers: Providers,
    pub config: Config,
    /// What the developers may touch. The lead and the reviewer only read.
    pub tools: ToolContext,
    pub cancel: CancellationToken,
    /// Size of the lead's conversation at the end of the previous turn.
    pub start_tokens: u64,
    /// What the user writes while the team works, when it can reach it.
    pub mail: Option<std::sync::Arc<crate::agent::Mail>>,
}

pub struct ChainOutcome {
    pub reason: EndReason,
    pub roles: Vec<RoleUsage>,
    pub context_tokens: u64,
}

/// What each role spent.
#[derive(Default)]
struct Ledger {
    roles: Vec<RoleUsage>,
}

impl Ledger {
    fn add(&mut self, role: &str, model: &str, usage: &Usage) {
        if usage.requests == 0 {
            return;
        }
        match self.roles.iter_mut().find(|r| r.role == role && r.model == model) {
            Some(entry) => entry.usage.add(usage),
            None => self.roles.push(RoleUsage { role: role.into(), model: model.into(), usage: *usage, cost_usd: None }),
        }
    }

    fn finish(mut self) -> Vec<RoleUsage> {
        for entry in &mut self.roles {
            entry.cost_usd = catalog::cost_usd(&entry.model, &entry.usage);
        }
        self.roles
    }
}

#[derive(Debug, Deserialize)]
struct Plan {
    /// Leads sometimes name the whole work instead of each task: accepted.
    #[serde(default)]
    title: Option<String>,
    tasks: Vec<Task>,
    /// Asked by the lead: the tasks do not need one another and may be done
    /// at the same time.
    #[serde(default)]
    parallel: bool,
    #[serde(default)]
    checks: Vec<String>,
    #[serde(default)]
    criteria: Vec<String>,
    /// The efforts the lead asks of the reviewer and of the integrator.
    /// The pages and the widths of the project's screenshots this work can
    /// alter; absent: any of them.
    #[serde(default)]
    pages: Option<Vec<String>>,
    #[serde(default)]
    widths: Option<Vec<u32>>,
    #[serde(default)]
    reviewer_effort: Option<String>,
    #[serde(default)]
    integrator_effort: Option<String>,
    /// The delegations the lead foresees for the whole request, and which
    /// of them this one is: told to the user, who then knows how far it is.
    #[serde(default)]
    steps: Vec<String>,
    #[serde(default)]
    step: Option<u32>,
}

impl Plan {
    /// Where this delegation stands in the lead's plan, when it said so
    /// and the number fits the list.
    fn place(&self) -> Place {
        let steps = self.steps.len() as u32;
        match self.step {
            Some(step) if steps > 1 && (1..=steps).contains(&step) => Place { step: Some(step), steps: Some(steps), ..Place::default() },
            _ => Place::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Task {
    #[serde(default)]
    title: String,
    brief: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    /// Skills whose instructions the developer must follow.
    #[serde(default)]
    skills: Vec<String>,
}

fn delegate_spec(config: &Config, skill_names: &[&str]) -> ToolSpec {
    let (models, efforts) = config.roles.developer_choices();
    let mut task = json!({
        "title": {"type": "string", "description": "A few words"},
        "brief": {"type": "string", "description": "Everything the developer needs: files, the exact change, constraints, how to check"},
        "files": {"type": "array", "items": {"type": "string"}, "description": "Files this task reads or changes"},
        "model": {"type": "string", "enum": models},
    });
    if !efforts.is_empty() {
        task["effort"] = json!({"type": "string", "enum": efforts});
    }
    if !skill_names.is_empty() {
        task["skills"] = json!({"type": "array", "items": {"type": "string", "enum": skill_names}, "description": "Skills the developer must follow for this task"});
    }
    let mut properties = json!({
        "tasks": {"type": "array", "minItems": 1, "items": {"type": "object", "properties": task, "required": ["title", "brief"]}, "description": "Done one after the other, in this order: a task finds in the files what the ones before it did"},
        "parallel": {"type": "boolean", "description": "True only when no task needs what another one writes: the tasks are then done at the same time, each on the files it names, which must all differ. Never true when a task builds, tests, commits or delivers the work of another: it would run before that work exists. Default false."},
        "checks": {"type": "array", "items": {"type": "string"}, "description": "Shell commands that prove the result, run from the working directory"},
        "criteria": {"type": "array", "items": {"type": "string"}, "description": "What must be true at the end"},
        "steps": {"type": "array", "items": {"type": "string"}, "description": "When the request needs several calls to delegate one after the other: a few words for each of them, this one included, in order. The user is shown this list and where the work is in it. Give it again at each call, changed if the plan changed. Leave it out when one call does the whole request."},
        "step": {"type": "integer", "description": "Which entry of steps this call is, from 1"},
        "pages": {"type": "array", "items": {"type": "string"}, "description": "When the project has pages Serge Code photographs: the ones this work can alter, written exactly as the project's preview lists them. Only those are photographed again and looked at; the others are kept as they were. Give an empty list when no page can change (a document, a script, a file no page uses). Leave it out when any page may change, for instance after a change to a shared stylesheet that is not confined to one place."},
        "widths": {"type": "array", "items": {"type": "integer"}, "description": "The window widths this work can alter, among those of the preview: for instance only the narrowest for a change inside a mobile media query. Leave it out when any width may change."}
    });
    // Where the user left it to the lead: how carefully the work is read afterwards.
    for (name, field, about) in [
        ("reviewer", "reviewer_effort", "How carefully the reviewer must read this change: the lowest that will do, higher for subtle logic"),
        ("integrator", "integrator_effort", "How carefully the integrator must look at the screenshots of this change: the lowest that will do"),
    ] {
        let efforts = config.roles.member(name).1;
        if efforts.len() > 1 {
            properties[field] = json!({"type": "string", "enum": efforts, "description": about});
        }
    }
    ToolSpec {
        name: "delegate",
        description: "Hand the work to developers, then get back their reports, the review, the result of the checks and the diff. Call it alone.",
        parameters: json!({"type": "object", "properties": properties, "required": ["tasks"]}),
    }
}

fn review_spec() -> ToolSpec {
    ToolSpec {
        name: "submit_review",
        description: "Give your verdict on the change. Call it once, at the end.",
        parameters: json!({"type": "object", "properties": {
            "approved": {"type": "boolean", "description": "True only if the change can go to the user as it is"},
            "remarks": {"type": "array", "items": {"type": "string"}, "description": "Only what must be fixed before the change goes to the user. One remark per problem: the file, the problem, what to do instead. Empty when approved."},
            "suggestions": {"type": "array", "items": {"type": "string"}, "description": "What would be better but does not prevent the change from going to the user, and what you could not verify. Nobody is sent to act on them: the lead reads them."}
        }, "required": ["approved", "remarks"]}),
    }
}

/// The developers the lead may choose, with what the catalogue knows of them.
fn developers_text(config: &Config) -> String {
    let (models, efforts) = config.roles.developer_choices();
    let mut lines: Vec<String> = models
        .iter()
        .map(|model| match catalog::lookup(model) {
            Some(info) => format!("- {model}: ${} per million input tokens, ${} per million output tokens", info.input, info.output),
            None => format!("- {model}"),
        })
        .collect();
    if !efforts.is_empty() {
        lines.push(format!("Efforts, from cheapest to most careful: {}", efforts.join(", ")));
    }
    lines.join("\n")
}

/// Sub-agents report as detail: their text is not part of the conversation,
/// and it is not streamed.
struct RoleSink<'a> {
    inner: &'a dyn Sink,
    role: &'static str,
}

impl Sink for RoleSink<'_> {
    fn event(&self, kind: EventKind) {
        match kind {
            EventKind::AssistantText { text } => self.inner.event(EventKind::AgentText { role: self.role.into(), text }),
            EventKind::ToolCall { call_id, name, summary, .. } => self.inner.event(EventKind::ToolCall { call_id, name, summary, role: Some(self.role.into()) }),
            other => self.inner.event(other),
        }
    }

    fn delta(&self, _text: &str) {}
}

async fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = tokio::process::Command::new("git").args(args).current_dir(cwd).stdin(Stdio::null()).stderr(Stdio::null()).output().await.ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).to_string())
}

/// Git working on an index of its own, so that the user's is never touched.
/// `input` is what the command reads.
async fn git_aside(top: &Path, index: &Path, args: &[&str], input: &[u8]) -> Option<String> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("git").args(args).current_dir(top).env("GIT_INDEX_FILE", index).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    stdin.write_all(input).await.ok()?;
    drop(stdin);
    let output = child.wait_with_output().await.ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).to_string())
}

/// A file Git does not know that is too big to be copied into the
/// repository for a comparison: only whether it changed is known.
#[derive(Debug, Clone, PartialEq)]
struct Large {
    path: String,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

/// Beyond this size a file Git does not know is not copied into the
/// repository's objects: a command may have left a file of several gigabytes.
const LARGE: u64 = 4 * 1024 * 1024;

/// The files of the working tree at one moment: those Git follows as they
/// are on disk, and those it does not know yet, which a `git stash` leaves
/// out. Comparing two of them shows what was done in between and nothing
/// else, whether or not it was committed meanwhile.
struct Snapshot {
    /// The top of the repository: every path is told from there.
    top: std::path::PathBuf,
    /// A Git tree holding the files.
    tree: String,
    large: Vec<Large>,
    /// The commit the branch was at.
    head: Option<String>,
}

async fn snapshot(cwd: &Path) -> Option<Snapshot> {
    static TAKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let top = std::path::PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"]).await?.trim_end_matches('\n'));
    let folder = std::path::PathBuf::from(git(&top, &["rev-parse", "--absolute-git-dir"]).await?.trim_end_matches('\n'));
    // A copy of the user's index: Git then reads again only the files that changed.
    let index = folder.join(format!("serge-code-index-{}-{}", std::process::id(), TAKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    if let Some(current) = git(&top, &["rev-parse", "--git-path", "index"]).await {
        let _ = tokio::fs::copy(top.join(current.trim_end_matches('\n')), &index).await;
    }
    let mut small = Vec::new();
    let mut large = Vec::new();
    for path in git(&top, &["ls-files", "--others", "--exclude-standard", "-z"]).await.unwrap_or_default().split('\0') {
        if path.is_empty() || is_artefact(path) {
            continue;
        }
        // A folder listed as one thing is another repository: not ours to read.
        let Some(about) = tokio::fs::symlink_metadata(top.join(path)).await.ok().filter(|about| !about.is_dir()) else {
            continue;
        };
        if about.is_file() && about.len() > LARGE {
            large.push(Large { path: path.to_string(), size: about.len(), modified: about.modified().ok() });
        } else {
            small.extend_from_slice(path.as_bytes());
            small.push(0);
        }
    }
    let taken = async {
        git_aside(&top, &index, &["add", "-u"], b"").await?;
        if !small.is_empty() {
            git_aside(&top, &index, &["update-index", "--add", "-z", "--stdin"], &small).await?;
        }
        git_aside(&top, &index, &["write-tree"], b"").await
    }
    .await;
    let _ = tokio::fs::remove_file(&index).await;
    let _ = tokio::fs::remove_file(index.with_extension("lock")).await;
    let head = git(&top, &["rev-parse", "--verify", "-q", "HEAD"]).await.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Some(Snapshot { tree: taken?.trim().to_string(), top, large, head })
}

/// The first bytes of a regular file, at most `limit` of them.
async fn read_start(path: &std::path::Path, limit: u64) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    if !tokio::fs::symlink_metadata(path).await.ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(path).await.ok()?.take(limit).read_to_end(&mut bytes).await.ok()?;
    Some(bytes)
}

/// Folders and files that tools leave behind and that are nobody's work: a
/// reviewer shown them wastes its time on them, or refuses good work for them.
fn is_artefact(path: &str) -> bool {
    const FOLDERS: &[&str] = &["__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", "node_modules", ".playwright-cli", ".serge-code"];
    path.split('/').any(|part| FOLDERS.contains(&part)) || path.ends_with(".pyc") || path.ends_with(".pyo") || path.ends_with(".DS_Store")
}

/// What changed in the files since `base`: a short summary and the full diff.
async fn changes(cwd: &Path, base: &Snapshot) -> (String, String) {
    let Some(now) = snapshot(cwd).await else {
        return (String::new(), String::new());
    };
    // A big file that was there and did not change is no part of the work,
    // even if it was committed meanwhile.
    let same: Vec<String> = base.large.iter().filter(|before| now.large.contains(before) || unchanged(&base.top, before)).map(|before| format!(":(exclude,top,literal){}", before.path)).collect();
    let mut stat = String::new();
    let mut diff = String::new();
    for (text, option) in [(&mut stat, "--stat"), (&mut diff, "--patch")] {
        let mut args = vec!["diff", option, base.tree.as_str(), now.tree.as_str(), "--", "."];
        args.extend(same.iter().map(String::as_str));
        *text = git(&base.top, &args).await.unwrap_or_default();
    }
    for file in &now.large {
        let what = match base.large.iter().find(|before| before.path == file.path) {
            Some(before) if before == file => continue,
            Some(_) => "changed",
            None => "new file",
        };
        stat.push_str(&format!(" {} ({what})\n", file.path));
        // Only the beginning is read.
        let content = match read_start(&base.top.join(&file.path), 80_000).await {
            Some(bytes) if !bytes.iter().take(8192).any(|b| *b == 0) => String::from_utf8_lossy(&bytes).chars().take(20_000).collect(),
            _ => "[binary or unreadable]".to_string(),
        };
        diff.push_str(&format!("\n--- {what}: {} ---\n{content}\n", file.path));
    }
    for before in &base.large {
        if tokio::fs::symlink_metadata(base.top.join(&before.path)).await.is_err() {
            stat.push_str(&format!(" {} (deleted)\n", before.path));
            diff.push_str(&format!("\n--- deleted: {} ---\n", before.path));
        }
    }
    (stat, diff)
}

/// True when a big file is on disk as it was.
fn unchanged(top: &Path, before: &Large) -> bool {
    std::fs::symlink_metadata(top.join(&before.path)).map(|about| about.len() == before.size && about.modified().ok() == before.modified).unwrap_or(false)
}

/// What the reviewer and the lead cannot see in a diff and must not have to
/// guess: the branch, the commits this work made, what is left uncommitted,
/// and whether the branch is where its remote one is.
async fn repository_state(base: &Snapshot) -> String {
    let top = &base.top;
    let mut text = String::new();
    let branch = git(top, &["branch", "--show-current"]).await.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    text.push_str(&format!("- Branch: {}\n", branch.as_deref().unwrap_or("none (detached HEAD)")));
    let head = git(top, &["rev-parse", "--verify", "-q", "HEAD"]).await.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    match (&base.head, &head) {
        (before, now) if before == now => text.push_str("- Commits made during this work: none\n"),
        (Some(before), Some(_)) => {
            if git(top, &["merge-base", "--is-ancestor", before, "HEAD"]).await.is_none() {
                let was = git(top, &["log", "-1", "--format=%h %s", before]).await.unwrap_or_default();
                text.push_str(&format!("- HISTORY REWRITTEN during this work: the commit the branch was at when it started ({}) is no longer part of it (amended, rebased or reset).\n", was.trim()));
            }
            let range = format!("{before}..HEAD");
            let made = git(top, &["log", "--format=%h %s", "--stat", "--stat-width=100", "-n", "20", &range]).await.unwrap_or_default();
            text.push_str(&format!("- Commits made during this work, with the files each holds:\n{}\n", indent(made.trim_end())));
        }
        (None, Some(_)) => {
            let made = git(top, &["log", "--format=%h %s", "-n", "20"]).await.unwrap_or_default();
            text.push_str(&format!("- Commits made during this work (the first of the repository):\n{}\n", indent(made.trim_end())));
        }
        _ => {}
    }
    let left = git(top, &["status", "--short"]).await.unwrap_or_default();
    let left: Vec<&str> = left.lines().filter(|line| !is_artefact(line.get(3..).unwrap_or(""))).collect();
    if left.is_empty() {
        text.push_str("- Not committed: nothing, the working tree is clean\n");
    } else {
        let more = if left.len() > 60 { format!("\n  … and {} more", left.len() - 60) } else { String::new() };
        text.push_str(&format!("- Not committed (git status --short):\n{}{more}\n", indent(&left[..left.len().min(60)].join("\n"))));
    }
    match git(top, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).await.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(upstream) => {
            let counts = git(top, &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]).await.unwrap_or_default();
            let mut counts = counts.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
            let (behind, ahead) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
            let place = match (behind, ahead) {
                (0, 0) => "at the same commit: everything committed is pushed".to_string(),
                (0, ahead) => format!("{ahead} commit(s) of the branch are not pushed"),
                (behind, 0) => format!("the branch is {behind} commit(s) behind it"),
                (behind, ahead) => format!("they diverge: {ahead} commit(s) not pushed, {behind} on the remote that the branch does not have"),
            };
            text.push_str(&format!("- Remote branch {upstream}, as this machine last saw it: {place}\n"));
        }
        None => text.push_str("- Remote branch: the branch follows none\n"),
    }
    text
}

fn indent(text: &str) -> String {
    text.lines().map(|line| format!("  {line}")).collect::<Vec<_>>().join("\n")
}

fn last_text(history: &[Message]) -> Option<String> {
    history.iter().rev().find_map(|m| match m {
        Message::Assistant { content, .. } if !content.trim().is_empty() => Some(content.clone()),
        _ => None,
    })
}

fn bullet(items: &[String]) -> String {
    items.iter().map(|i| format!("- {i}")).collect::<Vec<_>>().join("\n")
}

struct CheckResult {
    command: String,
    ok: bool,
    output: String,
}

impl CheckResult {
    /// The shell could not run the command (not found, not executable): the
    /// check is wrong, not the code, and no developer can fix that.
    fn unrunnable(&self) -> bool {
        !self.ok && (self.output.starts_with("exit code 127") || self.output.starts_with("exit code 126"))
    }
}

/// What a reviewer decided: whether the change can go to the user, what
/// must be fixed first, and what would only be better.
#[derive(Debug, Clone, Default, PartialEq)]
struct Verdict {
    approved: bool,
    remarks: Vec<String>,
    suggestions: Vec<String>,
}

impl Verdict {
    fn read(arguments: &str) -> Self {
        let verdict: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        let list = |name: &str| -> Vec<String> {
            verdict[name].as_array().map(|list| list.iter().map(|r| r.as_str().map(str::to_string).unwrap_or_else(|| r.to_string())).filter(|r| !r.trim().is_empty()).collect()).unwrap_or_default()
        };
        let (remarks, suggestions) = (list("remarks"), list("suggestions"));
        // A verdict with remarks is not an approval, whatever the flag says;
        // and one that names nothing to fix, only what would be better, is one.
        let approved = remarks.is_empty() && (verdict["approved"].as_bool().unwrap_or(false) || !suggestions.is_empty());
        Self { approved, remarks, suggestions }
    }

    fn event(&self) -> EventKind {
        EventKind::Review { approved: self.approved, remarks: self.remarks.clone(), suggestions: self.suggestions.clone() }
    }
}

struct Worker {
    turn: Turn,
    history: Vec<Message>,
    model: String,
    report: String,
}

struct Delegation<'a> {
    chain: &'a Chain,
    sink: &'a dyn Sink,
    ledger: &'a mut Ledger,
    request: &'a str,
    /// Stops this delegation: the user stopped the turn, or wrote something
    /// that makes this work wrong, and the lead takes the hand back.
    halt: CancellationToken,
}

impl Delegation<'_> {
    fn stopped(&self) -> bool {
        self.halt.is_cancelled()
    }

    fn developer(&self, model: &str, effort: Option<String>) -> Result<Turn, String> {
        let (provider, name) = self.chain.providers.resolve(model).map_err(|e| format!("{e:#}"))?;
        Ok(Turn {
            provider,
            model: name,
            bills: ("developer", model.to_string()),
            effort,
            tools: ToolContext { access: Access::Full, asks: false, notes: Default::default(), sees: catalog::lookup(model).map(|m| m.images).unwrap_or(true), ..self.chain.tools.clone() },
            max_steps: self.chain.config.chain.max_steps,
            cancel: self.halt.clone(),
            compaction: crate::session::Session::compaction(&self.chain.config, &self.chain.providers, model),
            start_tokens: 0,
            handoff_tools: Vec::new(),
            inbox: self.chain.mail.as_ref().map(|mail| mail.developers.clone()),
        })
    }

    /// Records what a developer spent, its summaries included.
    fn account(&mut self, worker: &Worker, spent: (Usage, Usage)) {
        self.ledger.add("developer", &worker.model, &spent.0);
        if let Some(compaction) = &worker.turn.compaction {
            self.ledger.add("summary", &compaction.reference, &spent.1);
        }
    }

    async fn work(&mut self, worker: &mut Worker) {
        let spent = work(self.sink, worker).await;
        self.account(worker, spent);
    }

    async fn run_checks(&self, commands: &[String]) -> Vec<CheckResult> {
        let mut results = Vec::new();
        for command in commands {
            if self.stopped() {
                break;
            }
            let arguments = json!({"command": command, "timeout_seconds": 900}).to_string();
            let output = tools::run(&self.chain.tools, "run_command", &arguments, &self.halt).await;
            self.sink.event(EventKind::Check { command: command.clone(), ok: output.ok, summary: output.summary.clone(), tests: output.tests.clone() });
            results.push(CheckResult { command: command.clone(), ok: output.ok, output: output.content });
        }
        results
    }

    /// Asks the reviewer. `None`: no verdict could be had.
    #[allow(clippy::too_many_arguments)]
    async fn review(&mut self, plan: &Plan, stat: &str, diff: &str, state: &str, checks: &[CheckResult], earlier: &[String], since: Option<&str>, at: Place) -> Option<Verdict> {
        let role = self.chain.config.roles.reviewer_role();
        let (provider, model) = match self.chain.providers.resolve(&role.model) {
            Ok(resolved) => resolved,
            Err(error) => {
                self.sink.event(EventKind::Error { message: format!("no review: {error:#}") });
                return None;
            }
        };
        let effort = crate::config::effort_picked(plan.reviewer_effort.as_deref(), &role, &self.chain.config.roles.member("reviewer").1).map(|e| catalog::fit_effort(&role.model, &e));
        self.sink.event(EventKind::Stage { role: "reviewer".into(), title: String::new(), model: role.model.clone(), effort: effort.clone(), at });
        let cwd = &self.chain.tools.cwd;
        let mut input = format!("The user's request, which the lead may carry out in several steps:\n{}\n\nThe lead's plan for this step, the work you judge:\n", self.request);
        for (index, task) in plan.tasks.iter().enumerate() {
            input.push_str(&format!("{}. {}: {}\n", index + 1, task.title, task.brief));
        }
        if !plan.criteria.is_empty() {
            input.push_str(&format!("\nWhat must be true at the end:\n{}\n", bullet(&plan.criteria)));
        }
        // What the user added while the developers worked is part of what
        // was asked: a reviewer that does not know it refuses the right work.
        let passed = self.chain.mail.as_ref().map(|mail| mail.passed.lock().unwrap().clone()).unwrap_or_default();
        if !passed.is_empty() {
            input.push_str(&format!("\nWhile the developers worked, the user changed what is asked; where it differs from the plan above, this is what counts:\n{}\n", bullet(&passed)));
        }
        if !checks.is_empty() {
            input.push_str("\nChecks run after the change:\n");
            for check in checks {
                input.push_str(&format!("$ {} → {}\n", check.command, if check.ok { "passed" } else { "FAILED" }));
            }
        }
        if !earlier.is_empty() {
            input.push_str(&format!("\nRemarks of the previous review; make sure they were dealt with:\n{}\n", bullet(earlier)));
        }
        // A second reading begins with what the correction changed: a remark
        // left as it was is seen at once, without reading the whole again.
        if let Some(since) = since.filter(|since| !since.trim().is_empty()) {
            input.push_str(&format!(
                "\nThis work was read before, and sent back with the remarks above. What the developer changed since that reading:\n{}\n\nBegin with these changes. If a remark is not dealt with, or if these changes are wrong, submit your verdict at once, without reading further. Otherwise go over the rest of the diff below, which that reading found acceptable apart from its remarks: look for what the new changes may have broken in it, not for what was already judged.\n",
                clip(since)
            ));
        }
        if !state.is_empty() {
            input.push_str(&format!("\nState of the repository, read by Serge Code just now (you need not check it, and cannot):\n{state}"));
        }
        input.push_str(&format!("\nFiles this work changed:\n{stat}\nThe diff:\n{}", clip(diff)));
        let turn = Turn {
            provider,
            model,
            bills: ("reviewer", role.model.clone()),
            effort,
            tools: ToolContext { access: Access::Read, asker: None, asks: false, sees: catalog::lookup(&role.model).map(|m| m.images).unwrap_or(true), ..self.chain.tools.clone() },
            max_steps: self.chain.config.chain.max_steps,
            cancel: self.halt.clone(),
            compaction: None,
            start_tokens: 0,
            handoff_tools: vec![review_spec()],
            inbox: None,
        };
        let mut history = vec![Message::System { content: prompt::reviewer_prompt(cwd, &self.chain.tools.roots) }, Message::user(input)];
        for _ in 0..2 {
            let outcome = run_turn(&turn, &mut history, &RoleSink { inner: self.sink, role: "reviewer" }).await;
            self.ledger.add("reviewer", &role.model, &outcome.usage);
            if let Some((calls, index)) = outcome.handoff {
                let verdict = Verdict::read(&calls[index].arguments);
                self.sink.event(verdict.event());
                return Some(verdict);
            }
            if outcome.reason != EndReason::Done {
                break;
            }
            history.push(Message::user("Finish by calling submit_review with your verdict."));
        }
        None
    }

    /// The integrator looks at the version taken after the change, next to
    /// the one before it. Returns what the lead is told: the files, and the
    /// verdict on how the pages look.
    async fn look(&mut self, plan: &Plan, taken: &crate::captures::Taken, only: Option<&crate::captures::Scope>, session_dir: &Path) -> String {
        let after = crate::captures::folder_of(session_dir, taken.version);
        let before = taken.version.checked_sub(1).map(|earlier| crate::captures::folder_of(session_dir, earlier));
        let pages = crate::captures::index_of(&after).pages;
        let mut files = String::new();
        let mut shots: Vec<String> = std::fs::read_dir(&after).map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().filter(|n| n.ends_with(".png")).map(str::to_string)).collect()).unwrap_or_default();
        shots.sort();
        // Only what the change can alter is looked at: the rest was not taken again.
        if let (Some(scope), Some(preview)) = (only, self.chain.tools.watch.as_ref().and_then(|watch| crate::preview::of(&watch.store, &self.chain.tools.cwd))) {
            let named: Vec<String> = shots.iter().filter(|shot| scope.holds_file(&preview, shot)).cloned().collect();
            if !named.is_empty() {
                shots = named;
            }
        }
        for shot in &shots {
            let (name, width) = shot.trim_end_matches(".png").rsplit_once('-').unwrap_or((shot, ""));
            let page = pages.iter().find(|(known, _)| known == name).map(|(_, page)| page.as_str()).unwrap_or(name);
            files.push_str(&format!("- page {page} at {width}px: now {}", after.join(shot).display()));
            match before.as_ref().map(|folder| folder.join(shot)).filter(|file| file.is_file()) {
                Some(earlier) => files.push_str(&format!(", before {}\n", earlier.display())),
                None => files.push('\n'),
            }
        }
        let mut told = format!("\nScreenshots of the pages were taken after the change: they are version {} of this session, which the user compares with the earlier ones on the follow-up site. Files:\n{files}", taken.version);
        let config = &self.chain.config;
        // The integrator is the role set for it, else the lead when it reads images.
        let role = config.roles.integrator.clone().filter(|r| !r.model.is_empty()).unwrap_or_else(|| config.roles.lead.clone());
        let sees = catalog::lookup(&role.model).map(|m| m.images).unwrap_or(true);
        let Ok((provider, model)) = self.chain.providers.resolve(&role.model) else {
            return told;
        };
        if !sees {
            told.push_str("Nobody looked at them: no model that reads images is set for the integrator role.\n");
            return told;
        }
        let effort = crate::config::effort_picked(plan.integrator_effort.as_deref(), &role, &config.roles.member("integrator").1).map(|e| catalog::fit_effort(&role.model, &e));
        self.sink.event(EventKind::Stage { role: "integrator".into(), title: String::new(), model: role.model.clone(), effort: effort.clone(), at: Default::default() });
        let mut tools = ToolContext { access: Access::Read, asker: None, asks: false, sees: true, ..self.chain.tools.clone() };
        tools.readable.push(session_dir.join("captures"));
        let turn = Turn {
            provider,
            model,
            bills: ("integrator", role.model.clone()),
            effort,
            tools,
            max_steps: config.chain.max_steps,
            cancel: self.halt.clone(),
            compaction: None,
            start_tokens: 0,
            handoff_tools: vec![review_spec()],
            inbox: None,
        };
        let mut input = format!("The user's request:\n{}\n\nThe lead's plan:\n", self.request);
        for (index, task) in plan.tasks.iter().enumerate() {
            input.push_str(&format!("{}. {}: {}\n", index + 1, task.title, task.brief));
        }
        input.push_str(&format!("\nThe screenshots:\n{files}"));
        let mut history = vec![Message::System { content: prompt::integrator_prompt(&self.chain.tools.cwd, &self.chain.tools.roots) }, Message::user(input)];
        for _ in 0..2 {
            let outcome = run_turn(&turn, &mut history, &RoleSink { inner: self.sink, role: "integrator" }).await;
            self.ledger.add("integrator", &role.model, &outcome.usage);
            if let Some((calls, index)) = outcome.handoff {
                let verdict = Verdict::read(&calls[index].arguments);
                self.sink.event(verdict.event());
                told.push_str(&if verdict.approved { "Visual review by the integrator: the pages look right.\n".to_string() } else { format!("Visual review by the integrator: NOT approved. Remarks:\n{}\n", bullet(&verdict.remarks)) });
                if !verdict.suggestions.is_empty() {
                    told.push_str(&format!("Suggestions of the integrator, which do not prevent showing the pages:\n{}\n", bullet(&verdict.suggestions)));
                }
                return told;
            }
            if outcome.reason != EndReason::Done {
                break;
            }
            history.push(Message::user("Finish by calling submit_review with your verdict."));
        }
        told.push_str("The integrator gave no verdict on the screenshots.\n");
        told
    }

    async fn run(&mut self, arguments: &str) -> String {
        let mut plan: Plan = match serde_json::from_str(arguments) {
            Ok(plan) => plan,
            Err(error) => return format!("Error: the arguments of delegate are not valid ({error}). Expected: {{\"tasks\": [{{\"title\": \"...\", \"brief\": \"...\"}}], \"checks\": [\"...\"], \"criteria\": [\"...\"]}}; every task is an object with its own brief."),
        };
        if plan.tasks.is_empty() {
            return "Error: give at least one task.".into();
        }
        if plan.tasks.iter().any(|task| task.brief.trim().is_empty()) {
            return "Error: every task needs a brief.".into();
        }
        // A task without a title takes the title of the whole work, or the start of its brief.
        let whole = plan.title.clone().filter(|t| !t.trim().is_empty());
        for task in &mut plan.tasks {
            if task.title.trim().is_empty() {
                task.title = whole.clone().unwrap_or_else(|| task.brief.split_whitespace().take(8).collect::<Vec<_>>().join(" "));
            }
        }
        let config = &self.chain.config;
        let (models, efforts) = config.roles.developer_choices();
        let default_effort = efforts.iter().find(|e| *e == "high").or(efforts.last()).cloned();
        let cwd = self.chain.tools.cwd.clone();
        let roots = self.chain.tools.roots.clone();
        let listing = skills::listing(&self.chain.tools.skills);
        let base = snapshot(&cwd).await;
        let total = plan.tasks.len();
        let place = plan.place();
        let outline: Vec<String> = plan.tasks.iter().enumerate().map(|(i, t)| format!("{}. {}", i + 1, t.title)).collect();

        let mut workers: Vec<Worker> = Vec::new();
        // One after the other, in the order given, so that a task finds what
        // the ones before it did. At the same time only when the lead says
        // that no task needs another, and each names files of its own.
        let together = total > 1 && plan.parallel && disjoint(&plan.tasks);
        // Who gets each task: the model and the effort the lead asked for, when they are among the choices.
        let given: Vec<(String, Option<String>)> = plan
            .tasks
            .iter()
            .map(|task| {
                let model = task.model.clone().filter(|m| models.contains(m)).unwrap_or_else(|| models[0].clone());
                let effort = task.effort.clone().filter(|e| efforts.contains(e)).or_else(|| default_effort.clone()).map(|e| catalog::fit_effort(&model, &e));
                (model, effort)
            })
            .collect();
        // Kept in the journal word for word: it is what a report of the work is made from.
        self.sink.event(EventKind::Delegated {
            tasks: plan
                .tasks
                .iter()
                .zip(&given)
                .map(|(task, (model, effort))| Brief { title: task.title.clone(), brief: task.brief.clone(), files: task.files.clone(), model: model.clone(), effort: effort.clone(), skills: task.skills.clone() })
                .collect(),
            checks: plan.checks.clone(),
            criteria: plan.criteria.clone(),
            steps: if place.step.is_some() { plan.steps.clone() } else { Vec::new() },
            step: place.step,
        });
        for (index, task) in plan.tasks.iter().enumerate() {
            let (model, effort) = given[index].clone();
            let turn = match self.developer(&model, effort.clone()) {
                Ok(turn) => turn,
                Err(error) => return format!("Error: {error}"),
            };
            let title = if total > 1 { format!("{}/{total} {}", index + 1, task.title) } else { task.title.clone() };
            let mut brief = format!("Task: {}\n\n{}\n", task.title, task.brief);
            if !task.files.is_empty() {
                brief.push_str(&format!("\nFiles concerned: {}\n", task.files.join(", ")));
            }
            for name in &task.skills {
                if let Some(skill) = self.chain.tools.skills.iter().find(|s| &s.name == name) {
                    brief.push_str(&format!("\n{}\n", skills::load(skill)));
                }
            }
            if total > 1 {
                brief.push_str(&format!("\nThe whole work is split into these tasks; you do only number {}:\n{}\n", index + 1, outline.join("\n")));
            }
            if total > 1 && !together && index > 0 {
                brief.push_str("\nThe tasks before yours are finished: their work is in the files, not committed unless one of them was asked to commit.\n");
            }
            if together {
                brief.push_str("\nOther developers work at the same time on the other tasks: touch only the files of your task.\n");
            }
            if !plan.criteria.is_empty() {
                brief.push_str(&format!("\nWhat must be true at the end of the whole work:\n{}\n", bullet(&plan.criteria)));
            }
            if !plan.checks.is_empty() {
                brief.push_str(&format!("\nChecks that will be run after your work:\n{}\n", plan.checks.iter().map(|c| format!("$ {c}")).collect::<Vec<_>>().join("\n")));
            }
            let history = vec![Message::System { content: prompt::developer_prompt(&cwd, &roots, &listing) }, Message::user(brief)];
            let mut worker = Worker { turn, history, model: model.clone(), report: String::new() };
            let doing = Place { task: Some(index as u32 + 1), tasks: Some(total as u32), ..place.clone() };
            if together {
                self.sink.event(EventKind::Stage { role: "developer".into(), title, model, effort, at: doing.clone() });
                workers.push(worker);
                continue;
            }
            self.sink.event(EventKind::Stage { role: "developer".into(), title, model, effort, at: doing });
            self.work(&mut worker).await;
            workers.push(worker);
            if self.stopped() {
                return "Stopped by the user.".into();
            }
        }
        if together {
            let sink = self.sink;
            let spent = futures_util::future::join_all(workers.iter_mut().map(|worker| work(sink, worker))).await;
            for (index, spent) in spent.into_iter().enumerate() {
                let (model, summarizer) = (workers[index].model.clone(), workers[index].turn.compaction.as_ref().map(|c| c.reference.clone()));
                self.ledger.add("developer", &model, &spent.0);
                if let Some(summarizer) = summarizer {
                    self.ledger.add("summary", &summarizer, &spent.1);
                }
            }
            if self.stopped() {
                return "Stopped by the user.".into();
            }
        }

        let rounds = config.chain.review_rounds.max(1);
        let mut round = 0;
        let (mut stat, mut diff);
        let mut checks: Vec<CheckResult>;
        let mut verdict: Option<Verdict> = None;
        let mut state = String::new();
        let mut earlier: Vec<String> = Vec::new();
        // The diff of the previous round, to see whether a fix changed anything.
        let mut reviewed: Option<String> = None;
        // The files as the reviewer last read them: the next reading is
        // shown what changed since.
        let mut read: Option<Snapshot> = None;
        loop {
            round += 1;
            (stat, diff) = match &base {
                Some(base) => changes(&cwd, base).await,
                None => (String::new(), String::new()),
            };
            checks = self.run_checks(&plan.checks).await;
            if self.stopped() {
                return "Stopped by the user.".into();
            }
            if let Some(base) = &base {
                state = repository_state(base).await;
            }
            if base.is_some() && stat.trim().is_empty() {
                verdict = None;
                break;
            }
            // What was reviewed is the files and where the repository stands.
            let seen = format!("{diff}\n{state}");
            let same_diff = base.is_some() && reviewed.as_deref() == Some(seen.as_str());
            // The same diff gets the same verdict: no second review of it.
            if !(same_diff && verdict.is_some()) {
                let shown = if base.is_some() {
                    diff.clone()
                } else {
                    let reports: Vec<String> = workers.iter().map(|w| w.report.clone()).collect();
                    format!("[this folder is not a Git repository: no diff. Read the files the developers name in their reports.]\n{}", reports.join("\n\n"))
                };
                let since = match &read {
                    Some(read) => Some(changes(&cwd, read).await.1),
                    None => None,
                };
                read = if base.is_some() { snapshot(&cwd).await } else { None };
                verdict = self.review(&plan, &stat, &shown, &state, &checks, &earlier, since.as_deref(), Place { round: Some(round), rounds: Some(rounds), ..place.clone() }).await;
                if self.stopped() {
                    return "Stopped by the user.".into();
                }
            }
            let failed: Vec<&CheckResult> = checks.iter().filter(|c| !c.ok && !c.unrunnable()).collect();
            let approved = verdict.as_ref().map(|verdict| verdict.approved).unwrap_or(true);
            // Stop when all is well, when the rounds are spent, or when the
            // last fix changed nothing: asking again would only cost more.
            if (approved && failed.is_empty()) || round >= rounds || (same_diff && round > 1) {
                break;
            }
            reviewed = Some(seen);
            let remarks = verdict.as_ref().map(|verdict| verdict.remarks.clone()).unwrap_or_default();
            let mut fix = String::from("Your work was reviewed and checked. Fix what follows, run the checks again, then report. If a remark is wrong, say why instead of obeying it. Never undo or rewrite what is already pushed to answer a remark: add a commit.\n");
            if !remarks.is_empty() {
                fix.push_str(&format!("\nRemarks of the reviewer:\n{}\n", bullet(&remarks)));
            }
            for check in &failed {
                fix.push_str(&format!("\nThis check failed:\n$ {}\n{}\n", check.command, check.output));
            }
            earlier = remarks;
            if workers.len() == 1 {
                let mut worker = workers.remove(0);
                self.sink.event(EventKind::Stage { role: "developer".into(), title: format!("fix {round}"), model: worker.model.clone(), effort: worker.turn.effort.clone(), at: Place { round: Some(round), rounds: Some(rounds), ..place.clone() } });
                worker.history.push(Message::user(fix));
                self.work(&mut worker).await;
                workers.push(worker);
            } else {
                // Several developers worked: a fresh one gets the whole picture.
                let model = models[0].clone();
                let effort = efforts.last().cloned().map(|e| catalog::fit_effort(&model, &e));
                let turn = match self.developer(&model, effort.clone()) {
                    Ok(turn) => turn,
                    Err(error) => return format!("Error: {error}"),
                };
                self.sink.event(EventKind::Stage { role: "developer".into(), title: format!("fix {round}"), model: model.clone(), effort, at: Place { round: Some(round), rounds: Some(rounds), ..place.clone() } });
                let brief = format!("Other developers did this work:\n{}\n\n{fix}\nThe changes so far:\n{}", outline.join("\n"), clip(&diff));
                let history = vec![Message::System { content: prompt::developer_prompt(&cwd, &roots, &listing) }, Message::user(brief)];
                let mut worker = Worker { turn, history, model, report: String::new() };
                self.work(&mut worker).await;
                workers.push(worker);
            }
            if self.stopped() {
                return "Stopped by the user.".into();
            }
        }

        if !stat.trim().is_empty() {
            self.sink.event(EventKind::Changes { stat: stat.clone() });
        }
        let mut visual = String::new();
        // The pages after the change are the next version of the session. The
        // one before was taken by itself, ahead of the first change.
        if let Some(watch) = self.chain.tools.watch.clone() {
            let only = crate::captures::Scope { pages: plan.pages.clone(), widths: plan.widths.clone() };
            let only = Some(&only).filter(|scope| scope.pages.is_some() || scope.widths.is_some());
            if let Some(taken) = watch.after_change(&self.chain.tools, only, &self.halt).await {
                visual = self.look(&plan, &taken, only, &watch.session_dir).await;
            }
            if self.stopped() {
                return "Stopped by the user.".into();
            }
        }

        let mut report = String::from("Report of the delegation.\n\nDevelopers:\n");
        for (index, worker) in workers.iter().enumerate() {
            let title = plan.tasks.get(index).map(|t| t.title.as_str()).unwrap_or("fix");
            report.push_str(&format!("{}. {title} ({}):\n{}\n\n", index + 1, worker.model, worker.report));
        }
        match &verdict {
            Some(verdict) if verdict.approved => report.push_str(&format!("Review: approved at round {round}.\n")),
            Some(verdict) => report.push_str(&format!("Review: NOT approved after {round} round(s). Open remarks:\n{}\n", bullet(&verdict.remarks))),
            None if base.is_some() && stat.trim().is_empty() => report.push_str("Review: none, because no file was changed.\n"),
            None => report.push_str("Review: the reviewer gave no verdict.\n"),
        }
        if let Some(suggestions) = verdict.as_ref().map(|verdict| &verdict.suggestions).filter(|list| !list.is_empty()) {
            report.push_str(&format!("Suggestions of the reviewer, which do not prevent handing the work over and which nobody acted on:\n{}\n", bullet(suggestions)));
        }
        if checks.is_empty() {
            report.push_str("Checks: none were given.\n");
        }
        for check in &checks {
            if check.ok {
                report.push_str(&format!("Check passed: $ {}\n", check.command));
            } else if check.unrunnable() {
                report.push_str(&format!("Check COULD NOT RUN (the command does not exist on this machine, so it proves nothing): $ {}\n{}\n", check.command, first_lines(&check.output, 5)));
            } else {
                report.push_str(&format!("Check FAILED: $ {}\n{}\n", check.command, first_lines(&check.output, 60)));
            }
        }
        if base.is_some() {
            report.push_str(&format!("\nState of the repository:\n{state}\nFiles this work changed:\n{stat}\nThe diff:\n{}\n", clip(&diff)));
        } else {
            report.push_str("\nThis folder is not a Git repository: there is no diff. Read the files to verify.\n");
        }
        report.push_str(&visual);
        report.push_str("\nNow verify each criterion yourself, then answer the user, or call delegate again with a precise fix.");
        report
    }
}

/// One developer does its task. Returns what it spent: its own requests, and the summaries.
async fn work(sink: &dyn Sink, worker: &mut Worker) -> (Usage, Usage) {
    let outcome = run_turn(&worker.turn, &mut worker.history, &RoleSink { inner: sink, role: "developer" }).await;
    worker.report = match outcome.reason {
        EndReason::Done => last_text(&worker.history).unwrap_or_else(|| "[no report]".into()),
        EndReason::Error => "[the developer stopped on an error from its provider; its work may be unfinished]".into(),
        EndReason::StepLimit => "[the developer reached the step limit; its work may be unfinished]".into(),
        EndReason::Stopped => "[stopped by the user]".into(),
    };
    (outcome.usage, outcome.summary_usage)
}

/// True when no file is named by two tasks: such tasks can be done at the same time.
fn disjoint(tasks: &[Task]) -> bool {
    let mut seen = std::collections::HashSet::new();
    tasks.iter().all(|task| !task.files.is_empty() && task.files.iter().all(|file| seen.insert(file.trim_start_matches("./").to_string())))
}

fn first_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= count {
        return text.to_string();
    }
    let tail = &lines[lines.len() - count..];
    format!("[…]\n{}", tail.join("\n"))
}

/// Runs a turn of the whole team. `history` is the lead's conversation and
/// already ends with the user's message.
pub async fn run_chain(chain: &Chain, history: &mut Vec<Message>, sink: &dyn Sink) -> ChainOutcome {
    let mut ledger = Ledger::default();
    let config = &chain.config;
    let lead_model = config.roles.lead.model.clone();
    let (provider, model) = match chain.providers.resolve(&lead_model) {
        Ok(resolved) => resolved,
        Err(error) => {
            sink.event(EventKind::Error { message: format!("{error:#}") });
            return ChainOutcome { reason: EndReason::Error, roles: Vec::new(), context_tokens: chain.start_tokens };
        }
    };
    let plan_only = chain.tools.access == Access::Read;
    let listing = skills::listing(&chain.tools.skills);
    let skill_names: Vec<&str> = chain.tools.skills.iter().map(|s| s.name.as_str()).collect();
    let system = Message::System { content: prompt::lead_prompt(&chain.tools.cwd, &chain.tools.roots, plan_only, &developers_text(config), &listing) };
    match history.first_mut() {
        Some(first @ Message::System { .. }) => *first = system,
        _ => history.insert(0, system),
    }
    let request = history
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::User { content, .. } => Some(content.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let lead = Turn {
        provider,
        model,
        bills: ("lead", lead_model.clone()),
        effort: config.roles.lead.effort.as_deref().map(|e| catalog::fit_effort(&lead_model, e)),
        tools: ToolContext { access: if plan_only { Access::Read } else { Access::ReadAndRun }, ..chain.tools.clone() },
        max_steps: config.chain.max_steps,
        cancel: chain.cancel.clone(),
        compaction: crate::session::Session::compaction(config, &chain.providers, &lead_model),
        start_tokens: chain.start_tokens,
        handoff_tools: if plan_only { Vec::new() } else { vec![delegate_spec(config, &skill_names)] },
        inbox: chain.mail.as_ref().map(|mail| mail.lead.clone()),
    };
    let summarizer = lead.compaction.as_ref().map(|c| c.reference.clone());
    let mut refused = 0;
    loop {
        let outcome = run_turn(&lead, history, sink).await;
        ledger.add("lead", &lead_model, &outcome.usage);
        if let Some(summarizer) = &summarizer {
            ledger.add("summary", summarizer, &outcome.summary_usage);
        }
        let Some((calls, index)) = outcome.handoff else {
            return ChainOutcome { reason: outcome.reason, roles: ledger.finish(), context_tokens: outcome.context_tokens };
        };
        // The user wrote while the lead was deciding: it reads that first.
        if chain.mail.as_ref().is_some_and(|mail| !mail.lead.lock().unwrap().is_empty()) {
            answer_handoff(history, &calls, index, "Not run: the user wrote to you meanwhile. Read their message, which follows, then call delegate again, changed if need be.".into());
            continue;
        }
        let halt = chain.cancel.child_token();
        if let Some(mail) = &chain.mail {
            *mail.delegation.lock().unwrap() = Some(halt.clone());
        }
        let mut report = Delegation { chain, sink, ledger: &mut ledger, request: &request, halt }.run(&calls[index].arguments).await;
        if let Some(mail) = &chain.mail {
            *mail.delegation.lock().unwrap() = None;
            let passed = std::mem::take(&mut *mail.passed.lock().unwrap());
            let unread = std::mem::take(&mut *mail.developers.lock().unwrap());
            if let Some(why) = mail.interrupted.lock().unwrap().take() {
                report = format!("This delegation was interrupted before its end, because of what the user wrote while the developers worked. What they had done is in the files, unfinished and not reviewed: look at it before going on, then decide what to do (delegate again with the change, or ask the user).\n\n{why}");
            } else if !passed.is_empty() {
                report.push_str(&format!("\n\nWhile this work ran the user wrote, and this was passed on to the developers:\n{}", bullet(&passed)));
            }
            if !unread.is_empty() {
                report.push_str(&format!("\n\nThis was meant for the developers and none of them read it, their work was over:\n{}", bullet(&unread)));
            }
        }
        if report.starts_with("Error:") {
            // Refused before any work: shown, sent back to the lead, and not
            // counted. A lead that cannot get it right is stopped all the same.
            sink.event(EventKind::ToolResult { call_id: calls[index].id.clone(), ok: false, summary: tools::first_line(&report, 160), tests: None });
            refused += 1;
            if refused > 6 {
                answer_handoff(history, &calls, index, report);
                return ChainOutcome { reason: EndReason::StepLimit, roles: ledger.finish(), context_tokens: outcome.context_tokens };
            }
        }
        answer_handoff(history, &calls, index, report);
        if chain.cancel.is_cancelled() {
            return ChainOutcome { reason: EndReason::Stopped, roles: ledger.finish(), context_tokens: outcome.context_tokens };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, say, Recorder};
    use crate::provider::scripted::Scripted;
    use std::sync::Arc;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("README.md"), "start\n").unwrap();
        for args in [vec!["init", "-q"], vec!["add", "-A"], vec!["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-qm", "start"]] {
            assert!(std::process::Command::new("git").args(&args).current_dir(dir.path()).status().unwrap().success());
        }
        dir
    }

    fn chain(dir: &Path, provider: Arc<Scripted>, access: Access) -> Chain {
        let mut config = Config::default();
        config.roles.lead.model = "test/lead".into();
        config.roles.developer.models = vec!["test/dev".into()];
        config.roles.reviewer = Some(crate::config::Role { model: "test/reviewer".into(), ..Default::default() });
        let mut tools = crate::tools::test_context(dir);
        tools.access = access;
        Chain { providers: Providers::single("test", provider), config, tools, cancel: CancellationToken::new(), start_tokens: 0, mail: None }
    }

    #[tokio::test]
    async fn a_remark_and_a_failed_check_go_back_to_the_developer() {
        let dir = repo();
        let plan = r#"{"tasks":[{"title":"Create the file","brief":"Write out.txt saying good."}],"checks":["test -f out.txt","grep -q good out.txt"],"criteria":["out.txt says good"],"steps":["Create the file","Publish it"],"step":1}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "write_file", r#"{"path":"out.txt","content":"bad\n"}"#),
            say("Wrote out.txt."),
            call("r1", "submit_review", r#"{"approved":false,"remarks":["out.txt: it says bad, it must say good"]}"#),
            call("d2", "edit_file", r#"{"path":"out.txt","old_string":"bad","new_string":"good"}"#),
            say("Fixed."),
            call("r2", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            say("Done: out.txt is there and says good."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Create out.txt saying good")];
        let sink = Recorder::default();
        let outcome = run_chain(&chain, &mut history, &sink).await;

        assert_eq!(outcome.reason, EndReason::Done);
        assert_eq!(std::fs::read_to_string(dir.path().join("out.txt")).unwrap(), "good\n");
        let spent = |role: &str| outcome.roles.iter().find(|r| r.role == role).map(|r| r.usage.requests).unwrap_or(0);
        assert_eq!((spent("lead"), spent("developer"), spent("reviewer")), (2, 4, 2));

        let events = sink.events.lock().unwrap();
        let checks: Vec<bool> = events.iter().filter_map(|e| match e { EventKind::Check { ok, .. } => Some(*ok), _ => None }).collect();
        assert_eq!(checks, [true, false, true, true]);
        let reviews: Vec<bool> = events.iter().filter_map(|e| match e { EventKind::Review { approved, .. } => Some(*approved), _ => None }).collect();
        assert_eq!(reviews, [false, true]);
        // What the lead asked is kept word for word, with who got it, and what the work changed.
        assert!(events.iter().any(|e| matches!(e, EventKind::Delegated { tasks, checks, criteria, .. } if tasks[0].brief == "Write out.txt saying good." && tasks[0].model == "test/dev" && checks.len() == 2 && criteria.len() == 1)));
        assert!(events.iter().any(|e| matches!(e, EventKind::Changes { stat } if stat.contains("out.txt"))));
        assert!(events.iter().any(|e| matches!(e, EventKind::ToolCall { role: Some(role), name, .. } if role == "developer" && name == "write_file")));
        // Each stage says where it stands: the step of the lead's plan, the task, the reading or the correction.
        assert!(events.iter().any(|e| matches!(e, EventKind::Delegated { steps, step: Some(1), .. } if steps == &["Create the file", "Publish it"])));
        let places: Vec<(String, Place)> = events.iter().filter_map(|e| match e { EventKind::Stage { role, at, .. } => Some((role.clone(), at.clone())), _ => None }).collect();
        let at = |task: Option<u32>, round: Option<u32>| Place { step: Some(1), steps: Some(2), task, tasks: task, round, rounds: round.map(|_| 3) };
        assert_eq!(
            places,
            [("developer".to_string(), at(Some(1), None)), ("reviewer".to_string(), at(None, Some(1))), ("developer".to_string(), at(None, Some(1))), ("reviewer".to_string(), at(None, Some(2)))]
        );
        // On the wire the place is flat, and absent when there is nothing to say.
        let stage = serde_json::to_value(EventKind::Stage { role: "reviewer".into(), title: String::new(), model: "m".into(), effort: None, at: at(None, Some(2)) }).unwrap();
        assert_eq!(stage, serde_json::json!({"kind": "stage", "role": "reviewer", "title": "", "model": "m", "step": 1, "steps": 2, "round": 2, "rounds": 3}));
        let old: EventKind = serde_json::from_str(r#"{"kind":"stage","role":"developer","title":"fix 1","model":"m"}"#).unwrap();
        assert!(matches!(old, EventKind::Stage { at, .. } if at == Place::default()));
        // Only the lead speaks to the user.
        let said: Vec<&String> = events.iter().filter_map(|e| match e { EventKind::AssistantText { text } => Some(text), _ => None }).collect();
        assert_eq!(said, ["Done: out.txt is there and says good."]);

        let requests = provider.requests.lock().unwrap();
        // The lead cannot write; the developer can; the reviewer reads and gives a verdict.
        let names = |i: usize| requests[i].tools.iter().map(|t| t.name).collect::<Vec<_>>();
        assert!(names(0).contains(&"delegate") && names(0).contains(&"run_command") && !names(0).contains(&"edit_file"));
        assert!(names(1).contains(&"edit_file") && !names(1).contains(&"delegate"));
        assert!(names(3).contains(&"submit_review") && !names(3).contains(&"run_command"));
        // The second reading is shown first what the correction changed since the first.
        let asked = |i: usize| match requests[i].messages.last() {
            Some(Message::User { content, .. }) => content.clone(),
            _ => String::new(),
        };
        assert!(!asked(3).contains("since that reading"));
        let second = asked(6);
        let since = second.split("since that reading:").nth(1).expect("the second reading is told what changed").split("Begin with these changes").next().unwrap().to_string();
        assert!(since.contains("-bad") && since.contains("+good") && !since.contains("new file"), "{since}");
        assert!(second.contains("submit your verdict at once"));
        // The whole diff still follows, for what the correction may have broken.
        assert!(second.split("The diff:").nth(1).unwrap().contains("new file"));
        // The reviewer sees the request, the new file and the failed check.
        let Message::User { content: review_input, .. } = &requests[3].messages[1] else { panic!("no review input") };
        assert!(review_input.contains("Create out.txt saying good") && review_input.contains("out.txt") && review_input.contains("+bad") && review_input.contains("FAILED"));
        // The developer gets the remark and the failing check back.
        let Message::User { content: fix, .. } = requests[4].messages.last().unwrap() else { panic!("no fix") };
        assert!(fix.contains("it must say good") && fix.contains("grep -q good out.txt"));
        // The lead gets the whole report.
        let Message::Tool { content: report, .. } = requests[7].messages.last().unwrap() else { panic!("no report") };
        assert!(report.contains("Review: approved at round 2") && report.contains("Check passed: $ grep -q good out.txt") && report.contains("out.txt") && report.contains("+good") && report.contains("Not committed (git status --short):\n  ?? out.txt"));
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.org"]).args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// What happened on 2027-01-01: a first delegation left a new test file
    /// in the working tree, a second one only had to bump a version and
    /// commit. The reviewer of the second was shown the test file as its
    /// work and none of the rest, had it removed, and the fix rewrote main.
    #[tokio::test]
    async fn a_second_delegation_is_shown_only_what_it_changed_itself() {
        let dir = repo();
        let feature = r#"{"tasks":[{"title":"Feature","brief":"Change README.md and add its test."}]}"#;
        let delivery = r#"{"tasks":[{"title":"Deliver","brief":"Write VERSION, then commit everything. Touch no other file."}]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", feature),
            call("d1", "write_file", r#"{"path":"feature_test.txt","content":"the test of the feature\n"}"#),
            call("d2", "edit_file", r#"{"path":"README.md","old_string":"start","new_string":"started"}"#),
            say("Feature done, with its test."),
            call("r1", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            call("l2", "delegate", delivery),
            call("d3", "write_file", r#"{"path":"VERSION","content":"2\n"}"#),
            call("d4", "run_command", r#"{"command":"git add -A && git -c user.name=t -c user.email=t@example.org commit -qm 'Release 2'"}"#),
            say("Committed."),
            call("r2", "submit_review", r#"{"approved":false,"remarks":[],"suggestions":["VERSION: a changelog line would help"]}"#),
            say("Delivered."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Add the feature and deliver it")];
        let sink = Recorder::default();
        let outcome = run_chain(&chain, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Done);

        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 11, "no fix round: a suggestion sends nobody back to work");
        // The first reviewer sees the feature, test included.
        let Message::User { content: first, .. } = &requests[4].messages[1] else { panic!("no review input") };
        assert!(first.contains("feature_test.txt") && first.contains("README.md") && first.contains("Commits made during this work: none"), "{first}");
        // The second sees the version and the commit, and nothing of the feature.
        let Message::User { content: second, .. } = &requests[9].messages[1] else { panic!("no review input") };
        let shown = second.split("Files this work changed:").nth(1).unwrap();
        assert!(shown.contains("VERSION") && !shown.contains("feature_test.txt") && !shown.contains("README.md"), "{shown}");
        // What it could not go and look at is given to it: the commit holds the feature and nothing is left out.
        assert!(second.contains("Commits made during this work, with the files each holds:") && second.contains("Release 2"), "{second}");
        assert!(second.contains("feature_test.txt |") && second.contains("nothing, the working tree is clean") && second.contains("the branch follows none"), "{second}");
        // A verdict that only suggests is an approval; the lead reads the suggestion.
        let events = sink.events.lock().unwrap();
        assert!(events.iter().any(|e| matches!(e, EventKind::Review { approved: true, suggestions, .. } if suggestions.len() == 1)));
        let Message::Tool { content: report, .. } = requests[10].messages.last().unwrap() else { panic!("no report") };
        assert!(report.contains("Review: approved at round 1") && report.contains("Suggestions of the reviewer") && report.contains("a changelog line would help"), "{report}");
        assert!(dir.path().join("feature_test.txt").exists());
    }

    #[tokio::test]
    async fn a_snapshot_holds_the_files_git_does_not_know_and_leaves_the_index_alone() {
        let dir = repo();
        let path = dir.path();
        std::fs::write(path.join("known.txt"), "a\n").unwrap();
        std::fs::write(path.join("gone.txt"), "to delete\n").unwrap();
        std::fs::write(path.join("big.bin"), vec![7u8; LARGE as usize + 1]).unwrap();
        std::fs::create_dir_all(path.join("node_modules/x")).unwrap();
        std::fs::write(path.join("node_modules/x/index.js"), "x").unwrap();
        let before = snapshot(path).await.unwrap();
        assert_eq!(before.large.len(), 1);
        assert_eq!(changes(path, &before).await, (String::new(), String::new()), "nothing was done yet");

        // A file Git did not know is changed, another removed, a new one written, the README changed.
        std::fs::write(path.join("known.txt"), "b\n").unwrap();
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        std::fs::write(path.join("new.txt"), "n\n").unwrap();
        std::fs::write(path.join("README.md"), "start\nmore\n").unwrap();
        std::fs::write(path.join("node_modules/x/other.js"), "y").unwrap();
        let (stat, diff) = changes(path, &before).await;
        for file in ["known.txt", "gone.txt", "new.txt", "README.md"] {
            assert!(stat.contains(file), "{file} in {stat}");
        }
        assert!(diff.contains("-a\n+b") && diff.contains("-to delete") && diff.contains("+n") && diff.contains("+more"), "{diff}");
        assert!(!stat.contains("big.bin") && !stat.contains("node_modules"), "{stat}");
        // The user's index and working tree are as they were.
        assert_eq!(git_in(path, &["diff", "--cached", "--stat"]), "");
        assert!(git_in(path, &["status", "--short"]).contains("?? known.txt"));
        assert!(std::fs::read_dir(path.join(".git")).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with("serge-code-index")));

        // Committing it all changes nothing to what the work is: the big file is still not part of it.
        git_in(path, &["add", "-A", "--", ".", ":(exclude)node_modules"]);
        git_in(path, &["commit", "-qm", "all"]);
        let (committed, _) = changes(path, &before).await;
        assert!(committed.contains("known.txt") && committed.contains("new.txt") && !committed.contains("big.bin"), "{committed}");

        // A big file written during the work is named, not copied.
        let later = snapshot(path).await.unwrap();
        std::fs::write(path.join("huge.bin"), vec![0u8; LARGE as usize + 1]).unwrap();
        let (stat, diff) = changes(path, &later).await;
        assert_eq!(stat, " huge.bin (new file)\n");
        assert!(diff.contains("[binary or unreadable]"));
    }

    #[tokio::test]
    async fn a_rewritten_history_is_told() {
        let dir = repo();
        let path = dir.path();
        let before = snapshot(path).await.unwrap();
        assert!(repository_state(&before).await.contains("Commits made during this work: none"));
        std::fs::write(path.join("README.md"), "other\n").unwrap();
        git_in(path, &["commit", "-qa", "--amend", "-m", "rewritten"]);
        let state = repository_state(&before).await;
        assert!(state.contains("HISTORY REWRITTEN") && state.contains("start"), "{state}");
    }

    #[tokio::test]
    async fn a_check_that_cannot_run_does_not_send_the_developer_in_circles() {
        let dir = repo();
        let plan = r#"{"tasks":[{"title":"Create the file","brief":"Write out.txt."}],"checks":["no-such-command-here --version"]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "write_file", r#"{"path":"out.txt","content":"x\n"}"#),
            say("Wrote out.txt."),
            call("r1", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            say("Done, but the check could not run."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Create out.txt")];
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done);
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 5, "one developer pass and one review, no fix round");
        let Message::Tool { content: report, .. } = requests[4].messages.last().unwrap() else { panic!("no report") };
        assert!(report.contains("Check COULD NOT RUN"));
    }

    #[tokio::test]
    async fn a_fix_that_changes_nothing_ends_the_rounds_and_is_not_reviewed_again() {
        let dir = repo();
        let plan = r#"{"tasks":[{"title":"Create the file","brief":"Write out.txt."}],"checks":["grep -q good out.txt"]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "write_file", r#"{"path":"out.txt","content":"bad\n"}"#),
            say("Wrote out.txt."),
            call("r1", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            say("I cannot make this check pass."),
            say("The check still fails."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Create out.txt")];
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done);
        let reviews = outcome.roles.iter().find(|r| r.role == "reviewer").unwrap().usage.requests;
        assert_eq!(reviews, 1);
        let requests = provider.requests.lock().unwrap();
        let Message::Tool { content: report, .. } = requests[5].messages.last().unwrap() else { panic!("no report") };
        assert!(report.contains("Check FAILED: $ grep -q good out.txt"));
    }

    #[tokio::test]
    async fn a_skill_named_by_the_lead_reaches_the_developer() {
        let dir = repo();
        let plan = r#"{"tasks":[{"title":"Commit","brief":"Commit the change.","skills":["commit"]}]}"#;
        let provider = Arc::new(Scripted::new(vec![call("l1", "delegate", plan), say("Nothing to commit."), say("Nothing was changed.")]));
        let mut chain = chain(dir.path(), provider.clone(), Access::Full);
        chain.tools.skills = Arc::new(skills::discover(dir.path(), dir.path(), dir.path()));
        let mut history = vec![Message::user("Commit")];
        run_chain(&chain, &mut history, &Recorder::default()).await;
        let requests = provider.requests.lock().unwrap();
        // The lead sees the list and may name a skill; the developer gets the instructions themselves.
        assert!(matches!(&requests[0].messages[0], Message::System { content } if content.contains("- commit:")));
        assert!(requests[0].tools.iter().any(|t| t.name == "delegate" && t.parameters.to_string().contains("fix-failing-tests")));
        assert!(matches!(&requests[1].messages[1], Message::User { content, .. } if content.contains("Skill \"commit\"") && content.contains("Do not push")));
    }

    #[tokio::test]
    async fn tasks_on_different_files_are_done_at_the_same_time() {
        let dir = repo();
        // Each developer waits a second: together they take one second, not two.
        let plan = r#"{"parallel":true,"tasks":[{"title":"A","brief":"wait","files":["a.txt"]},{"title":"B","brief":"wait","files":["b.txt"]}]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "run_command", r#"{"command":"sleep 1"}"#),
            call("d2", "run_command", r#"{"command":"sleep 1"}"#),
            say("Done A."),
            say("Done B."),
            say("Both done."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Do A and B")];
        let started = std::time::Instant::now();
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done);
        assert!(started.elapsed() < std::time::Duration::from_millis(1800), "took {:?}", started.elapsed());
        assert!(disjoint(&[Task { title: "a".into(), brief: "".into(), files: vec!["x".into()], model: None, effort: None, skills: vec![] }]));
        let same = |f: &str| Task { title: "t".into(), brief: "".into(), files: vec![f.into()], model: None, effort: None, skills: vec![] };
        assert!(!disjoint(&[same("x"), same("./x")]));
    }

    /// What happened on 2027-01-01: a task that built and committed ran at
    /// the same time as the task that wrote the code, because their files
    /// differed. The build held none of the code.
    #[tokio::test]
    async fn tasks_are_done_in_order_unless_the_lead_says_they_do_not_need_one_another() {
        let dir = repo();
        let plan = r#"{"tasks":[{"title":"Code","brief":"write it","files":["code.txt"]},{"title":"Build","brief":"build it","files":["build.txt"]}]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "run_command", r#"{"command":"sleep 0.5; echo written > code.txt"}"#),
            say("Code written."),
            call("d2", "run_command", r#"{"command":"cp code.txt build.txt"}"#),
            say("Built."),
            call("r1", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            say("Done."),
        ]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Write the code, then build it")];
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done);
        // The build was made from the code: the second task started after the first had finished.
        assert_eq!(std::fs::read_to_string(dir.path().join("build.txt")).unwrap(), "written\n");
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(&requests[3].messages[1], Message::User { content, .. } if content.contains("you do only number 2") && content.contains("The tasks before yours are finished")));
        assert!(requests[0].tools.iter().any(|t| t.name == "delegate" && t.parameters["properties"]["parallel"]["description"].as_str().unwrap().contains("Never true when a task builds")));
    }

    #[tokio::test]
    async fn the_lead_answers_a_question_alone() {
        let dir = repo();
        let provider = Arc::new(Scripted::new(vec![call("l1", "read_file", r#"{"path":"README.md"}"#), say("It says start.")]));
        let chain = chain(dir.path(), provider, Access::Full);
        let mut history = vec![Message::user("What does the README say?")];
        let sink = Recorder::default();
        let outcome = run_chain(&chain, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Done);
        assert_eq!(outcome.roles.len(), 1);
        assert!(!sink.events.lock().unwrap().iter().any(|e| matches!(e, EventKind::Stage { .. })));
    }

    #[tokio::test]
    async fn plan_mode_gives_the_lead_no_way_to_delegate() {
        let dir = repo();
        let provider = Arc::new(Scripted::new(vec![say("Plan: change README.md.")]));
        let chain = chain(dir.path(), provider.clone(), Access::Read);
        let mut history = vec![Message::user("Plan it")];
        run_chain(&chain, &mut history, &Recorder::default()).await;
        let requests = provider.requests.lock().unwrap();
        assert!(!requests[0].tools.iter().any(|t| t.name == "delegate"));
        assert!(matches!(&requests[0].messages[0], Message::System { content } if content.contains("plan mode")));
    }

    #[test]
    fn what_tools_leave_behind_is_not_shown_to_the_reviewer() {
        for path in ["tests/__pycache__/test_x.cpython-313.pyc", "node_modules/a/index.js", ".playwright-cli/page.yml", "x.pyc", ".serge-code/memory.md"] {
            assert!(is_artefact(path), "{path}");
        }
        for path in ["src/cache.py", "tests/test_engine.py", "docs/pycache.md"] {
            assert!(!is_artefact(path), "{path}");
        }
    }

    #[tokio::test]
    async fn a_task_without_a_title_is_still_done() {
        let dir = repo();
        let plan = r#"{"title":"Create the file","tasks":[{"brief":"Write out.txt."}]}"#;
        let provider = Arc::new(Scripted::new(vec![
            call("l1", "delegate", plan),
            call("d1", "write_file", r#"{"path":"out.txt","content":"x\n"}"#),
            say("Wrote it."),
            call("r1", "submit_review", r#"{"approved":true,"remarks":[]}"#),
            say("Done."),
        ]));
        let chain = chain(dir.path(), provider, Access::Full);
        let mut history = vec![Message::user("Create out.txt")];
        let sink = Recorder::default();
        let outcome = run_chain(&chain, &mut history, &sink).await;
        assert_eq!(outcome.reason, EndReason::Done);
        assert!(dir.path().join("out.txt").exists());
        assert!(sink.events.lock().unwrap().iter().any(|e| matches!(e, EventKind::Stage { title, .. } if title == "Create the file")));
    }

    #[tokio::test]
    async fn refused_calls_do_not_use_up_the_delegations() {
        let dir = repo();
        let bad = r#"{"tasks":"do it"}"#;
        let good = r#"{"tasks":[{"title":"T","brief":"Write out.txt."}]}"#;
        let mut answers: Vec<_> = (0..5).map(|i| call(&format!("b{i}"), "delegate", bad)).collect();
        answers.extend([call("l1", "delegate", good), say("Nothing to do."), say("Done.")]);
        let provider = Arc::new(Scripted::new(answers));
        let chain = chain(dir.path(), provider, Access::Full);
        let mut history = vec![Message::user("Do it")];
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done, "five refused calls, then one that works");
    }

    #[tokio::test]
    async fn an_unreadable_plan_goes_back_to_the_lead() {
        let dir = repo();
        let provider = Arc::new(Scripted::new(vec![call("l1", "delegate", r#"{"tasks":"do it"}"#), say("I could not delegate.")]));
        let chain = chain(dir.path(), provider.clone(), Access::Full);
        let mut history = vec![Message::user("Do it")];
        let outcome = run_chain(&chain, &mut history, &Recorder::default()).await;
        assert_eq!(outcome.reason, EndReason::Done);
        let requests = provider.requests.lock().unwrap();
        assert!(matches!(requests[1].messages.last().unwrap(), Message::Tool { content, .. } if content.starts_with("Error: the arguments of delegate")));
    }
}
