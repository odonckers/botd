//! Reading the activity log as a role, and pruning it.
//!
//! A [`LogReader`] answers three kinds of question about the `activity` and
//! `spans` views: a filter, one row in full, and a read-only SQL statement.
//! Who is asking decides what the answer can hold: see [`Viewer`].
//!
//! The module has three parts. [`plan`] turns a question into SQL and
//! parameters and touches no database. [`sql`] holds the columns of the two
//! views, decodes what comes back into the domain's rows, and runs a plan.
//! [`reader`] holds the connections and the transaction every question runs
//! in.
//!
//! # How a reader is kept in its rows
//!
//! Row-level security on `events` and `steps` (migration 3) shows a role the
//! rows it reaches and no others. The admin path, which is the user, is the
//! login botd runs everything else with, and the tables' owner or a
//! superuser is not subject to the policies, so it reads everything.
//!
//! An agent's question runs on a second connection, logged in as a role that
//! can do nothing: it holds no privilege on any table and no standing right
//! to switch to another role. A transaction on that connection
//!
//! 1. grants the one role it needs to the login, with `SET`, which the login
//!    may do because it holds the role with `ADMIN OPTION`;
//! 2. becomes read-only, which cannot be undone after a statement has run;
//! 3. sets a statement timeout and `SET LOCAL ROLE` to that role;
//! 4. runs the statement, and always rolls back, so the grant never outlives
//!    the transaction.
//!
//! Nothing an agent's statement can take holds a writer up. The writers lock
//! a table, [`WRITE_LOCK_TABLE`](crate::WRITE_LOCK_TABLE), that no reader role
//! may lock, and take no advisory lock, which any role may take for any key.
//! The migration also takes the functions that take one away from `PUBLIC`,
//! where it may.
//!
//! `RESET ROLE` and `SET ROLE botd` therefore land on a login that reads
//! nothing, and `SET ROLE` to another bot's role is refused, because the
//! login holds no right to it. A statement is wrapped as the body of a
//! subquery and sent as one prepared statement, so it cannot hold a second
//! statement, nor a `COMMIT` that would keep the grant. See the
//! `activity_reads_are_scoped` tests.
//!
//! The roles are made by `botd_ensure_*` functions that need `CREATEROLE`.
//! Where botd lacks it, the admin path works and an agent's question fails
//! with [`LogError::Unavailable`].

use std::fmt;

use botd_domain::ThreadId;

use crate::error::StoreError;

mod plan;
mod reader;
mod sql;

pub use reader::LogReader;

/// The longest a statement of a question may run, as PostgreSQL's
/// `statement_timeout`.
pub const STATEMENT_TIMEOUT_MS: u32 = 10_000;

/// The most bytes of rows an answer to a SQL statement holds. A larger one
/// fails with [`LogError::TooLarge`].
pub const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// Who is asking, which decides which rows the answer can hold.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Viewer {
    /// The user. Reads everything.
    Admin,
    /// A bot's agent. Reads the rows of the bot and of every bot in
    /// `oversees`, the whole set the bot reaches, which the caller works out.
    /// A bot is named by its id, which is what a step's `bot` holds.
    Bot { bot: String, oversees: Vec<String> },
    /// The agent of a thread. Reads that thread's rows, whether the thread
    /// belongs to a bot or is a session of its own: every step of a thread
    /// names the thread as its session.
    Session(ThreadId),
}

/// What a prune removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pruned {
    /// The steps deleted.
    pub steps: u64,
    /// The body files deleted, which no remaining step or event names. It
    /// counts the ones an earlier prune left as well.
    pub bodies: u64,
    /// The body files that could not be removed. They stay queued, and the
    /// next prune tries again.
    pub left: u64,
}

/// Why a question or a prune failed.
#[derive(Debug)]
pub enum LogError {
    /// The statement is not a plain query, or tried to write or to change
    /// its role. Nothing ran.
    NotReadOnly(String),
    /// The statement ran past [`STATEMENT_TIMEOUT_MS`] and was cancelled.
    TimedOut,
    /// A filter or a statement that is not valid, or an id that names no row
    /// or more than one. The message says which.
    Invalid(String),
    /// An agent's role has no login: the database does not let botd make
    /// roles, or would not let the login connect.
    Unavailable(String),
    /// The answer holds more than [`MAX_ANSWER_BYTES`].
    TooLarge,
    Storage(StoreError),
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReadOnly(why) | Self::Invalid(why) | Self::Unavailable(why) => {
                f.write_str(why)
            }
            Self::TimedOut => write!(
                f,
                "the query ran for more than {} seconds and was cancelled",
                STATEMENT_TIMEOUT_MS / 1000
            ),
            Self::TooLarge => write!(
                f,
                "the answer is larger than {} MiB; ask for fewer rows or columns",
                MAX_ANSWER_BYTES / (1024 * 1024)
            ),
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for LogError {
    fn from(e: StoreError) -> Self {
        Self::Storage(e)
    }
}

impl From<postgres::Error> for LogError {
    fn from(e: postgres::Error) -> Self {
        Self::Storage(e.into())
    }
}
