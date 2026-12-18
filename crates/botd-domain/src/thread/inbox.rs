//! A thread's inbox: what the thread is to read, held in order until the
//! thread is free to.
//!
//! The inbox lives in the thread's own stream, so queueing an item and
//! delivering it are each one command on one stream. An item is queued by an
//! [`InboxQueued`](super::ThreadEvent::InboxQueued) event and delivered by a
//! turn that carries it. Where an item stands is a fold of the stream, never
//! a flag the engine keeps: it is read from the turn that last carried it.

use serde::{Deserialize, Serialize};

use crate::hops::Hops;
use crate::id::{InboxId, TurnId};
use crate::vocab::InboxSource;

use super::Thread;

/// Where an inbox item stands.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum InboxState {
    /// No turn carries it.
    Pending,
    /// A turn that carries it is queued or in flight.
    InTurn,
    /// A turn that carries it ran and the provider took its prompt.
    Delivered,
    /// The thread gave up on it. No turn will carry it.
    Dropped,
}

/// One item in a thread's inbox.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InboxEntry {
    pub(super) id: InboxId,
    pub(super) source: InboxSource,
    pub(super) text: String,
    /// How many steps between bots led to the item.
    #[serde(default, skip_serializing_if = "Hops::is_zero")]
    pub(super) hops: Hops,
    /// The turn that last carried the item, if one did. An earlier turn that
    /// carried it did not deliver it, or this one would not exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) carried_by: Option<TurnId>,
    /// How many turns have carried the item.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) attempts: u32,
    /// The thread gave up on the item.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) dropped: bool,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde's signature")]
const fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl InboxEntry {
    pub const fn id(&self) -> InboxId {
        self.id
    }

    pub const fn source(&self) -> InboxSource {
        self.source
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many steps between bots led to the item.
    pub const fn hops(&self) -> Hops {
        self.hops
    }

    /// How many turns have carried the item. The next one is the attempt
    /// after this, so ids derived from it differ from each earlier turn's.
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }
}

impl Thread {
    /// Every item, oldest first.
    pub fn inbox(&self) -> &[InboxEntry] {
        &self.inbox
    }

    pub fn inbox_entry(&self, item: InboxId) -> Option<&InboxEntry> {
        self.inbox.iter().rev().find(|e| e.id == item)
    }

    /// What the inbox item `turn` delivers came from, when the turn delivers
    /// one the thread still holds.
    pub fn carried_source(&self, turn: TurnId) -> Option<InboxSource> {
        let item = self.turn(turn)?.carries()?;
        self.inbox_entry(item).map(InboxEntry::source)
    }

    /// Where `entry` stands. A turn a snapshot window left out was long
    /// over, and delivered the item.
    pub fn inbox_state(&self, entry: &InboxEntry) -> InboxState {
        if entry.dropped {
            return InboxState::Dropped;
        }
        let Some(id) = entry.carried_by else {
            return InboxState::Pending;
        };
        let Some(turn) = self.turn(id) else {
            return InboxState::Delivered;
        };
        if turn.prompt_delivered() {
            InboxState::Delivered
        } else if turn.phase().is_terminal() {
            InboxState::Pending
        } else {
            InboxState::InTurn
        }
    }

    /// The oldest item no turn has delivered and the thread has not dropped,
    /// which is the next to deliver once nothing carries it. Items are
    /// delivered in order, so those before it are delivered or dropped and
    /// those after it wait.
    pub fn next_inbox(&self) -> Option<&InboxEntry> {
        self.inbox
            .iter()
            .rev()
            .take_while(|e| self.inbox_state(e) != InboxState::Delivered)
            .filter(|e| self.inbox_state(e) != InboxState::Dropped)
            .last()
    }
}
