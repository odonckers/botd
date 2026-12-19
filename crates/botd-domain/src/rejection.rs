use std::fmt;

use serde::{Deserialize, Serialize};

use crate::bot::Filed;
use crate::capability::Capability;
use crate::id::{DecisionId, InboxId, ItemId, ProfileId, RequestId, TaskId, TurnId};
use crate::task::TaskPhase;
use crate::text::TextField;
use crate::thread::DecisionEnd;
use crate::thread::TurnPhase;

/// Why `decide` refused a command. A rejected command writes no events.
///
/// The store keeps a rejection in the command's receipt, so a retry gets the
/// same answer. Its serialized form is therefore stored, and pinned like the
/// events are.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Rejection {
    /// The stream has not been created.
    NotCreated,
    /// The stream exists, or the id is taken by something with different content.
    AlreadyExists,
    /// The project was removed.
    Removed,
    TurnNotFound {
        turn: TurnId,
    },
    RequestNotFound {
        request: RequestId,
    },
    /// The command is not allowed while the turn is in this phase.
    WrongPhase {
        turn: TurnId,
        phase: TurnPhase,
    },
    /// Another turn of the thread has started and not settled.
    AnotherTurnUnsettled {
        turn: TurnId,
    },
    /// Queued turns start in order, and this one is not first.
    NotNextInQueue {
        turn: TurnId,
    },
    /// The request was already resolved differently.
    RequestNotOpen {
        request: RequestId,
    },
    /// The answer does not fit the request's options or questions.
    AnswerDoesNotFit {
        request: RequestId,
    },
    ItemNotFound {
        item: ItemId,
    },
    /// The item belongs to another turn, changes kind, has a result of
    /// another kind, or is already recorded or closed differently.
    ItemConflict {
        item: ItemId,
    },
    /// A completed command or tool must carry its result. Record or close it
    /// with the output the harness reported, or with the status that says
    /// why there is none.
    ResultMissing {
        item: ItemId,
    },
    /// An open item's input is final once recorded. Record an item only when
    /// its input is complete; input still streaming travels as deltas, if at
    /// all, and is never stored.
    ProgressNotStored {
        item: ItemId,
    },
    /// A message must have text or an attachment.
    EmptyMessage,
    /// The bot has no task with this id.
    NoSuchTask {
        task: TaskId,
    },
    /// The task finished or was cancelled, and takes no more changes.
    TaskNotOpen {
        task: TaskId,
        phase: TaskPhase,
    },
    /// A task is done only when every subtask under it is.
    OpenSubtasks {
        task: TaskId,
        open: Vec<TaskId>,
    },
    /// A task is done only when every task it handed to another bot is.
    HandedOffOpen {
        task: TaskId,
        open: Vec<TaskId>,
    },
    /// The task, or a task above it, comes after tasks that are not done.
    /// `waiting_on` lists them.
    TaskWaiting {
        task: TaskId,
        waiting_on: Vec<TaskId>,
    },
    /// The link would join a task to itself, its own ancestor or subtask, or
    /// close a loop of tasks that wait on each other.
    OrderLoop {
        task: TaskId,
        after: TaskId,
    },
    /// The task already comes after as many tasks as it may.
    TooManyLinks {
        task: TaskId,
        limit: usize,
    },
    /// A text that is shown on one line holds a control character, such as a
    /// line break.
    ControlCharacter {
        field: TextField,
    },
    /// A text is longer than its field allows.
    TooLong {
        field: TextField,
        limit: usize,
    },
    /// The task already has as many worker threads as it may.
    TooManyWorkers {
        task: TaskId,
        limit: usize,
    },
    /// The worker would be further below the bot's standing thread than a
    /// worker may be.
    WorkersTooDeep {
        limit: usize,
    },
    /// The bot has no standing thread yet to read a task.
    NoStandingThread,
    InboxItemNotFound {
        item: InboxId,
    },
    /// A turn carries the item or delivered it.
    InboxItemNotPending {
        item: InboxId,
    },
    /// Inbox items are delivered in order, and this one is not first.
    NotNextInInbox {
        item: InboxId,
    },
    /// The thread has no decision with this id.
    NoSuchDecision {
        decision: DecisionId,
    },
    /// The decision was answered or withdrawn, and `ended` says which.
    DecisionNotOpen {
        decision: DecisionId,
        ended: DecisionEnd,
    },
    /// An attention item has no answer, and an agent cannot take it back:
    /// botd clears it when its cause is gone.
    DecisionNotAnswerable {
        decision: DecisionId,
    },
    /// The choice is not one of the decision's options.
    OptionNotOffered {
        decision: DecisionId,
        option: String,
    },
    /// A decision offers only so many options.
    TooManyOptions {
        limit: usize,
    },
    /// A thread may have only so many decisions open at once.
    TooManyDecisions {
        limit: usize,
    },
    /// The bot has no capture with this id.
    NoSuchCapture {
        capture: InboxId,
    },
    /// The capture was filed, and `filed` says where it went.
    CaptureFiled {
        capture: InboxId,
        filed: Filed,
    },
    /// No profile of this name is configured. Receipts written before
    /// harnesses were named say `provider_not_configured` and `provider`.
    #[serde(alias = "provider_not_configured")]
    ProfileNotConfigured {
        #[serde(alias = "provider")]
        profile: ProfileId,
    },
    /// The thread's harness does not declare what the command needs.
    /// Receipts written before harnesses were named say `provider_lacks`
    /// and `provider`.
    #[serde(alias = "provider_lacks")]
    HarnessLacks {
        #[serde(alias = "provider")]
        profile: ProfileId,
        capability: Capability,
    },
}

