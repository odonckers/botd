//! Thread settings and transcript vocabulary shared by adapters, the engine and clients.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::GatedTool;
use crate::id::{
    BotId, ContentHash, DecisionId, InboxId, ItemId, ModelId, ProfileId, ProjectId, TaskId,
    ThreadId, TurnId,
};

/// How much a harness may do without asking the user.
///
/// A harness that lacks a mode declares so in its capabilities. The engine
/// never emulates a mode by answering requests itself.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Every edit and command needs approval.
    ApprovalRequired,
    /// File edits are accepted, commands still need approval.
    AutoAcceptEdits,
    /// The harness's own automatic mode decides what to ask.
    Auto,
    /// Nothing is asked.
    FullAccess,
}

impl PermissionMode {
    /// The name the wire and the config give the mode.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ApprovalRequired => "approval_required",
            Self::AutoAcceptEdits => "auto_accept_edits",
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }
}

impl std::fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Transient evidence, never a permission or an event in the thread log.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TurnObservation {
    pub offered: Result<BTreeSet<ToolKind>, ObservationGap>,
    pub enforcement: Result<BTreeSet<(ToolKind, ToolDecision)>, ObservationGap>,
    pub provider: Result<BTreeSet<ProviderFeature>, ObservationGap>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ObservationGap {
    Unsupported,
    Unobserved,
    HandshakeFailed,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ToolDecision {
    Asked,
    Allowed,
    Refused,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProviderFeature {
    ToolCall,
    Streaming,
    Usage,
}

/// A kind of tool an agent may use, in botd's own terms. Each harness
/// adapter maps a set of kinds to its CLI's own controls.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Searching the web and fetching pages.
    Web,
    /// Reading files.
    Read,
    /// Changing files.
    Edit,
    /// Running commands.
    Shell,
}

impl ToolKind {
    pub const ALL: [Self; 4] = [Self::Web, Self::Read, Self::Edit, Self::Shell];
}

/// The kinds of tool a thread's agent may use. A thread that names none
/// may use every kind, as every thread could before kinds existed.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Tools(BTreeSet<ToolKind>);

impl Tools {
    pub fn all() -> Self {
        ToolKind::ALL.into_iter().collect()
    }

    pub fn is_all(&self) -> bool {
        self.0.len() == ToolKind::ALL.len()
    }

    pub fn contains(&self, kind: ToolKind) -> bool {
        self.0.contains(&kind)
    }

    #[must_use]
    pub fn with(mut self, kind: ToolKind) -> Self {
        self.0.insert(kind);
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = ToolKind> + '_ {
        self.0.iter().copied()
    }
}

impl Default for Tools {
    fn default() -> Self {
        Self::all()
    }
}

impl FromIterator<ToolKind> for Tools {
    fn from_iter<I: IntoIterator<Item = ToolKind>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// What started a thread, so it can be found again by how it began.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThreadOrigin {
    /// A session started from the TUI or with `botd new`.
    #[default]
    Session,
    /// A quick question asked with `botd ask`.
    Ask,
}

/// Where an item in a thread's inbox came from.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InboxSource {
    /// A task the bot was handed and has not yet read.
    Task { task: TaskId },
    /// A worker thread's turn ended, and this is what it came to.
    WorkerResult { task: TaskId, thread: ThreadId },
    /// Another thread of the same bot sent a message.
    Message { from: ThreadId },
    /// Another bot sent a message.
    BotMessage { from: BotId },
    /// Another bot took a question, a blocker or a result to its manager,
    /// which is this one.
    Escalation { from: BotId },
    /// A task this bot handed to another bot ended.
    HandedOff { handed: TaskId },
    /// A task that others of the bot's tasks come after ended: they may
    /// start or finish now, or wait on a task that will never be done.
    TaskOrder { task: TaskId },
    /// A thought the person handed to the bot, which the bot is to file.
    /// `capture` names it on the bot's stream.
    Capture { capture: InboxId },
    /// The person's answer to a decision this thread raised.
    Answer { decision: DecisionId },
    /// The bot's standing thread was replaced while it had work open.
    Restart,
}

impl InboxSource {
    /// The task the item is about, if it is about one. An item about a task
    /// that has ended is not worth a turn.
    pub const fn task(&self) -> Option<TaskId> {
        match self {
            Self::Task { task } | Self::WorkerResult { task, .. } => Some(*task),
            Self::Message { .. }
            | Self::BotMessage { .. }
            | Self::Escalation { .. }
            | Self::HandedOff { .. }
            | Self::TaskOrder { .. }
            | Self::Restart
            | Self::Capture { .. }
            | Self::Answer { .. } => None,
        }
    }
}

/// Where a submitted task's work happens, as a client names it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectSelector {
    /// The title of a project the server knows. The oldest such project
    /// when several share it.
    Name { name: String },
    /// An absolute path to a directory on the server's machine. It names
    /// the project whose root it is, and the server opens one when there
    /// is none.
    Path { path: String },
}

