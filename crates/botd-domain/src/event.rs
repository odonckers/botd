//! Events as the log keeps them, and how stored payloads are read back.
//!
//! The store keeps, per event, the stream id, the schema version it was
//! written under and the payload from [`Event::encode`]. A payload never
//! repeats the stream id. [`Event::decode`] reads every version ever written:
//! when a payload shape changes, [`EVENT_SCHEMA_VERSION`] goes up by one and
//! `decode` gains a step that rewrites the previous version's JSON into the
//! next. Stored rows are never rewritten.

use std::fmt;

use crate::bot::BotEvent;
use crate::id::{
    BotId, CommandId, ProjectId, Sequence, StreamId, StreamVersion, ThreadId, Timestamp,
};
use crate::origin::Origin;
use crate::project::ProjectEvent;
use crate::thread::ThreadEvent;

/// The payload schema version this build writes.
pub const EVENT_SCHEMA_VERSION: u32 = 4;

/// One domain event and the stream it belongs to.
///
/// Deliberately not `Serialize`: the store writes [`encode`](Self::encode)
/// beside the stream id, and the wire protocol has envelopes of its own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Project {
        project: ProjectId,
        event: ProjectEvent,
    },
    Thread {
        thread: ThreadId,
        event: ThreadEvent,
    },
    Bot {
        bot: BotId,
        event: BotEvent,
    },
}

impl Event {
    pub const fn stream(&self) -> StreamId {
        match self {
            Self::Project { project, .. } => StreamId::Project(*project),
            Self::Thread { thread, .. } => StreamId::Thread(*thread),
            Self::Bot { bot, .. } => StreamId::Bot(*bot),
        }
    }

    /// The JSON payload to store, written under [`EVENT_SCHEMA_VERSION`].
    /// Its `type` field names the event.
    pub fn encode(&self) -> Result<serde_json::Value, serde_json::Error> {
        match self {
            Self::Project { event, .. } => serde_json::to_value(event),
            Self::Thread { event, .. } => serde_json::to_value(event),
            Self::Bot { event, .. } => serde_json::to_value(event),
        }
    }

    /// Reads a stored payload written under `schema_version` back into an event.
    pub fn decode(
        stream: StreamId,
        schema_version: u32,
        mut payload: serde_json::Value,
    ) -> Result<Self, DecodeError> {
        if schema_version == 0 || schema_version > EVENT_SCHEMA_VERSION {
            return Err(DecodeError::UnknownVersion(schema_version));
        }
        // Version 2 added `tools` and `origin` to `thread_created`, and version 3
        // added `role` and the bot stream. Their serde defaults are the steps
        // from the version before. Version 4 renamed `provider` to `profile`.
        if schema_version < 4 {
            payload = v3_to_v4(payload);
        }
        match stream {
            StreamId::Project(project) => Ok(Self::Project {
                project,
                event: serde_json::from_value(payload).map_err(DecodeError::Malformed)?,
            }),
            StreamId::Thread(thread) => Ok(Self::Thread {
                thread,
                event: serde_json::from_value(payload).map_err(DecodeError::Malformed)?,
            }),
            StreamId::Bot(bot) => Ok(Self::Bot {
                bot,
                event: serde_json::from_value(payload).map_err(DecodeError::Malformed)?,
            }),
        }
    }
}

/// Version 3 named a thread's or a bot's profile `provider`, at the top of
/// the payload. That is the only place the word was stored.
fn v3_to_v4(mut payload: serde_json::Value) -> serde_json::Value {
    if let Some(fields) = payload.as_object_mut()
        && let Some(profile) = fields.remove("provider")
    {
        fields.insert("profile".to_owned(), profile);
    }
    payload
}

/// A stored payload this build cannot read.
#[derive(Debug)]
pub enum DecodeError {
    /// Written by a newer botd, or not a version that ever existed.
    UnknownVersion(u32),
    Malformed(serde_json::Error),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownVersion(v) => write!(f, "unknown event schema version {v}"),
            Self::Malformed(e) => write!(f, "malformed event payload: {e}"),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::UnknownVersion(_) => None,
            Self::Malformed(e) => Some(e),
        }
    }
}

/// A committed event with what the log knows about it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RecordedEvent {
    /// Position in the whole log.
    pub sequence: Sequence,
    /// Position in the event's own stream.
    pub version: StreamVersion,
    /// The command that caused it.
    pub command: CommandId,
    /// When it was committed, as the committing caller's clock read.
    pub recorded_at: Timestamp,
    /// Who wrote it, how it came in and whom it acts for. `None` for an
    /// event written before origins existed.
    pub origin: Option<Origin>,
    pub event: Event,
}