impl fmt::Display for Rejection {
    #[expect(clippy::too_many_lines, reason = "one message per rejection")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCreated => f.write_str("does not exist"),
            Self::AlreadyExists => f.write_str("already exists with different content"),
            Self::Removed => f.write_str("was removed"),
            Self::TurnNotFound { turn } => write!(f, "turn {turn} not found"),
            Self::RequestNotFound { request } => write!(f, "request {request} not found"),
            Self::WrongPhase { turn, phase } => write!(f, "turn {turn} is {phase:?}"),
            Self::AnotherTurnUnsettled { turn } => write!(f, "turn {turn} has not settled"),
            Self::NotNextInQueue { turn } => write!(f, "turn {turn} is not next in the queue"),
            Self::RequestNotOpen { request } => write!(f, "request {request} is no longer open"),
            Self::AnswerDoesNotFit { request } => {
                write!(f, "answer does not fit request {request}")
            }
            Self::ItemNotFound { item } => write!(f, "item {item} not found"),
            Self::ItemConflict { item } => {
                write!(f, "item {item} conflicts with its recorded state")
            }
            Self::ResultMissing { item } => {
                write!(f, "item {item} completed without its result")
            }
            Self::ProgressNotStored { item } => {
                write!(f, "item {item} is still open; its progress is not stored")
            }
            Self::EmptyMessage => f.write_str("message is empty"),
            Self::NoSuchTask { task } => write!(f, "task {task} not found"),
            Self::TaskNotOpen { task, phase } => write!(f, "task {task} is {phase}"),
            Self::OpenSubtasks { task, open } => {
                write!(f, "task {task} still has open subtasks:")?;
                open.iter().try_for_each(|sub| write!(f, " {sub}"))
            }
            Self::HandedOffOpen { task, open } => {
                write!(f, "task {task} still waits for tasks it handed off:")?;
                open.iter().try_for_each(|handed| write!(f, " {handed}"))
            }
            Self::TaskWaiting { task, waiting_on } => {
                write!(f, "task {task} waits on tasks that are not done:")?;
                waiting_on
                    .iter()
                    .try_for_each(|other| write!(f, " {other}"))
            }
            Self::OrderLoop { task, after } => write!(
                f,
                "task {task} cannot come after task {after}: that would make a loop, or join a \
                 task to its own ancestor or subtask"
            ),
            Self::TooManyLinks { task, limit } => write!(
                f,
                "task {task} already comes after {limit} tasks, the most it may"
            ),
            Self::ControlCharacter { field } => {
                write!(f, "the {} holds a control character", field.name())
            }
            Self::TooLong { field, limit } => {
                write!(f, "the {} is longer than {limit} characters", field.name())
            }
            Self::TooManyWorkers { task, limit } => {
                write!(
                    f,
                    "task {task} already has {limit} worker threads, the most it may have"
                )
            }
            Self::WorkersTooDeep { limit } => write!(
                f,
                "a worker may be at most {limit} levels below the bot's standing thread"
            ),
            Self::NoStandingThread => f.write_str("the bot has no standing thread yet"),
            Self::InboxItemNotFound { item } => write!(f, "inbox item {item} not found"),
            Self::InboxItemNotPending { item } => {
                write!(f, "inbox item {item} is already in a turn or delivered")
            }
            Self::NotNextInInbox { item } => {
                write!(f, "inbox item {item} is not next in the inbox")
            }
            Self::NoSuchDecision { decision } => write!(f, "decision {decision} not found"),
            Self::DecisionNotOpen { decision, ended } => {
                write!(f, "decision {decision} was already {ended}")
            }
            Self::DecisionNotAnswerable { decision } => write!(
                f,
                "decision {decision} is an attention item: it has no answer, and botd clears it \
                 when its cause is gone"
            ),
            Self::OptionNotOffered { decision, option } => {
                write!(f, "`{option}` is not one of decision {decision}'s options")
            }
            Self::TooManyOptions { limit } => {
                write!(f, "a decision offers at most {limit} options")
            }
            Self::TooManyDecisions { limit } => write!(
                f,
                "the thread already has {limit} decisions open, the most it may have"
            ),
            Self::NoSuchCapture { capture } => write!(f, "capture {capture} not found"),
            Self::CaptureFiled { capture, filed } => {
                write!(f, "capture {capture} was already filed {filed}")
            }
            Self::ProfileNotConfigured { profile } => {
                write!(f, "profile `{}` is not configured", profile.0)
            }
            Self::HarnessLacks {
                profile,
                capability,
            } => {
                let profile = &profile.0;
                match capability {
                    Capability::Feature { feature } => {
                        write!(f, "profile `{profile}` lacks {feature:?}")
                    }
                    Capability::PermissionMode { mode } => write!(
                        f,
                        "profile `{profile}` does not enforce permission mode {mode:?}"
                    ),
                }
            }
        }
    }
}

impl std::error::Error for Rejection {}
