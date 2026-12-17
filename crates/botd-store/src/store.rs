//! Opening the database, committing batches and rebuilding read models.

use std::cell::{RefCell, RefMut};

use botd_domain::{
    CommandId, EVENT_SCHEMA_VERSION, Event, Ignored, LogId, ProjectStream, Sequence, StreamId,
    StreamVersion, ThreadStream, Timestamp,
};
use postgres::{Client, GenericClient, IsolationLevel, Transaction};
use uuid::Uuid;

use crate::batch::{Batch, Committed, Decision, NewEffect, Outcome};
use crate::codec::{int, int4, json, params};
use crate::error::{CommitError, FormatPart, OpenError, StoreError};
use crate::read::{self, Reader, fold_stream};
use crate::schema::{
    META_EVENT_SCHEMA_VERSION, META_LOG_ID, META_READ_MODEL_VERSION, META_SCHEMA_VERSION,
    MIGRATIONS, READ_MODEL_TABLES, READ_MODEL_VERSION, SCHEMA_VERSION, WRITE_LOCK,
};
use crate::stream::Stream;
use crate::stream::sealed::StreamState as _;
use crate::target::Target;

/// The oldest PostgreSQL server the store runs on, as `server_version_num`.
const MIN_SERVER_VERSION: u32 = 160_000;

/// How long a statement waits for a lock another connection holds, before
/// it fails with [`ErrorKind::Busy`](crate::ErrorKind::Busy). Every write waits
/// for the write lock, so this is how long a writer waits for another writer.
const LOCK_TIMEOUT: &str = "5s";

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

/// The settings a store's connection is running with, read back from
/// PostgreSQL itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StoreSettings {
    /// `on` or `off`.
    pub synchronous_commit: String,
    pub lock_timeout_ms: i64,
    /// The server's `server_version_num`, such as 160004.
    pub server_version_num: u32,
}

/// What [`Store::rebuild`] replayed.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct RebuildReport {
    pub streams: u64,
    pub events: u64,
    /// Events the current reducer left out. A log this store wrote has none
    /// unless a later build changed a reducer.
    pub ignored: u64,
    pub first_ignored: Option<(Sequence, Ignored)>,
}

/// The event store: one PostgreSQL connection to the database.
///
/// Every method blocks. The engine calls it from one dedicated thread, which
/// must not be inside a Tokio runtime: the client runs its own. A second
/// `Store` on the same database is safe: every write takes the same advisory
/// lock first, so writers take turns, and a commit checks the stream version
/// inside its write transaction, so two writers of one stream cannot both
/// succeed. Nothing is cached between transactions.
///
/// A connection that PostgreSQL or the network closed is opened again by the
/// next call, which checks that the database still holds the same log. The
/// call that found the connection broken fails with its storage error.
pub struct Store {
    client: RefCell<Client>,
    link: Link,
    log_id: LogId,
}

/// What it takes to open the connection again.
struct Link {
    target: Target,
    synchronous_commit: &'static str,
}

impl Store {
    /// Opens the database `target` names, creating its tables if it has
    /// none, migrates its schema, and rebuilds the read models if they are
    /// behind. The database must exist.
    ///
    /// The caller holds the server lock while migrations may run.
    pub fn open(target: &Target, durability: Durability) -> Result<Self, OpenError> {
        let link = Link {
            target: target.clone(),
            synchronous_commit: durability.synchronous_commit(),
        };
        let mut client = link.connect()?;
        migrate(&mut client)?;
        let log_id = read_log_id(&mut client)?;
        let mut tx = begin_write(&mut client)?;
        if meta_version(&mut tx, META_READ_MODEL_VERSION)? < READ_MODEL_VERSION {
            rebuild_in(&mut tx)?;
        }
        tx.commit().map_err(StoreError::from)?;
        Ok(Self {
            client: RefCell::new(client),
            link,
            log_id,
        })
    }

    pub const fn log_id(&self) -> LogId {
        self.log_id
    }

