//! What a commit takes and what it reports.

use std::ops::Range;

use botd_domain::{CommandId, Origin, Rejection, Sequence, StreamId, Timestamp};

use crate::activity::PreparedStep;

/// One command's decision, committed as one transaction.
#[derive(Clone, PartialEq, Debug)]
pub struct Batch<E> {
    pub command: CommandId,
    /// The committing caller's clock, stamped on every event of the batch.
    pub recorded_at: Timestamp,
    /// Who wrote the command's events, kept with each of them. The caller
    /// takes it from what the daemon authenticated, never from the command.
    pub origin: Origin,
    pub decision: Decision<E>,
    /// Steps that belong to this command, written in the same transaction,
    /// whether it is accepted or rejected. A duplicate command writes none,
    /// since its first commit wrote them. A step PostgreSQL refuses is left
    /// out and never fails the command.
    pub steps: Vec<PreparedStep>,
}

/// What `decide` returned for the command.
#[derive(Clone, PartialEq, Debug)]
pub enum Decision<E> {
    /// The events, possibly none, and the effects they owe outside their stream.
    Accept {
        events: Vec<E>,
        effects: Vec<NewEffect>,
    },
    /// Kept in the receipt, so a retry gets the same answer. A rejected
    /// command owes nothing.
    Reject(Rejection),
}

/// What a command did, as its receipt keeps it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// The command's events hold these consecutive sequences. When it
    /// changed nothing the range is empty and starts where the next event
    /// would, so `end - 1` is always the log's high-water mark right after
    /// the commit.
    Accepted {
        events: Range<Sequence>,
    },
    Rejected(Rejection),
}

/// A command's receipt.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Receipt {
    pub command: CommandId,
    pub stream: StreamId,
    pub recorded_at: Timestamp,
    pub outcome: Outcome,
}

/// A successful [`Store::commit`](crate::Store::commit).
#[derive(Debug)]
pub struct Committed<S> {
    /// The stream state with the batch folded in, or unchanged for a duplicate.
    pub state: S,
    pub outcome: Outcome,
    /// The command id already had a receipt. Nothing was written and
    /// `outcome` is the first one.
    pub duplicate: bool,
}

/// The engine's name for a kind of effect, such as `harness.start_turn`.
/// The store keeps it and never interprets it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectKind(pub String);

/// Work committed events owe, added in the same transaction as the events.
#[derive(Clone, PartialEq, Debug)]
pub struct NewEffect {
    /// The id of the command that carries the effect out, derived by the
    /// engine from the source event. The effect is pending until a receipt
    /// for this id is committed.
    pub command: CommandId,
    /// The stream the effect acts on.
    pub target: StreamId,
    pub kind: EffectKind,
    /// The version of `payload`'s shape for this kind, so a later build can
    /// upcast a payload an earlier one wrote.
    pub schema_version: u32,
    pub payload: serde_json::Value,
    /// Who the work the effect carries out acts for: the origin of the batch
    /// that owes it, or the daemon's origin for the chain of that batch.
    pub origin: Origin,
}

/// Where a pending effect is in the order effects were added. Never reused.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectPosition(pub u64);

/// A pending effect as stored.
#[derive(Clone, PartialEq, Debug)]
pub struct PendingEffect {
    pub position: EffectPosition,
    pub command: CommandId,
    /// The command whose commit added the effect.
    pub source_command: CommandId,
    pub target: StreamId,
    pub kind: EffectKind,
    pub schema_version: u32,
    pub payload: serde_json::Value,
    pub created_at: Timestamp,
    /// How many attempts [`Store::record_effect_attempt`](crate::Store::record_effect_attempt) counted.
    pub attempts: u32,
    pub last_attempt_at: Option<Timestamp>,
    pub last_error: Option<String>,
    /// The decoded origin. Only use the legacy fallback when this is
    /// absent and `origin_unreadable` is false.
    pub origin: Option<Origin>,
    /// A recorded origin that this daemon does not understand. Leave the
    /// effect pending for a compatible daemon.
    pub origin_unreadable: bool,
}
