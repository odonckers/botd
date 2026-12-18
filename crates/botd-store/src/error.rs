use std::fmt;
use std::path::PathBuf;

use botd_domain::{CommandId, Ignored, StreamId, StreamVersion};
use postgres::error::SqlState;

/// PostgreSQL, the file system, or a stored row this build cannot read.
///
/// [`kind`](Self::kind) says which, for a caller that branches on it.
/// After a failed commit the outcome is unknown: see [`CommitError::Storage`].
#[derive(Debug)]
pub struct StoreError(Repr);

/// What kind of failure a [`StoreError`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorKind {
    /// Another connection held a lock past the lock timeout, the server
    /// was out of connections, or it asked for the transaction to be run
    /// again. Retrying later can succeed.
    Busy,
    /// The disk or the database is full.
    Full,
    /// The server could not be reached, stopped answering, or refused the
    /// login, or the operating system failed to read or write a file.
    Io,
    /// The database holds data this build cannot read.
    Corrupt,
    /// The database a [`ReadHandle`](crate::ReadHandle) opened now holds
    /// another log. Open a new handle; state folded from the old log means
    /// nothing against the new one.
    Replaced,
    /// Anything else, including a bug in botd.
    Other,
}

#[derive(Debug)]
enum Repr {
    Postgres(postgres::Error),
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
        match &self.0 {
            Repr::Postgres(e) => postgres_kind(e),
            Repr::Corrupt(_) => ErrorKind::Corrupt,
            Repr::Replaced => ErrorKind::Replaced,
            Repr::Other(_) => ErrorKind::Other,
            Repr::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => ErrorKind::Full,
            Repr::Io(_) => ErrorKind::Io,
        }
    }

    /// Whether waiting and trying again can work: the database is
    /// unreachable, busy or full, or a file could not be written.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        matches!(
            self.kind(),
            ErrorKind::Busy | ErrorKind::Full | ErrorKind::Io
        )
    }

    /// A query named a table the database does not have.
    pub(crate) fn is_undefined_table(&self) -> bool {
        matches!(&self.0, Repr::Postgres(e) if e.code() == Some(&SqlState::UNDEFINED_TABLE))
    }
}

fn postgres_kind(e: &postgres::Error) -> ErrorKind {
    let Some(code) = e.code() else {
        // No error from the server: the connection broke, or it never opened.
        let io =
            std::error::Error::source(e).is_some_and(<dyn std::error::Error>::is::<std::io::Error>);
        return if io || e.is_closed() {
            ErrorKind::Io
        } else {
            ErrorKind::Other
        };
    };
    if *code == SqlState::LOCK_NOT_AVAILABLE
        || *code == SqlState::T_R_SERIALIZATION_FAILURE
        || *code == SqlState::T_R_DEADLOCK_DETECTED
        || *code == SqlState::TOO_MANY_CONNECTIONS
    {
        ErrorKind::Busy
    } else if *code == SqlState::DISK_FULL {
        ErrorKind::Full
    } else if *code == SqlState::DATA_CORRUPTED || *code == SqlState::INDEX_CORRUPTED {
        ErrorKind::Corrupt
    } else if *code == SqlState::INVALID_CATALOG_NAME
        || ["08", "28", "57P", "58"]
            .iter()
            .any(|class| code.code().starts_with(class))
    {
        // A connection exception, a refused login, a server shutting down
        // or a missing database: the server is not there to use.
        ErrorKind::Io
    } else {
        ErrorKind::Other
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            // `postgres::Error` prints "db error" and keeps the server's
            // message and SQLSTATE in its source, which a log line drops.
            Repr::Postgres(e) => match e.as_db_error() {
                Some(db) => write!(
                    f,
                    "postgres: {} (SQLSTATE {}): {}",
                    db.severity(),
                    db.code().code(),
                    db.message()
                ),
                None => write!(f, "postgres: {e}"),
            },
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
            Repr::Postgres(e) => Some(e),
            Repr::Io(e) => Some(e),
            Repr::Corrupt(_) | Repr::Replaced | Repr::Other(_) => None,
        }
    }
}

impl From<postgres::Error> for StoreError {
    fn from(e: postgres::Error) -> Self {
        Self(Repr::Postgres(e))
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
        impl From<postgres::Error> for $error {
            fn from(e: postgres::Error) -> Self {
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
    /// The durable tables (`schema_version` in `meta`).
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
    /// The SQLite `botd.db` of an older botd could not be imported: it is
    /// damaged, or not what that botd wrote. Nothing was written to
    /// PostgreSQL, and the file was not changed.
    Import {
        path: PathBuf,
        error: Box<dyn std::error::Error + Send + Sync>,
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
            Self::Import { path, error } => {
                write!(f, "importing {} failed: {error}", path.display())
            }
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NewerDatabase { .. } => None,
            Self::Import { error, .. } => Some(error.as_ref()),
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
    /// The event at `index` did not encode to a payload with a `type`, or
    /// holds text that PostgreSQL cannot keep in a column, which is a NUL.
    Unencodable { index: usize, reason: String },
    /// The pending effect at `index` of the batch's effects holds text that
    /// PostgreSQL cannot keep in a column, which is a NUL.
    UnencodableEffect { index: usize, reason: String },
    /// PostgreSQL or the file system failed. The outcome is unknown: a commit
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
            Self::UnencodableEffect { index, reason } => {
                write!(f, "effect {index} of the batch cannot be stored: {reason}")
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
