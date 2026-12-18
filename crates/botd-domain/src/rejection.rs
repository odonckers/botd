use std::fmt;

use serde::{Deserialize, Serialize};

use crate::capability::Capability;
use crate::id::{InboxId, ItemId, ProviderInstanceId, RequestId, TaskId, TurnId};
use crate::task::TaskPhase;
use crate::text::TextField;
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
    /// with the output the provider reported, or with the status that says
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
    /// No provider instance of this name is configured.
    ProviderNotConfigured {
        provider: ProviderInstanceId,
    },
    /// The thread's provider instance does not declare what the command
    /// needs.
    ProviderLacks {
        provider: ProviderInstanceId,
        capability: Capability,
    },
}

impl fmt::Display for Rejection {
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
            Self::ProviderNotConfigured { provider } => {
                write!(f, "provider instance `{}` is not configured", provider.0)
            }
            Self::ProviderLacks {
                provider,
                capability,
            } => {
                let provider = &provider.0;
                match capability {
                    Capability::Feature { feature } => {
                        write!(f, "provider instance `{provider}` lacks {feature:?}")
                    }
                    Capability::PermissionMode { mode } => write!(
                        f,
                        "provider instance `{provider}` does not enforce permission mode {mode:?}"
                    ),
                }
            }
        }
    }
}

impl std::error::Error for Rejection {}