/// What a thread is for: a session of its own, or part of a bot.
///
/// Fixed when the thread is created. A thread of a bot is not a session:
/// listings of sessions leave it out, and its turns carry what the bot's
/// declaration adds to them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadRole {
    /// One agent on one project, with no bot or task.
    #[default]
    Session,
    /// The bot's one standing thread, where the person talks to it.
    Standing { bot: BotId },
    /// A thread the bot started for one of its tasks, as the child of
    /// `parent`. It has no soul and no memory: it takes its instructions
    /// from its prompt.
    Worker {
        bot: BotId,
        task: TaskId,
        parent: ThreadId,
    },
    /// A role a newer botd wrote, which this one does not know. It is
    /// listed as no session and acted on as no bot's thread.
    #[serde(other)]
    Unknown,
}

impl ThreadRole {
    pub const fn is_session(&self) -> bool {
        matches!(self, Self::Session)
    }

    /// The bot the thread belongs to, if any: its standing thread or one
    /// of its workers.
    pub const fn bot(&self) -> Option<BotId> {
        match self {
            Self::Session | Self::Unknown => None,
            Self::Standing { bot } | Self::Worker { bot, .. } => Some(*bot),
        }
    }

    /// The bot whose standing thread this is. Only a standing thread is
    /// shaped by its bot and remembered in its memory.
    pub const fn standing_bot(&self) -> Option<BotId> {
        match self {
            Self::Standing { bot } => Some(*bot),
            Self::Session | Self::Worker { .. } | Self::Unknown => None,
        }
    }

    /// The task a worker thread serves.
    pub const fn task(&self) -> Option<TaskId> {
        match self {
            Self::Worker { task, .. } => Some(*task),
            Self::Session | Self::Standing { .. } | Self::Unknown => None,
        }
    }

    /// The thread that started this one, for a worker.
    pub const fn parent(&self) -> Option<ThreadId> {
        match self {
            Self::Worker { parent, .. } => Some(*parent),
            Self::Session | Self::Standing { .. } | Self::Unknown => None,
        }
    }
}

/// What a thread is made of: where it runs, which agent runs it, and how.
/// Fixed at creation, apart from the model and the permission mode, which
/// later commands change.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadSpec {
    pub project: ProjectId,
    pub title: String,
    pub profile: ProfileId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    /// The kinds of tool the agent may use. Fixed for the thread's life.
    /// Absent in events recorded before tool kinds existed, which allowed
    /// every kind.
    #[serde(default)]
    pub tools: Tools,
    #[serde(default)]
    pub origin: ThreadOrigin,
    /// The steps held for the person's yes in this thread on top of its
    /// bot's: what the preset the thread started from holds, and what the
    /// thread that started it held. Empty for a thread that started from no
    /// preset and no parent that held any, and for every thread recorded
    /// before presets held steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask_before: Vec<GatedTool>,
    /// The bot that opened the thread, for a plain session a bot's agent
    /// opened. Absent for a session a person opened, and for every thread
    /// recorded before bots opened sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<BotId>,
}

#[cfg(any(test, feature = "testing"))]
impl ThreadSpec {
    /// A spec for a test to override field by field with `..`: the fields a
    /// test names are the ones it cares about, and a field added later is
    /// given its test value here and in no test.
    pub fn for_test() -> Self {
        Self {
            project: ProjectId::from_u128(0),
            title: "test".to_owned(),
            profile: ProfileId("claude".to_owned()),
            model: ModelSelection {
                model: ModelId("opus".to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::ApprovalRequired,
            tools: Tools::all(),
            origin: ThreadOrigin::Session,
            ask_before: Vec::new(),
            opened_by: None,
        }
    }
}

/// What the memory server offered a bot for one turn, which the turn's
/// `Remember` call reports back so the server can tell which items the reply
/// used.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Priming {
    /// The memory server's id for the decision to prime.
    pub decision_id: String,
    /// The refs of the items the priming offered, in the order offered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
}

/// A model and its per-model options, such as reasoning effort.
///
/// Options are an open list of the descriptors the harness advertises, so a
/// new harness option needs no new field.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelSelection {
    pub model: ModelId,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

/// A user-attached file, stored by content hash beside the database.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Attachment {
    pub hash: ContentHash,
    pub name: String,
    pub media_type: String,
}

