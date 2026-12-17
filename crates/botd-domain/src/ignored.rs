use std::fmt;

use crate::id::{ItemId, RequestId, TurnId};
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
        }
    }
}

impl std::error::Error for Ignored {}