    /// The connection, opened again first if it was closed.
    fn client(&self) -> Result<RefMut<'_, Client>, StoreError> {
        let mut client = self.client.borrow_mut();
        if client.is_closed() {
            *client = self.link.reconnect(self.log_id)?;
        }
        Ok(client)
    }

    pub fn settings(&self) -> Result<StoreSettings, StoreError> {
        let mut client = self.client()?;
        let row = client.query_one(
            "SELECT current_setting('synchronous_commit'),
                 (SELECT setting::bigint FROM pg_settings WHERE name = 'lock_timeout'),
                 current_setting('server_version_num')::integer",
            &[],
        )?;
        Ok(StoreSettings {
            synchronous_commit: row.try_get(0)?,
            lock_timeout_ms: row.try_get(1)?,
            server_version_num: u32::try_from(row.try_get::<_, i32>(2)?).unwrap_or_default(),
        })
    }

    /// Runs `f` against one consistent snapshot of the database.
    ///
    /// `f` runs inside a `REPEATABLE READ` read-only transaction. While it
    /// is open PostgreSQL cannot clean up rows it can still see, so `f` must
    /// be short: it must never wait on network I/O, a client or a lock. Read
    /// what is needed, return, and send it afterwards.
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut client = self.client()?;
        read_snapshot(&mut client, |_| Ok(()), f)
    }

    /// Commits one command's decision against `state`, the stream state it
    /// was decided against, in one transaction: the receipt, the events, the
    /// read-model rows they change, the effects they owe, and the removal of
    /// the pending effect this command carries out.
    ///
    /// A command id that already has a receipt for this stream writes
    /// nothing and returns the first outcome with `duplicate` set. On any
    /// error nothing is written and `state` is gone; reload it.
    pub fn commit<S: Stream>(
        &mut self,
        state: S,
        batch: Batch<S::Event>,
    ) -> Result<Committed<S>, CommitError> {
        let mut client = self.client()?;
        let mut tx = begin_write(&mut client)?;
        let committed = commit_batch(&mut tx, state, batch)?;
        tx.commit()?;
        Ok(committed)
    }

    /// Commits several independent batches in one transaction, so they share
    /// one flush to disk. Each batch is checked and written as
    /// [`commit`](Self::commit) would, in order, and stays atomic on its own:
    /// one that fails leaves no trace and does not stop the others. Batches
    /// may name the same stream; a later one is decided against the state
    /// the earlier ones lead to and fails its version check if they fail.
    ///
    /// Returns one result per batch, in order, once the transaction has
    /// committed. No result is a [`CommitError::Storage`]: a storage failure
    /// fails the whole group with an unknown outcome for every batch, and
    /// each is retried with its own command id.
    pub fn commit_group<S: Stream>(
        &mut self,
        batches: Vec<(S, Batch<S::Event>)>,
    ) -> Result<Vec<Result<Committed<S>, CommitError>>, StoreError> {
        let mut client = self.client()?;
        let mut tx = begin_write(&mut client)?;
        let mut results = Vec::with_capacity(batches.len());
        for (state, batch) in batches {
            // Dropping a savepoint rolls back what the batch wrote.
            let mut savepoint = tx.transaction()?;
            match commit_batch(&mut savepoint, state, batch) {
                Ok(committed) => {
                    savepoint.commit()?;
                    results.push(Ok(committed));
                }
                Err(CommitError::Storage(e)) => return Err(e),
                Err(refused) => results.push(Err(refused)),
            }
        }
        tx.commit()?;
        Ok(results)
    }

    /// Counts one attempt at a pending effect, with the error if it failed.
    /// Returns `false` when the effect is no longer pending.
    pub fn record_effect_attempt(
        &mut self,
        command: CommandId,
        at: Timestamp,
        error: Option<&str>,
    ) -> Result<bool, StoreError> {
        let changed = self.client()?.execute(
            "UPDATE pending_effects
             SET attempts = attempts + 1, last_attempt_at = $2, last_error = $3
             WHERE command_id = $1",
            params![command.to_string(), at.0, error],
        )?;
        Ok(changed == 1)
    }

    /// Drops every read-model table and replays the whole log into new ones
    /// with the domain reducers, in one transaction: a crash leaves the old
    /// read models. Holds one stream's state in memory at a time.
    pub fn rebuild(&mut self) -> Result<RebuildReport, StoreError> {
        let mut client = self.client()?;
        let mut tx = begin_write(&mut client)?;
        let report = rebuild_in(&mut tx)?;
        tx.commit()?;
        Ok(report)
    }
}

