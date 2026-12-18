use std::fmt;

use crate::id::{DecisionId, InboxId, ItemId, RequestId, TaskId, ThreadId, TurnId};
use crate::thread::TurnPhase;

/// Why `apply` left an event out of the state.
///
/// The stream version still advances, because the event holds its place in
/// the log, but nothing else changes. `decide` never produces such an event
/// against the state it read, so a writer must not commit a batch its own
/// reducer ignores. A rebuild or a client mirror reports it and decides
/// whether to go on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ignored {
    /// The stream has no created event yet.
    NotCreated,
    AlreadyCreated,
    TurnNotFound(TurnId),
    ItemNotFound(ItemId),
    /// No request with this id belongs to the turn the event names.
    RequestNotFound(RequestId),
    TurnExists(TurnId),
    ItemExists(ItemId),
    RequestExists(RequestId),
    /// The event is not a step the turn can take from this phase.
    WrongPhase {
        turn: TurnId,
        phase: TurnPhase,
    },
    /// The turn is not the next queued one, or another turn has not settled.
    NotNextInQueue(TurnId),
    /// The item belongs to another turn, is already closed, or its outcome
    /// does not fit its kind: a result of another kind, or a completed
    /// command or tool without one.
    ItemConflict(ItemId),
    RequestNotOpen(RequestId),
    /// The turn cannot settle while an item or a request of it is still open.
    TurnHasOpenWork(TurnId),
    InboxItemNotFound(InboxId),
    InboxItemExists(InboxId),
    /// A turn carries the item, or delivered it, or it was dropped already.
    InboxItemNotPending(InboxId),
    TaskNotFound(TaskId),
    TaskExists(TaskId),
    /// The event is not a step the task can take from its phase.
    TaskNotOpen(TaskId),
    /// The thread already serves the task, or is not a thread of this bot.
    WorkerExists(ThreadId),
    DecisionNotFound(DecisionId),
    DecisionExists(DecisionId),
    /// The decision was answered or withdrawn already.
    DecisionNotOpen(DecisionId),
    CaptureNotFound(InboxId),
    CaptureExists(InboxId),
    /// The capture was filed already.
    CaptureFiled(InboxId),
}

impl fmt::Display for Ignored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCreated => f.write_str("stream not created"),
            Self::AlreadyCreated => f.write_str("stream already created"),
            Self::TurnNotFound(id) => write!(f, "turn {id} not found"),
            Self::ItemNotFound(id) => write!(f, "item {id} not found"),
            Self::RequestNotFound(id) => write!(f, "request {id} not found"),
            Self::TurnExists(id) => write!(f, "turn {id} already exists"),
            Self::ItemExists(id) => write!(f, "item {id} already exists"),
            Self::RequestExists(id) => write!(f, "request {id} already exists"),
            Self::WrongPhase { turn, phase } => {
                write!(f, "turn {turn} cannot do this while {phase:?}")
            }
            Self::NotNextInQueue(id) => write!(f, "turn {id} cannot start yet"),
            Self::ItemConflict(id) => write!(f, "item {id} conflicts with its recorded state"),
            Self::RequestNotOpen(id) => write!(f, "request {id} is not open"),
            Self::TurnHasOpenWork(id) => write!(f, "turn {id} still has open items or requests"),
            Self::InboxItemNotFound(id) => write!(f, "inbox item {id} not found"),
            Self::InboxItemExists(id) => write!(f, "inbox item {id} already exists"),
            Self::InboxItemNotPending(id) => write!(f, "inbox item {id} is not pending"),
            Self::TaskNotFound(id) => write!(f, "task {id} not found"),
            Self::TaskExists(id) => write!(f, "task {id} already exists"),
            Self::TaskNotOpen(id) => write!(f, "task {id} is not open"),
            Self::WorkerExists(id) => write!(f, "worker thread {id} already exists"),
            Self::DecisionNotFound(id) => write!(f, "decision {id} not found"),
            Self::DecisionExists(id) => write!(f, "decision {id} already exists"),
            Self::DecisionNotOpen(id) => write!(f, "decision {id} is not open"),
            Self::CaptureNotFound(id) => write!(f, "capture {id} not found"),
            Self::CaptureExists(id) => write!(f, "capture {id} already exists"),
            Self::CaptureFiled(id) => write!(f, "capture {id} was filed already"),
        }
    }
}

impl std::error::Error for Ignored {}
