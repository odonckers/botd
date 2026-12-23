//! Reads of whom a stream's work acts for, from the origin each event keeps.

use botd_domain::{DecisionId, InboxId, Origin, StreamId, ThreadId, TurnId};
use uuid::Uuid;

use crate::codec::params;
use crate::error::StoreError;
use crate::read::{Reader, acting_origin};

/// One event of a thread's stream whose origin says whom something acts for:
/// the message that queued a turn, the item that queued a delivery, the start
/// of a turn, the request for a held step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EventRef {
    /// `turn_queued` of this turn: who the turn answers.
    TurnQueued(TurnId),
    /// `turn_starting` of this turn: whom the turn works for.
    TurnStarting(TurnId),
    /// `inbox_queued` of this item: who sent it.
    InboxQueued(InboxId),
    /// `decision_raised` of this decision: whom the agent that asked acted for.
    DecisionRaised(DecisionId),
    /// The device that answered the decision.
    DecisionAnswered(DecisionId),
}

impl EventRef {
    /// The event's `type`, the payload field that names it, and its id.
    const fn key(self) -> (&'static str, &'static str, Uuid) {
        match self {
            Self::TurnQueued(turn) => ("turn_queued", "turn", turn.as_uuid()),
            Self::TurnStarting(turn) => ("turn_starting", "turn", turn.as_uuid()),
            Self::InboxQueued(item) => ("inbox_queued", "item", item.as_uuid()),
            Self::DecisionAnswered(decision) => {
                ("decision_answered", "decision", decision.as_uuid())
            }
            Self::DecisionRaised(decision) => ("decision_raised", "decision", decision.as_uuid()),
        }
    }
}

impl Reader<'_> {
    /// The origin of the latest event `event` names on `thread`'s stream.
    /// `None` when there is none, or it was written before origins. The
    /// `events_origin_roots` index serves it newest first, so it reads the
    /// few events of the turn that is running, not the thread's history.
    pub fn origin_of(
        &mut self,
        thread: ThreadId,
        event: EventRef,
    ) -> Result<Option<Origin>, StoreError> {
        self.lookup_origin(thread, event, false)
    }

    /// An authority lookup must find the source event. Only an existing
    /// row from before origin recording can act for the legacy owner.
    pub fn required_origin_of(
        &mut self,
        thread: ThreadId,
        event: EventRef,
    ) -> Result<Option<Origin>, StoreError> {
        self.lookup_origin(thread, event, true)
    }

    fn lookup_origin(
        &mut self,
        thread: ThreadId,
        event: EventRef,
        required: bool,
    ) -> Result<Option<Origin>, StoreError> {
        let (kind, field, id) = event.key();
        // Keep the literal type for the partial index. PostgreSQL jsonb
        // rejects escaped NUL in free text. Replace it only in the lookup
        // expression, where the sole value we need is a UUID.
        let sql = format!(
            "SELECT origin::text FROM events
             WHERE stream = $1 AND type = '{kind}'
               AND replace(payload, '\\u0000', '\\ufffd')::jsonb->>'{field}' = $2
             ORDER BY version DESC LIMIT 1"
        );
        let rows = self.tx.query(
            &sql,
            params![StreamId::Thread(thread).to_string(), id.to_string()],
        )?;
        match rows.first() {
            // An authority lookup cannot use the tolerant history decoder.
            // A present but unreadable origin must never stand for the owner.
            Some(row) => {
                let raw: Option<String> = row.try_get(0)?;
                raw.map(|s| {
                    acting_origin(&s).ok_or_else(|| StoreError::corrupt("unreadable acting origin"))
                })
                .transpose()
            }
            None if required => Err(StoreError::corrupt("missing acting origin event")),
            None => Ok(None),
        }
    }
}