impl Link {
    /// Opens a connection and sets the session up: the settings the store
    /// relies on, and a check that the server is new enough.
    fn connect(&self) -> Result<Client, StoreError> {
        let mut client = self.target.connect()?;
        client.batch_execute(&format!(
            "SET search_path = public;
             SET synchronous_commit = {};
             SET lock_timeout = '{LOCK_TIMEOUT}';
             SET application_name = 'botd';",
            self.synchronous_commit
        ))?;
        let version: i32 = client
            .query_one("SELECT current_setting('server_version_num')::integer", &[])?
            .try_get(0)?;
        if u32::try_from(version).unwrap_or_default() < MIN_SERVER_VERSION {
            return Err(StoreError::other(format!(
                "PostgreSQL 16 or newer is needed, and {} is version {version}",
                self.target
            )));
        }
        Ok(client)
    }

    /// Opens the connection again, and checks that the database still holds
    /// the log the caller opened.
    fn reconnect(&self, log_id: LogId) -> Result<Client, StoreError> {
        let mut client = self.connect()?;
        if !log_is(&mut client, log_id)? {
            return Err(StoreError::replaced());
        }
        Ok(client)
    }
}

/// A connection to a store's database that only reads, so snapshot reads do
/// not wait behind anything the writer holds.
///
/// It opens a database [`Store::open`] has already created and migrated,
/// runs no migration, and cannot write. PostgreSQL's snapshots let it read
/// while a commit is in flight: each [`read`](Self::read) sees the last
/// commit that finished before it started. Open one per reading thread.
///
/// Each read checks that the database still holds the log the handle
/// opened, by its log id. If the database was dropped and made again, or
/// another log now fills it, the read fails with
/// [`ErrorKind::Replaced`](crate::ErrorKind::Replaced) instead of returning
/// rows from a log the caller does not know. A connection that was closed is
/// opened again by the next read.
pub struct ReadHandle {
    client: RefCell<Client>,
    link: Link,
    log_id: LogId,
}

impl ReadHandle {
    /// Opens the database `target` names. Fails if it has no store, or its
    /// schema or read models are not the versions this build writes.
    pub fn open(target: &Target) -> Result<Self, OpenError> {
        let link = Link {
            target: target.clone(),
            synchronous_commit: Durability::Normal.synchronous_commit(),
        };
        let mut client = link.connect()?;
        check_not_newer(&mut client)?;
        let schema = schema_version(&mut client)?;
        let read_models = if schema == 0 {
            0
        } else {
            meta_version(&mut client, META_READ_MODEL_VERSION)?
        };
        if schema != SCHEMA_VERSION || read_models != READ_MODEL_VERSION {
            return Err(StoreError::other(format!(
                "the database has schema {schema} and read models {read_models}, not \
                 {SCHEMA_VERSION} and {READ_MODEL_VERSION}; open it with Store::open first"
            ))
            .into());
        }
        let log_id = read_log_id(&mut client)?;
        Ok(Self {
            client: RefCell::new(client),
            link,
            log_id,
        })
    }

    pub const fn log_id(&self) -> LogId {
        self.log_id
    }

    /// Runs `f` against one consistent snapshot, under the same rules as
    /// [`Store::read`]: `f` must be short and never wait on network I/O.
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut client = self.client.borrow_mut();
        if client.is_closed() {
            *client = self.link.reconnect(self.log_id)?;
        }
        let log_id = self.log_id;
        read_snapshot(
            &mut client,
            |tx| {
                if log_is(tx, log_id)? {
                    Ok(())
                } else {
                    Err(StoreError::replaced())
                }
            },
            f,
        )
    }
}

