use std::fmt;

use botd_domain::{CommandId, Ignored, StreamId, StreamVersion};

/// SQLite, the file system, or a stored row this build cannot read.
///
/// [`kind`](Self::kind) says which, for a caller that branches on it.
/// After a failed commit the outcome is unknown: see [`CommitError::Storage`].
#[derive(Debug)]
pub struct StoreError(Repr);

/// What kind of failure a [`StoreError`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorKind {
    /// Another connection held the lock past the busy timeout. Retrying
    /// later can succeed.
    Busy,
    /// The disk or the database is full.
    Full,
    /// The operating system failed to read or write a file.
    Io,
    /// The file is not a database, or holds data this build cannot read.
    Corrupt,
    /// The database file a [`ReadHandle`](crate::ReadHandle) opened was
    /// replaced by another one. Open a new handle; state folded from the old
    /// log means nothing against the new one.
    Replaced,
    /// Anything else, including a bug in botd.
    Other,
}

#[derive(Debug)]
enum Repr {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Corrupt(String),
    Replaced,
    Other(String),
}

impl StoreError {
    pub(crate) fn corrupt(message: impl Into<String>) -> Self {
        Self(Repr::Corrupt(message.into()))
    }

    pub(crate) const fn replaced() -> Self {
        Self(Repr::Replaced)
    }

    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self(Repr::Other(message.into()))
    }

    pub fn kind(&self) -> ErrorKind {
        use rusqlite::ErrorCode;
        match &self.0 {
            Repr::Sqlite(rusqlite::Error::SqliteFailure(e, _)) => match e.code {
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => ErrorKind::Busy,
                ErrorCode::DiskFull => ErrorKind::Full,
                ErrorCode::SystemIoFailure | ErrorCode::CannotOpen => ErrorKind::Io,
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => ErrorKind::Corrupt,
                _ => ErrorKind::Other,
            },
            Repr::Sqlite(
                rusqlite::Error::FromSqlConversionFailure(..)
                | rusqlite::Error::IntegralValueOutOfRange(..)
                | rusqlite::Error::InvalidColumnType(..),
            )
            | Repr::Corrupt(_) => ErrorKind::Corrupt,
            Repr::Replaced => ErrorKind::Replaced,
            Repr::Sqlite(_) | Repr::Other(_) => ErrorKind::Other,
            Repr::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => ErrorKind::Full,
            Repr::Io(_) => ErrorKind::Io,
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::Sqlite(e) => write!(f, "sqlite: {e}"),
            Repr::Io(e) => write!(f, "io: {e}"),
            Repr::Corrupt(m) => write!(f, "stored data is unreadable: {m}"),
            Repr::Replaced => f.write_str("the database was replaced; open it again"),
            Repr::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.0 {
            Repr::Sqlite(e) => Some(e),
            Repr::Io(e) => Some(e),
            Repr::Corrupt(_) | Repr::Replaced | Repr::Other(_) => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self(Repr::Sqlite(e))
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self(Repr::Io(e))
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::corrupt(e.to_string())
    }
}

/// `From` every storage error for an error enum with a `Storage` variant.
macro_rules! storage_from {
    ($error:ty) => {
        impl From<StoreError> for $error {
            fn from(e: StoreError) -> Self {
                Self::Storage(e)
            }
        }
        impl From<rusqlite::Error> for $error {
            fn from(e: rusqlite::Error) -> Self {
                Self::Storage(e.into())
            }
        }
        impl From<std::io::Error> for $error {
            fn from(e: std::io::Error) -> Self {
                Self::Storage(e.into())
            }
        }
        impl From<serde_json::Error> for $error {
            fn from(e: serde_json::Error) -> Self {
                Self::Storage(e.into())
            }
        }
    };
}

/// Which version number of the database is newer than this build.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormatPart {
    /// The durable tables (`PRAGMA user_version`).
    Schema,
    ReadModels,
    /// The payload schema of stored events.
    Events,
}

/// Why [`Store::open`](crate::Store::open) failed.
#[derive(Debug)]
pub enum OpenError {
    /// The database was written by a newer botd. Nothing was changed.
    NewerDatabase {
        part: FormatPart,
        found: u32,
        supported: u32,
    },
    Storage(StoreError),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NewerDatabase {
                part,
                found,
                supported,
            } => write!(
                f,
                "the database was written by a newer botd ({part:?} version {found}, this build reads up to {supported})"
            ),
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NewerDatabase { .. } => None,
            Self::Storage(e) => Some(e),
        }
    }
}

storage_from!(OpenError);

/// Why a batch did not commit. In every case the stream state passed in is
/// gone: reload it before deciding again.
///
/// Every variant but [`Storage`](Self::Storage) means nothing of the batch
/// was written, and a retry of the same batch fails the same way.
#[derive(Debug)]
pub enum CommitError {
    /// The stream moved since the state was read.
    VersionConflict {
        stream: StreamId,
        expected: StreamVersion,
        actual: StreamVersion,
    },
    /// The event at `index` does not fit the state, so `decide` did not
    /// produce this batch against it.
    Ignored { index: usize, reason: Ignored },
    /// A new pending effect reuses a command id that is already pending,
    /// already has a receipt, or is the batch's own command.
    EffectIdTaken(CommandId),
    /// The command id already has a receipt for another stream. Command ids
    /// are unique across streams, so this is a caller bug, not a retry.
    CommandIdTaken {
        command: CommandId,
        stream: StreamId,
    },
    /// The event at `index` did not encode to a payload with a `type`.
    Unencodable { index: usize, reason: String },
    /// SQLite or the file system failed. The outcome is unknown: a commit
    /// that fails late can still be found committed after a restart. Retry
    /// with the same command id, which returns the stored outcome if the
    /// batch did commit, and never decide the command again under a new id.
    Storage(StoreError),
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VersionConflict {
                stream,
                expected,
                actual,
            } => write!(f, "{stream} is at version {}, not {}", actual.0, expected.0),
            Self::Ignored { index, reason } => {
                write!(f, "event {index} of the batch does not fit: {reason}")
            }
            Self::EffectIdTaken(id) => write!(f, "effect command id {id} is already used"),
            Self::CommandIdTaken { command, stream } => {
                write!(f, "command id {command} was already used on {stream}")
            }
            Self::Unencodable { index, reason } => {
                write!(f, "event {index} of the batch cannot be stored: {reason}")
            }
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CommitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ignored { reason, .. } => Some(reason),
            Self::Storage(e) => Some(e),
            _ => None,
        }
    }
}

storage_from!(CommitError);