/// A message the user sent, which queues a turn.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UserMessage {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

/// What a transcript item says or did.
///
/// User messages enter only through a client's `SendMessage`, so the engine,
/// which records [`HarnessContent`], cannot write one.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ItemContent {
    UserMessage(UserMessage),
    Harness(HarnessContent),
}

/// What a harness reports a transcript item says or asks for, as known when
/// the item opens. Stored once, when the item is recorded.
///
/// What only the end of an item reveals, such as a command's output, is an
/// [`ItemResult`] stored when the item ends.
///
/// It has no user-message kind, so the engine cannot record one:
///
/// ```compile_fail
/// let _ = botd_domain::HarnessContent::UserMessage(botd_domain::UserMessage {
///     text: "forged".to_owned(),
///     attachments: vec![],
/// });
/// ```
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HarnessContent {
    AssistantMessage {
        text: String,
    },
    Reasoning {
        text: String,
    },
    /// A shell command the agent ran. It ends with [`ItemResult::Command`].
    Command {
        command: String,
    },
    /// Files the agent changed, named when the change opens. The diff lives in
    /// the turn's checkpoints, so the item ends with no result.
    FileChange {
        files: Vec<FileChange>,
    },
    /// Any other tool call, including MCP tools, with the harness's own
    /// input. It ends with [`ItemResult::Tool`].
    Tool {
        name: String,
        input: serde_json::Value,
    },
    Plan {
        text: String,
    },
}

impl HarnessContent {
    /// Whether two contents are the same kind of item.
    pub(crate) fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// What an item produced, known only when it closes. Stored with the close,
/// so the item's input is never stored twice.
///
/// How a failure looks depends on the kind. A tool says so itself: Claude's
/// `tool_result` carries `is_error`, an MCP result `isError`, and a Codex MCP
/// call that failed carries an `error` in place of its result; each maps to
/// [`Tool`](Self::Tool) with `is_error` set and the harness's error body as
/// `output`. A command has no such flag: its exit code says how it ended, and
/// a killed command has none. The item's [`ClosedStatus`] is the harness's
/// own verdict, so a command that exited non-zero is `failed` when the
/// harness says so.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemResult {
    /// The settled output of a [`HarnessContent::Command`]. Live output is
    /// streamed, not stored.
    Command {
        output: String,
        /// `None` when the harness reports no exit code, as when the command
        /// was killed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
    /// The harness's own output of a [`HarnessContent::Tool`], passed
    /// through unchanged.
    Tool {
        output: serde_json::Value,
        /// The harness reported `output` as the tool's error, not its result.
        is_error: bool,
    },
}

impl ItemResult {
    /// Whether this result belongs to an item with this content.
    pub(crate) const fn fits(&self, content: &HarnessContent) -> bool {
        matches!(
            (self, content),
            (Self::Command { .. }, HarnessContent::Command { .. })
                | (Self::Tool { .. }, HarnessContent::Tool { .. })
        )
    }
}

/// How an item ended and what it produced. An item recorded already over
/// carries it in [`ItemRecorded`](crate::ThreadEvent::ItemRecorded); one
/// recorded in progress gets it from
/// [`ItemClosed`](crate::ThreadEvent::ItemClosed).
///
/// A command or tool that completed always has a result, so its output
/// cannot be dropped by omission. One that failed or was interrupted may
/// have none, which says the harness reported no output: it was declined,
/// never ran, or its turn ended first. Other kinds never have a result.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ItemOutcome {
    pub status: ClosedStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ItemResult>,
}

impl ItemOutcome {
    /// Whether an item with this content can end this way: the result fits
    /// its kind, and a completed command or tool has one.
    pub(crate) fn fits(&self, content: &HarnessContent) -> bool {
        match &self.result {
            Some(result) => result.fits(content),
            None => {
                self.status != ClosedStatus::Completed
                    || !matches!(
                        content,
                        HarnessContent::Command { .. } | HarnessContent::Tool { .. }
                    )
            }
        }
    }
}

/// One file touched by a file-change item.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FileChange {
    pub path: String,
    pub change: FileChangeKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Add,
    Modify,
    Delete,
}

/// Where an item is in its own life. Only tool-like items spend time in progress.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    InProgress,
    Completed,
    Failed,
    /// Ended because its turn ended first. A prompt is interrupted when its
    /// turn is cancelled before the harness saw it.
    Interrupted,
}

impl ItemStatus {
    pub const fn is_open(self) -> bool {
        matches!(self, Self::InProgress)
    }
}