/// Runs `check`, then `f`, in one read-only transaction on one snapshot.
fn read_snapshot<T>(
    client: &mut Client,
    check: impl FnOnce(&mut Transaction<'_>) -> Result<(), StoreError>,
    f: impl FnOnce(&Reader<'_>) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()?;
    check(&mut tx)?;
    let reader = Reader {
        db: RefCell::new(tx),
    };
    let out = f(&reader)?;
    reader.db.into_inner().commit()?;
    Ok(out)
}

/// Starts a write transaction and takes the write lock, the first thing
/// every write does. Once it holds the lock a writer sees every commit that
/// came before it, so it can number the next event with `max + 1`, and
/// sequences have no gaps and follow commit order. The lock lasts until the
/// transaction ends, and a wait for it gives up after [`LOCK_TIMEOUT`].
fn begin_write(client: &mut Client) -> Result<Transaction<'_>, StoreError> {
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    tx.execute("SELECT pg_advisory_xact_lock($1)", params![WRITE_LOCK])?;
    Ok(tx)
}

/// Drops every read-model table and replays the log into new ones, in the
/// caller's write transaction.
fn rebuild_in(tx: &mut Transaction<'_>) -> Result<RebuildReport, StoreError> {
    let tables = tx.query(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND tablename LIKE 'rm\\_%'",
        &[],
    )?;
    for table in tables {
        let name: String = table.try_get(0)?;
        tx.batch_execute(&format!("DROP TABLE \"{name}\""))?;
    }
    tx.batch_execute(READ_MODEL_TABLES)?;
    let mut report = RebuildReport::default();
    let mut after = String::new();
    loop {
        let streams: Vec<String> = tx
            .query(
                "SELECT stream FROM events WHERE stream > $1
                 GROUP BY stream ORDER BY stream LIMIT 256",
                params![after],
            )?
            .iter()
            .map(|row| row.try_get(0))
            .collect::<Result<_, _>>()?;
        let Some(last) = streams.last() else { break };
        after.clone_from(last);
        for stream in streams {
            let id: StreamId = stream
                .parse()
                .map_err(|e| StoreError::corrupt(format!("stream {stream}: {e}")))?;
            let mut on_ignored = |sequence, reason| {
                report.ignored += 1;
                report.first_ignored.get_or_insert((sequence, reason));
            };
            let version = match id {
                StreamId::Project(p) => {
                    let s = fold_stream(tx, ProjectStream::new(p), &mut on_ignored)?;
                    s.write_all(tx)?;
                    s.version()
                }
                StreamId::Thread(t) => {
                    let s = fold_stream(tx, ThreadStream::new(t), &mut on_ignored)?;
                    s.write_all(tx)?;
                    s.version()
                }
            };
            report.streams += 1;
            report.events += version.0;
        }
    }
    set_meta(tx, META_READ_MODEL_VERSION, &READ_MODEL_VERSION.to_string())?;
    Ok(report)
}

/// Checks and writes one batch inside the caller's transaction or savepoint.
/// On an error the caller rolls back what it wrote.
fn commit_batch<S: Stream>(
    db: &mut Transaction<'_>,
    mut state: S,
    batch: Batch<S::Event>,
) -> Result<Committed<S>, CommitError> {
    let stream = state.stream_id();
    if let Some(receipt) = read::receipt(db, batch.command)? {
        if receipt.stream != stream {
            return Err(CommitError::CommandIdTaken {
                command: batch.command,
                stream: receipt.stream,
            });
        }
        return Ok(Committed {
            state,
            outcome: receipt.outcome,
            duplicate: true,
        });
    }
    let actual = read::stream_version(db, stream)?;
    if actual != state.version() {
        return Err(CommitError::VersionConflict {
            stream,
            expected: state.version(),
            actual,
        });
    }
    let start = read::high_water(db)?.map_or(1, |s| s.0 + 1);
    let command = batch.command.to_string();
    let outcome = match batch.decision {
        Decision::Reject(rejection) => {
            db.execute(
                "INSERT INTO command_receipts (command_id, stream, recorded_at, rejection)
                 VALUES ($1, $2, $3, $4)",
                params![
                    command,
                    stream.to_string(),
                    batch.recorded_at.0,
                    json(&rejection)?
                ],
            )?;
            Outcome::Rejected(rejection)
        }
        Decision::Accept { events, effects } => {
            for (index, event) in events.iter().enumerate() {
                state
                    .fold(event, batch.recorded_at)
                    .map_err(|reason| CommitError::Ignored { index, reason })?;
            }
            let encoded = events
                .into_iter()
                .enumerate()
                .map(|(index, event)| encode(&state.wrap(event), index))
                .collect::<Result<Vec<_>, _>>()?;
            state
                .write_changed(db, actual)
                .map_err(|e| refuse_bad_value(e.into()))?;
            let end = append_events(
                db,
                stream,
                actual,
                start,
                &command,
                batch.recorded_at,
                encoded,
            )
            .map_err(refuse_bad_value)?;
            add_effects(db, &command, batch.recorded_at, effects).map_err(refuse_bad_value)?;
            Outcome::Accepted {
                events: Sequence(start)..Sequence(end),
            }
        }
    };
    db.execute(
        "DELETE FROM pending_effects WHERE command_id = $1",
        params![command],
    )?;
    Ok(Committed {
        state,
        outcome,
        duplicate: false,
    })
}

/// PostgreSQL refuses some values as data: text with a NUL in it, which no
/// text column holds. That is the batch's fault, not the storage's, and a
/// retry fails the same way.
fn refuse_bad_value(error: CommitError) -> CommitError {
    match error {
        CommitError::Storage(e) if e.is_bad_value() => CommitError::Unencodable {
            index: 0,
            reason: e.to_string(),
        },
        other => other,
    }
}

/// An event's `type` and payload text, or why it cannot be stored.
fn encode(event: &Event, index: usize) -> Result<(String, String), CommitError> {
    let unencodable = |reason: String| CommitError::Unencodable { index, reason };
    let payload = event.encode().map_err(|e| unencodable(e.to_string()))?;
    let kind = event_type(&payload).map_err(unencodable)?;
    let text = serde_json::to_string(&payload).map_err(|e| unencodable(e.to_string()))?;
    Ok((kind, text))
}

/// The payload's `type`, which every stored event must name.
fn event_type(payload: &serde_json::Value) -> Result<String, String> {
    match payload.get("type").and_then(serde_json::Value::as_str) {
        Some(kind) if !kind.is_empty() => Ok(kind.to_owned()),
        _ => Err(format!("the payload names no type: {payload}")),
    }
}

/// Inserts the encoded events of an accepted batch from sequence `start` and
/// its receipt, and returns the sequence after the last event.
fn append_events(
    db: &mut Transaction<'_>,
    stream: StreamId,
    from: StreamVersion,
    start: u64,
    command: &str,
    at: Timestamp,
    events: Vec<(String, String)>,
) -> Result<u64, CommitError> {
    let stream = stream.to_string();
    let mut next = start;
    for (version, (kind, payload)) in (from.0 + 1..).zip(events) {
        db.execute(
            "INSERT INTO events (sequence, stream, version, command_id, recorded_at,
                 schema_version, type, payload)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            params![
                int(next)?,
                stream,
                int(version)?,
                command,
                at.0,
                int4(EVENT_SCHEMA_VERSION)?,
                kind,
                payload
            ],
        )?;
        next += 1;
    }
    db.execute(
        "INSERT INTO command_receipts (command_id, stream, recorded_at, first_sequence,
             end_sequence)
         VALUES ($1, $2, $3, $4, $5)",
        params![command, stream, at.0, int(start)?, int(next)?],
    )?;
    Ok(next)
}

