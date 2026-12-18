//! The connection a [`Store`](crate::Store) or a [`ReadHandle`](crate::ReadHandle)
//! holds, and how it is opened again when the server closes it.

use botd_domain::LogId;
use postgres::{Client, IsolationLevel, Transaction};

use crate::codec::params;
use crate::error::StoreError;
use crate::meta::log_is;
use crate::read::Reader;
use crate::schema::{MAKE_WRITE_LOCK, WRITE_LOCK_DDL, WRITE_LOCK_TABLE};
use crate::target::Target;

/// The oldest PostgreSQL server the store runs on, as `server_version_num`.
const MIN_SERVER_VERSION: u32 = 160_000;

/// How long a statement waits for a lock another connection holds, before
/// it fails with [`ErrorKind::Busy`](crate::ErrorKind::Busy). Every write waits
/// for the write lock, so this is how long a writer waits for another writer.
/// Only a writer holds that lock: see [`WRITE_LOCK_TABLE`].
pub(crate) const LOCK_TIMEOUT: &str = "5s";

/// `store.durability`: when a commit is flushed to disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Durability {
    /// `synchronous_commit = off`: a commit returns before PostgreSQL has
    /// flushed it. Survives a process crash; an operating system crash or a
    /// power loss can lose the last commits, but never corrupts the log.
    Normal,
    /// `synchronous_commit = on`: flushed before the commit returns.
    /// Survives power loss.
    #[default]
    Full,
}

impl Durability {
    const fn synchronous_commit(self) -> &'static str {
        match self {
            Self::Normal => "off",
            Self::Full => "on",
        }
    }
}

/// A connection to the database and what it takes to open it again.
///
/// A connection that PostgreSQL or the network closed is opened again by the
/// next call, which checks that the database still holds the same log. The
/// call that found the connection broken fails with its storage error.
pub(crate) struct Connection {
    client: Client,
    target: Target,
    /// The durability a writer set on the session. A reader writes nothing
    /// and has none.
    durability: Option<Durability>,
    log_id: LogId,
}

impl Connection {
    pub(crate) fn new(
        client: Client,
        target: Target,
        durability: Option<Durability>,
        log_id: LogId,
    ) -> Self {
        Self {
            client,
            target,
            durability,
            log_id,
        }
    }

    pub(crate) const fn log_id(&self) -> LogId {
        self.log_id
    }

    /// The client, opened again first if it was closed.
    pub(crate) fn client(&mut self) -> Result<&mut Client, StoreError> {
        if self.client.is_closed() {
            let mut client = open(&self.target, self.durability)?;
            if !log_is(&mut client, self.log_id)? {
                return Err(StoreError::replaced());
            }
            self.client = client;
        }
        Ok(&mut self.client)
    }

    /// Runs `f` against one consistent snapshot of the database, in a
    /// `REPEATABLE READ` read-only transaction. With `verify_log`, the
    /// snapshot is first checked to hold the log this connection opened, and
    /// the read fails with [`ErrorKind::Replaced`](crate::ErrorKind::Replaced)
    /// if it does not.
    pub(crate) fn read<T>(
        &mut self,
        verify_log: bool,
        f: impl FnOnce(&mut Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let log_id = self.log_id;
        let mut tx = self
            .client()?
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()?;
        if verify_log && !log_is(&mut tx, log_id)? {
            return Err(StoreError::replaced());
        }
        let mut reader = Reader { tx };
        let out = f(&mut reader)?;
        reader.tx.commit()?;
        Ok(out)
    }

    /// Starts a write transaction: see [`begin_write`].
    pub(crate) fn begin_write(&mut self) -> Result<Transaction<'_>, StoreError> {
        begin_write(self.client()?)
    }
}

/// Opens a connection and sets the session up: the settings the store
/// relies on, `durability` for a writer, and a check that the server is new
/// enough.
pub(crate) fn open(target: &Target, durability: Option<Durability>) -> Result<Client, StoreError> {
    let mut client = target.connect()?;
    client.batch_execute(&format!(
        "SET search_path = public;
         SET lock_timeout = '{LOCK_TIMEOUT}';
         SET application_name = 'botd';"
    ))?;
    if let Some(durability) = durability {
        client.batch_execute(&format!(
            "SET synchronous_commit = {}",
            durability.synchronous_commit()
        ))?;
    }
    let version: i32 = client
        .query_one("SELECT current_setting('server_version_num')::integer", &[])?
        .try_get(0)?;
    if u32::try_from(version).unwrap_or_default() < MIN_SERVER_VERSION {
        return Err(StoreError::other(format!(
            "PostgreSQL 16 or newer is needed, and {target} is version {version}"
        )));
    }
    Ok(client)
}

/// Starts a write transaction and takes the write lock, the first thing
/// every write does. Once it holds the lock a writer sees every commit that
/// came before it, so it can number the next event with `max + 1`, and
/// sequences have no gaps and follow commit order. The lock lasts until the
/// transaction ends, and a wait for it gives up after [`LOCK_TIMEOUT`].
///
/// The lock is [`WRITE_LOCK_TABLE`], which no reader role may lock, so no
/// question an agent asks can hold a writer up.
pub(crate) fn begin_write(client: &mut Client) -> Result<Transaction<'_>, StoreError> {
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    lock_writes(&mut tx)?;
    Ok(tx)
}

/// Starts the write transaction a migration runs in, making the write lock
/// first if the database has none, which a database of an earlier build and
/// an empty one both lack.
///
/// Two opens of an empty database could both make the table, so the one
/// that finds it missing makes it under an advisory lock, in its own
/// transaction, which is the migration's: either the table and the schema
/// both commit or neither does. Once the table exists nothing takes the
/// advisory lock again, so a role that holds the key blocks no open of a
/// database that has been opened before. Reader roles are made after the
/// open that makes the table, so none can hold the key while it is missing.
pub(crate) fn begin_migration(client: &mut Client) -> Result<Transaction<'_>, StoreError> {
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    let made: bool = tx
        .query_one(
            "SELECT to_regclass($1) IS NOT NULL",
            params![format!("public.{WRITE_LOCK_TABLE}")],
        )?
        .try_get(0)?;
    if !made {
        tx.execute("SELECT pg_advisory_xact_lock($1)", params![MAKE_WRITE_LOCK])?;
        // The one that held the key first has committed the table by now, and
        // `IF NOT EXISTS` leaves it be.
        tx.batch_execute(WRITE_LOCK_DDL)?;
    }
    lock_writes(&mut tx)?;
    Ok(tx)
}

fn lock_writes(tx: &mut Transaction<'_>) -> Result<(), StoreError> {
    tx.batch_execute(&format!("LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE"))?;
    Ok(())
}
