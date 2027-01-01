//! Messages exchanged between a screen (client) and the service, one JSON
//! document per line. Remote screens will carry the same messages inside an
//! encrypted channel.

pub use crate::progress::Tally;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub body: RequestBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RequestBody {
    Hello { client: String, version: String },
    Status,
    ListSessions,
    /// The skills a session started in `cwd` can use.
    ListSkills { cwd: PathBuf },
    NewSession {
        cwd: PathBuf,
        #[serde(default)]
        mode: Option<Mode>,
    },
    /// Replays the journal after `after_seq`, then follows the session live.
    Attach {
        session: String,
        #[serde(default)]
        after_seq: u64,
    },
    Detach { session: String },
    /// Adds a message to the session. `go`: start the work now (true), only
    /// queue it (false), or follow the configured behaviour (absent).
    Send {
        session: String,
        text: String,
        #[serde(default)]
        go: Option<bool>,
        /// Files joined to the message: images, documents, anything.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Upload>,
    },
    /// Answers a question the service put to the screens of a session:
    /// `allow` for an authorization, `text` for a question of the model.
    Answer {
        session: String,
        question: u64,
        #[serde(default)]
        allow: Option<bool>,
        #[serde(default)]
        text: Option<String>,
    },
    /// The changes of the session's folder against its last commit.
    Diff { session: String },
    /// Moves the session into a Git worktree of its own.
    Worktree { session: String },
    /// Takes screenshots of the project's pages now, for the follow-up site.
    Capture { session: String },
    /// Runs the tests of the project, as its `.serge-code/project.toml`
    /// lists them, without any model. When it lists none, a model is asked
    /// to find them, write them there and run them.
    Test { session: String },
    /// Starts a reporter: a model that reads the record of the last
    /// exchanges of the session and tells who did what, and what it cost.
    /// `exchanges`: how many of the last ones (1 when absent, 0 for all);
    /// `question`: what the user wants to understand in particular.
    Report {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchanges: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<String>,
    },
    ProviderList,
    /// Adds or replaces a provider, then lists its models: the test of the key.
    ProviderAdd {
        name: String,
        kind: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// A file joined to a message of the session, read back from the host:
    /// the `index`-th file (from 0) of the message `message`. `max_side` asks
    /// for an image no side of which is longer, for a thumbnail.
    Attachment {
        session: String,
        message: u64,
        #[serde(default)]
        index: u32,
        #[serde(default)]
        max_side: Option<u32>,
    },
    /// The connectors: MCP servers whose tools the model that talks to the
    /// user is offered, with their state and their tools.
    McpList,
    /// Adds a connector, or replaces the one of that name, and lists its
    /// tools. `token`: sent to the server as it is, for one that does not
    /// let sign in. `confirm`: "writes" (the default), "always" or "never".
    McpAdd {
        name: String,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm: Option<String>,
    },
    McpRemove { name: String },
    /// Changes how a connector is used: when the user is asked, whether it
    /// is in use, its token, and the tools never asked about (`trust`) or
    /// asked about again (`untrust`).
    McpSet {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trust: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        untrust: Option<String>,
    },
    /// Starts signing in to a connector: answers with the page to open in a
    /// browser. `redirect`: where the server sends the browser back, when it
    /// is not the configured address; what arrives there is handed to
    /// `mcp_finish`.
    McpSignIn {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redirect: Option<String>,
    },
    /// Ends a sign-in: `callback` is the address the browser was sent back
    /// to, whole or only its parameters.
    McpFinish { callback: String },
    /// Forgets the tokens signing in left.
    McpSignOut { name: String },
    /// Lists the tools of a connector again.
    McpRefresh { name: String },
    /// Replaces the key of a provider; its models and the roles stay as they are.
    ProviderKey { name: String, key: String },
    ProviderRemove { name: String },
    /// The models a provider offers, with what the catalogue knows of them.
    ProviderModels { name: String },
    /// The models of a provider kept for the roles.
    ModelsSet { provider: String, models: Vec<String> },
    /// The model and effort of each role. With a session: what that session
    /// uses, and for each role the level that decides: session, project or general.
    RoleList {
        #[serde(default)]
        session: Option<String>,
    },
    /// Changes the model or the effort of a role. `scope`: "session" (the
    /// default when a session is given), "project" (recorded in the
    /// project's file) or "global" (the default without a session).
    RoleSet {
        role: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        /// For the developer, whose effort the lead picks task by task: how
        /// `effort` is meant. "only" (the default), "at_most", "at_least", or
        /// "auto" (any effort of the model; `effort` is then left out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort_mode: Option<String>,
        #[serde(default)]
        session: Option<String>,
        #[serde(default)]
        scope: Option<String>,
    },
    /// Starts the work on the queued messages.
    Go { session: String },
    Unqueue { session: String, message: u64 },
    Stop { session: String },
    SetMode { session: String, mode: Mode },
    /// Moves a session to another authorized folder: it keeps its
    /// conversation and works there from its next turn.
    SetFolder { session: String, cwd: PathBuf },
    RemoveSession { session: String },
    AuthorizeFolder { path: PathBuf },
    /// The Git repositories found under the authorized folders.
    ListProjects,
    /// Where the follow-up site listens and the address it is published at
    /// (`""` forgets it). Local screens only. Without a field: its state.
    SiteSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        public_url: Option<String>,
    },
    /// What happened in the sessions while nobody looked: the notifications
    /// after number `after` (all those kept when absent). `follow`: true sends
    /// the next ones to this screen as they come, false stops that.
    Notifications {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<bool>,
    },
    /// The watches of every session: what each waits for, and its next look.
    WatchList,
    /// Gives up a watch of a session.
    WatchCancel { session: String, watch: u64 },
    RemoteStatus,
    /// Opens the remote port. Local screens only, like the three below.
    /// `bind` and `port` move it; `address` records the address devices are
    /// told to use when it is not the listening one (a tunnel, a proxy), and
    /// an empty string forgets it. All three are kept in the configuration.
    RemoteOpen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        address: Option<String>,
    },
    RemoteClose,
    /// Issues a pairing token for one new device.
    RemotePair {
        #[serde(default)]
        name: Option<String>,
    },
    /// Forgets a device, by name or fingerprint, and drops its connections.
    RemoteRevoke { device: String },
    Shutdown,
}