/// Adds the pending effects an accepted batch owes.
fn add_effects(
    db: &mut Transaction<'_>,
    source: &str,
    at: Timestamp,
    effects: Vec<NewEffect>,
) -> Result<(), CommitError> {
    for effect in effects {
        let id = effect.command.to_string();
        let taken: bool = db
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM command_receipts WHERE command_id = $1)
                     OR EXISTS (SELECT 1 FROM pending_effects WHERE command_id = $1)",
                params![id],
            )?
            .try_get(0)?;
        if taken || id == source {
            return Err(CommitError::EffectIdTaken(effect.command));
        }
        db.execute(
            "INSERT INTO pending_effects (command_id, source_command, target, kind,
                 schema_version, payload, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            params![
                id,
                source,
                effect.target.to_string(),
                effect.kind.0,
                int4(effect.schema_version)?,
                json(&effect.payload)?,
                at.0
            ],
        )?;
    }
    Ok(())
}

/// Applies the pending migrations in one transaction, stamping the log id
/// with the first. Refuses a database any of whose versions is newer than
/// this build's before it changes anything.
fn migrate(client: &mut Client) -> Result<(), OpenError> {
    let mut tx = begin_write(client)?;
    check_not_newer(&mut tx)?;
    let from = schema_version(&mut tx)?;
    let pending = MIGRATIONS
        .get(usize::try_from(from).unwrap_or(usize::MAX)..)
        .unwrap_or_default();
    for sql in pending {
        tx.batch_execute(sql).map_err(StoreError::from)?;
    }
    if from == 0 {
        set_meta(&mut tx, META_LOG_ID, &Uuid::new_v4().to_string())?;
        set_meta(&mut tx, META_READ_MODEL_VERSION, "0")?;
    }
    if meta_version(&mut tx, META_EVENT_SCHEMA_VERSION)? < EVENT_SCHEMA_VERSION {
        set_meta(
            &mut tx,
            META_EVENT_SCHEMA_VERSION,
            &EVENT_SCHEMA_VERSION.to_string(),
        )?;
    }
    set_meta(&mut tx, META_SCHEMA_VERSION, &SCHEMA_VERSION.to_string())?;
    tx.commit().map_err(StoreError::from)?;
    Ok(())
}