/// How an item ended. Serialized like the matching [`ItemStatus`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ClosedStatus {
    Completed,
    Failed,
    /// Ended because its turn ended first.
    Interrupted,
}

impl From<ClosedStatus> for ItemStatus {
    fn from(status: ClosedStatus) -> Self {
        match status {
            ClosedStatus::Completed => Self::Completed,
            ClosedStatus::Failed => Self::Failed,
            ClosedStatus::Interrupted => Self::Interrupted,
        }
    }
}

/// What a harness approval or question asks.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestDetails {
    /// The harness wants permission. `options` are the harness's own answers,
    /// passed through unchanged.
    Approval {
        action: ApprovalAction,
        summary: String,
        options: Vec<RequestOption>,
    },
    /// The harness asks the user one or more questions.
    Question { questions: Vec<Question> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalAction {
    Command,
    FileChange,
    FileRead,
    Tool,
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RequestOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Question {
    pub id: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<RequestOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub free_text: bool,
}

/// A client's answer to a request.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestAnswer {
    /// Picks one of an approval's options.
    Choose { option: String },
    /// Answers every question of a question request, keyed by question id.
    Answers {
        answers: BTreeMap<String, QuestionAnswer>,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct QuestionAnswer {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl RequestDetails {
    /// Whether `answer` is a well-formed answer to this request.
    pub fn accepts(&self, answer: &RequestAnswer) -> bool {
        match (self, answer) {
            (Self::Approval { options, .. }, RequestAnswer::Choose { option }) => {
                options.iter().any(|o| &o.id == option)
            }
            (Self::Question { questions }, RequestAnswer::Answers { answers }) => {
                answers.len() == questions.len()
                    && questions
                        .iter()
                        .all(|q| answers.get(&q.id).is_some_and(|a| question_accepts(q, a)))
            }
            _ => false,
        }
    }
}

fn question_accepts(question: &Question, answer: &QuestionAnswer) -> bool {
    let known = answer
        .selected
        .iter()
        .all(|s| question.options.iter().any(|o| &o.id == s));
    let count_ok = question.multi_select || answer.selected.len() <= 1;
    let text_ok = answer.text.is_none() || question.free_text;
    let answered = !answer.selected.is_empty() || answer.text.is_some();
    known && count_ok && text_ok && answered
}

/// How a request stopped being open.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestResolution {
    Answered {
        answer: RequestAnswer,
    },
    /// The harness took the request back.
    Withdrawn,
    /// The turn ended while the request was open.
    Expired,
}

/// How a turn ended, as the harness reported it or as recovery decided.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed { message: String },
}

/// The turn-end checkpoint, recorded when the turn settles.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnCheckpoint {
    /// A commit under `refs/botd/checkpoints/`.
    Captured { commit: String },
    /// Capture was attempted and failed. The turn settles anyway.
    Failed { reason: String },
    /// No capture was attempted, as after a restart.
    NotCaptured,
}

/// Token counts for a turn, as a running total over every model call the
/// turn made.
///
/// Each report replaces the previous one, so an adapter whose harness
/// reports per-call counts or a thread-wide total turns them into the turn's
/// total before reporting.
///
/// The cache counts are parts of `input_tokens`, never added to it. Mapping:
///
/// - Claude Code reports `input_tokens`, `cache_read_input_tokens` and
///   `cache_creation_input_tokens` as disjoint counts. `input_tokens` here is
///   their sum, `cache_read_tokens` is `cache_read_input_tokens` and
///   `cache_write_tokens` is `cache_creation_input_tokens`.
/// - Codex reports `inputTokens` with `cachedInputTokens` and
///   `cacheWriteInputTokens` already inside it. They map one to one; a missing
///   `cacheWriteInputTokens` is 0.
/// - Both harnesses count reasoning inside their output tokens, which map one
///   to one to `output_tokens`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Usage {
    /// Every input token the model read, cached or not.
    pub input_tokens: u64,
    /// The part of `input_tokens` read from the harness's prompt cache.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// The part of `input_tokens` written to the harness's prompt cache.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Every token the model generated, reasoning included.
    pub output_tokens: u64,
}

/// Streaming text or command output for a running turn.
///
/// Published to subscribers and never stored. The settled item in the log
/// replaces whatever was streamed. This type is deliberately not an
/// [`Event`](crate::Event), so it cannot be committed.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Delta {
    pub thread: ThreadId,
    pub turn: TurnId,
    pub item: ItemId,
    pub channel: DeltaChannel,
    pub text: String,
}

/// There is no channel for tool input still being composed: Codex sends a
/// command or tool call whole, so only Claude could fill one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeltaChannel {
    AssistantText,
    Reasoning,
    CommandOutput,
}