/// A file sent with a message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upload {
    pub name: String,
    /// Guessed from the name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// The content, in base64.
    pub data: String,
}

/// A file joined to a queued message, as the journal records it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Joined {
    pub name: String,
    pub media_type: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Reply {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        data: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A journaled event of a session.
    Event {
        session: String,
        #[serde(flatten)]
        event: Event,
    },
    /// Text being written by a model. Not journaled: the full text follows as an event.
    Delta { session: String, text: String },
    /// How far a running command is, by the count of tests it prints. Not
    /// journaled: the result of the command follows as an event.
    Progress {
        session: String,
        command: String,
        tests: Tally,
        /// Seconds since the command started.
        seconds: u64,
    },
    /// Something happened in a session, whether this screen follows it or not.
    /// Sent to the screens that asked for it with `notifications`.
    Notification {
        #[serde(flatten)]
        notification: Notification,
    },
}

/// What a session has to tell somebody who was not looking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Notification {
    /// Numbered from 1, in order, for the whole service.
    pub number: u64,
    /// Unix time in milliseconds.
    pub time: u64,
    pub session: String,
    /// The title of the session when it happened.
    pub title: String,
    /// "done": a turn ended and the answer is there. "failed": it ended on
    /// an error or on its limit of steps. "asking": a question waits for the user.
    pub what: String,
    /// The answer, the error or the question, cut short.
    pub text: String,
}

/// A wake-up a session armed for itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Watch {
    pub number: u64,
    /// What is awaited and what is to be done then, in the model's words.
    pub reason: String,
    /// The command that tells when it is time; none for a plain delay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Seconds between two looks, as the model asked.
    pub every: u64,
    /// When the wait began, Unix time in milliseconds: a wait taken up again
    /// after a wake-up keeps its beginning.
    pub since: u64,
    /// The next look, Unix time in milliseconds.
    pub due: u64,
    /// Looks made so far.
    #[serde(default)]
    pub looks: u64,
    /// What the last look showed, in one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub seq: u64,
    /// Unix time in milliseconds.
    pub time: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// Where the work of a member of the team stands. Every field is there only