/// The version of the durable tables, 0 for a database with none.
fn schema_version(db: &mut impl GenericClient) -> Result<u32, StoreError> {
    let has_meta: bool = db
        .query_one("SELECT to_regclass('public.meta') IS NOT NULL", &[])?
        .try_get(0)?;
    if !has_meta {
        return Ok(0);
    }
    let Some(version) = meta(db, META_SCHEMA_VERSION)? else {
        return Err(StoreError::corrupt("the meta table has no schema version"));
    };
    version
        .parse()
        .map_err(|e| StoreError::corrupt(format!("schema version `{version}`: {e}")))
}

fn meta(db: &mut impl GenericClient, key: &str) -> Result<Option<String>, StoreError> {
    let row = db.query_opt("SELECT value FROM meta WHERE key = $1", params![key])?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

fn meta_version(db: &mut impl GenericClient, key: &str) -> Result<u32, StoreError> {
    meta(db, key)?.map_or(Ok(0), |v| {
        v.parse()
            .map_err(|e| StoreError::corrupt(format!("{key} `{v}`: {e}")))
    })
}

fn set_meta(db: &mut impl GenericClient, key: &str, value: &str) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO meta (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        params![key, value],
    )?;
    Ok(())
}

/// The log id the database holds.
fn read_log_id(db: &mut impl GenericClient) -> Result<LogId, StoreError> {
    meta(db, META_LOG_ID)?
        .ok_or_else(|| StoreError::corrupt("no log id"))?
        .parse::<LogId>()
        .map_err(|e| StoreError::corrupt(format!("log id: {e}")))
}

/// Whether the database holds the log `expected`. A database with no `meta`
/// table at all, such as one made again empty, does not.
fn log_is(db: &mut impl GenericClient, expected: LogId) -> Result<bool, StoreError> {
    match meta(db, META_LOG_ID) {
        Ok(found) => Ok(found.as_deref() == Some(expected.to_string().as_str())),
        Err(e) if e.is_undefined_table() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Refuses a database any of whose versions is newer than this build's.
fn check_not_newer(db: &mut impl GenericClient) -> Result<(), OpenError> {
    let newer = |part, found: u32, supported: u32| {
        if found > supported {
            Err(OpenError::NewerDatabase {
                part,
                found,
                supported,
            })
        } else {
            Ok(())
        }
    };
    let schema = schema_version(db)?;
    newer(FormatPart::Schema, schema, SCHEMA_VERSION)?;
    if schema == 0 {
        return Ok(());
    }
    newer(
        FormatPart::ReadModels,
        meta_version(db, META_READ_MODEL_VERSION)?,
        READ_MODEL_VERSION,
    )?;
    newer(
        FormatPart::Events,
        meta_version(db, META_EVENT_SCHEMA_VERSION)?,
        EVENT_SCHEMA_VERSION,
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::event_type;

    #[test]
    fn a_payload_without_a_type_is_refused() {
        assert_eq!(
            event_type(&json!({"type": "turn_queued"})).as_deref(),
            Ok("turn_queued")
        );
        for payload in [
            json!({"turn": "x"}),
            json!({"type": ""}),
            json!({"type": 3}),
            json!("x"),
        ] {
            assert!(event_type(&payload).is_err(), "{payload}");
        }
    }
}
