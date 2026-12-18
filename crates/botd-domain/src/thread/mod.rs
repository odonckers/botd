//! The thread stream: a thread, its turns, its transcript and its requests.
//!
//! A thread's events are decided by one writer at a time against
//! [`ThreadStream`]. Client commands ([`ThreadCommand`]) and the facts the
//! engine records from providers, settling and recovery ([`EngineCommand`])
//! are separate types, so the wire can carry only the first.

mod apply;
mod command;
mod decide;
mod decision;
mod event;
mod inbox;
mod snapshot;
mod state;

pub use command::{EngineCommand, FirstTurn, ThreadCommand};
pub use decision::{
    APPROVE, Attention, DENY, Decision, DecisionAnswer, DecisionEnd, DecisionKind, DecisionState,
    Gate, GatedTool, MAX_OPEN_DECISIONS, MAX_OPTIONS, Raise, Withdraw,
};
pub use event::ThreadEvent;
pub use inbox::{InboxEntry, InboxState};
pub use state::{
    Item, NativeBinding, Request, Thread, ThreadStream, Turn, TurnPhase, TurnSettings,
};
