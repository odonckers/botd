//! Identifiers, stream names, sequence numbers and timestamps.
//!
//! Every id is minted by the caller (a client or the engine), so this crate
//! needs no randomness. Callers should use UUID version 7.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            pub const fn from_u128(value: u128) -> Self {
                Self(Uuid::from_u128(value))
            }

            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }
    };
}

uuid_id!(
    /// A project: a folder on the server's machine that threads run in.
    ProjectId
);
uuid_id!(
    /// A thread: one durable conversation with one provider instance.
    ThreadId
);
uuid_id!(
    /// One turn of a thread, started by one user message.
    TurnId
);
uuid_id!(
    /// One transcript item: a message, reasoning, a tool call, a file change or a plan.
    ItemId
);
uuid_id!(
    /// One provider approval or question.
    RequestId
);
uuid_id!(
    /// The caller-chosen id that makes a command idempotent.
    CommandId
);
uuid_id!(
    /// One memory in a memory server's mind, as the memory server named it.
    MemoryId
);
uuid_id!(
    /// A bot: a named agent with a stream, a standing thread and a memory.
    /// It comes from the bot's file, so renaming the file keeps it.
    BotId
);

uuid_id!(
    /// A task: a described chunk of work that one bot owns. It lives on the
    /// bot's stream.
    TaskId
);
uuid_id!(
    /// One decision an agent raised, or one attention item botd raised: a
    /// thing that waits on the person. It lives on the stream of the thread
    /// that raised it.
    DecisionId
);
uuid_id!(
    /// One item in a thread's inbox: something the thread is to read, held
    /// in order until the thread is free to.
    InboxId
);

/// The single-writer event stream an event belongs to.
///
/// Serialized as `<kind>:<uuid>`, for example `thread:0190…`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum StreamId {
    Project(ProjectId),
    Thread(ThreadId),
    Bot(BotId),
}

impl fmt::Display for StreamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project(id) => write!(f, "project:{id}"),
            Self::Thread(id) => write!(f, "thread:{id}"),
            Self::Bot(id) => write!(f, "bot:{id}"),
        }
    }
}

/// A stream id string that is not `<kind>:<uuid>` with a known kind.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseStreamIdError(String);

impl fmt::Display for ParseStreamIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid stream id `{}`", self.0)
    }
}

impl std::error::Error for ParseStreamIdError {}

impl FromStr for StreamId {
    type Err = ParseStreamIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseStreamIdError(s.to_owned());
        let (kind, id) = s.split_once(':').ok_or_else(err)?;
        match kind {
            "project" => id.parse().map(Self::Project).map_err(|_| err()),
            "thread" => id.parse().map(Self::Thread).map_err(|_| err()),
            "bot" => id.parse().map(Self::Bot).map_err(|_| err()),
            _ => Err(err()),
        }
    }
}

impl Serialize for StreamId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for StreamId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Position of an event in the whole log. Assigned by the store, starting at 1, with no gaps.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Sequence(pub u64);

uuid_id!(
    /// A random id stamped into a store's log when it is created. State a
    /// client folded from one log is meaningless against a log with another
    /// id, so a client that sees the id change takes a new snapshot. The
    /// caller supplies the random value, from [`from_uuid`](Self::from_uuid).
    LogId
);

/// Number of events in one stream. The first event of a stream has version 1;
/// an empty stream is at version 0.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct StreamVersion(pub u64);

impl StreamVersion {
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Milliseconds since the Unix epoch, UTC. Always supplied by the caller.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Timestamp(pub i64);

/// A configured provider instance, named by its `[providers.<instance>]` table.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ProviderInstanceId(pub String);

/// The provider's own name for a thread's conversation, which the adapter
/// needs to resume it in a new process: a session id, a thread id, or for
/// some providers a file path. Opaque outside the adapter that issued it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct NativeThreadRef(pub String);

/// A model name as the provider reports it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ModelId(pub String);

/// The content hash an attachment file is stored under: the SHA-256 digest
/// of its bytes.
///
/// Stored as `sha256:` followed by 64 lowercase hex digits. The prefix names
/// the algorithm, so a later build can hash with another one without
/// rewriting a stored event: old hashes keep their prefix and still parse.
/// Any other text is refused when an event is read, so the log cannot hold a
/// hash that names no file.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash {
    sha256: [u8; 32],
}

impl ContentHash {
    const PREFIX: &'static str = "sha256:";

    /// The hash of bytes whose SHA-256 digest is `digest`.
    pub const fn from_sha256(digest: [u8; 32]) -> Self {
        Self { sha256: digest }
    }

    /// The SHA-256 digest.
    pub const fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// The digest as 64 lowercase hex digits, without the algorithm prefix.
    pub fn hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        self.sha256
            .iter()
            .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 0xf)]])
            .map(char::from)
            .collect()
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", Self::PREFIX, self.hex())
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({self})")
    }
}

/// Text that is not `sha256:` followed by 64 lowercase hex digits.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseContentHashError;

impl fmt::Display for ParseContentHashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a content hash: expected `sha256:` and 64 lowercase hex digits")
    }
}

impl std::error::Error for ParseContentHashError {}

impl FromStr for ContentHash {
    type Err = ParseContentHashError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s
            .strip_prefix(Self::PREFIX)
            .filter(|h| h.len() == 64)
            .ok_or(ParseContentHashError)?;
        let digit = |c: u8| match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            _ => Err(ParseContentHashError),
        };
        let mut sha256 = [0; 32];
        let (pairs, _) = hex.as_bytes().as_chunks::<2>();
        for (byte, &[high, low]) in sha256.iter_mut().zip(pairs) {
            *byte = digit(high)? << 4 | digit(low)?;
        }
        Ok(Self { sha256 })
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for ContentHash {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ContentHash".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "`sha256:` and 64 lowercase hex digits.",
            "type": "string",
            "pattern": "^sha256:[0-9a-f]{64}$"
        })
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}