/// when it means something: a screen shows what it is given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Which delegation of the lead's plan, from 1, and of how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// Which task of the delegation, from 1, and of how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<u32>,
    /// For a reviewer: which reading of this work, from 1. For a developer
    /// sent back to it: which correction, from 1. `rounds`: how many
    /// readings there can be at most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    SessionCreated { cwd: PathBuf, title: String },
    TitleChanged { title: String },
    /// A user message waiting for the work to start.
    Queued {
        id: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Joined>,
    },
    /// A message the user sent while the work was running: it did not wait
    /// for the end of the turn, it went to the model at once.
    Interjected { id: u64, text: String },
    /// A question put to every screen of the session; the first answer wins
    /// and the work waits for it. With `path`, it asks to authorize writing in
    /// that folder and is answered by `allow`. Without, it is a question of
    /// the model, answered by `text`; `options` are suggested answers.
    Question {
        id: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
    },
    Answered {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// The conversation grew too long and was replaced by its summary.
    Compacted { tokens: u64 },
    /// The session now works in another folder (a worktree).
    FolderChanged { cwd: PathBuf },
    /// Before/after screenshots are ready on the follow-up site, at this path.
    Captures {
        path: String,
        pages: usize,
        /// The version of the session these screenshots are: 0 is the project as it was found.
        #[serde(default)]
        version: u32,
    },
    Unqueued { id: u64 },
    TurnStarted { messages: Vec<u64>, model: String, mode: Mode },
    AssistantText { text: String },
    /// `role`: the member of the team that calls, absent for the lead or the single model.
    ToolCall {
        call_id: String,
        name: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
    },
    ToolResult {
        call_id: String,
        ok: bool,
        summary: String,
        /// The count of tests the command printed, when it printed one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests: Option<Tally>,
    },
    /// A member of the team starts working: "lead", "developer", "reviewer".
    Stage {
        role: String,
        title: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// Where this work stands in the whole: see [`Place`].
        #[serde(default, flatten)]
        at: Place,
    },
    /// The lead hands the work out: what it asks of each developer, word
    /// for word, the checks it wants run and what must be true at the end.
    Delegated {
        tasks: Vec<Brief>,
        /// The delegations the lead foresees for the whole request, this one
        /// included, when it said so; and which of them this one is, from 1.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        steps: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        criteria: Vec<String>,
    },
    /// The files a delegation changed, as `git diff --stat` lists them.
    Changes { stat: String },
    /// What the reporter wrote about the last `exchanges` exchanges: for the
    /// user, complete, and no part of the conversation with the models.
    Report { text: String, model: String, exchanges: u32 },
    /// Text written by a member of the team other than the lead: detail, not conversation.
    AgentText { role: String, text: String },
    /// `remarks` must be fixed before the work is handed over; `suggestions`
    /// would only make it better, and nobody is sent to act on them.
    Review {
        approved: bool,
        remarks: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        suggestions: Vec<String>,
    },
    /// A command of the project run to check the work.
    Check {
        command: String,
        ok: bool,
        summary: String,
        /// The count of tests the command printed, when it printed one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests: Option<Tally>,
    },
    /// The session armed a wake-up: it will take its work up again by itself.
    Watching { watch: Watch },
    /// A watch is over without having woken the session: the user gave it up.
    Unwatched { number: u64 },
    /// A watch woke the session: a turn starts without a message of the user.
    /// `output`: what the command that told so printed.
    Woke {
        number: u64,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    /// What one request to a model cost, told as the turn runs. The sum since
    /// `turn_started` is the cost so far; `turn_ended` gives the final account.
    Spent {
        role: String,
        /// "provider/model".
        model: String,
        usage: Usage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
    },
    TurnEnded {
        reason: EndReason,
        usage: Usage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        by_role: Vec<RoleUsage>,
    },
    ModeChanged { mode: Mode },
    Notice { text: String },
    Error { message: String },
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Reads, edits and runs commands inside the authorized folders without asking.
    #[default]
    Auto,
    /// Reads and proposes a plan; writes nothing and runs nothing.
    Plan,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Done,
    Stopped,
    Error,
    StepLimit,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    /// Part of `input_tokens` read from the provider's cache.
    #[serde(default)]
    pub cached_tokens: u64,
    /// Part of `input_tokens` written to the cache, where that is billed apart.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub requests: u64,
    /// What the provider itself said it charged, in billionths of a dollar,
    /// where it says so (OpenRouter): it then counts instead of the price list.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub billed_nanos: u64,
}

/// One task of a delegation, as the lead wrote it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Brief {
    pub title: String,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// "provider/model" of the developer that got it.
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}

/// What one role spent in a turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoleUsage {
    pub role: String,
    /// "provider/model".
    pub model: String,
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Usage {
    pub fn add(&mut self, other: &Usage) {
        self.input_tokens += other.input_tokens;
        self.billed_nanos += other.billed_nanos;
        self.cached_tokens += other.cached_tokens;
        self.cache_write_tokens += other.cache_write_tokens;
        self.output_tokens += other.output_tokens;
        self.requests += other.requests;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub cwd: PathBuf,
    pub mode: Mode,
    pub working: bool,
    /// A question is waiting for an answer from the user.
    #[serde(default)]
    pub asking: bool,
    pub queued: usize,
    /// Watches armed: the session will take its work up again by itself.
    #[serde(default)]
    pub watching: usize,
    pub last_seq: u64,
    pub updated: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_is_one_flat_object() {
        let request = Request {
            id: 3,
            body: RequestBody::Send { session: "ab".into(), text: "hi".into(), go: Some(false), attachments: vec![] },
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["op"], "send");
        assert_eq!(json["id"], 3);
        let back: Request = serde_json::from_value(json).unwrap();
        assert!(matches!(back.body, RequestBody::Send { go: Some(false), .. }));
    }

    /// The request number and the fields of a request share one JSON object:
    /// no request may have a field called "id".
    #[test]
    fn no_request_field_hides_the_request_number() {
        let request = Request { id: 9, body: RequestBody::Unqueue { session: "ab".into(), message: 3 } };
        let back: Request = serde_json::from_str(&serde_json::to_string(&request).unwrap()).unwrap();
        assert_eq!(back.id, 9);
        assert!(matches!(back.body, RequestBody::Unqueue { message: 3, .. }));
    }

    #[test]
    fn event_message_round_trips() {
        let message = ServerMessage::Event {
            session: "ab".into(),
            event: Event { seq: 7, time: 1, kind: EventKind::Queued { id: 2, text: "x".into(), attachments: vec![] } },
        };
        let line = serde_json::to_string(&message).unwrap();
        let back: ServerMessage = serde_json::from_str(&line).unwrap();
        match back {
            ServerMessage::Event { session, event } => {
                assert_eq!(session, "ab");
                assert_eq!(event.seq, 7);
                assert_eq!(event.kind, EventKind::Queued { id: 2, text: "x".into(), attachments: vec![] });
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
