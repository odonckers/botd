//! Opening the database, committing batches and rebuilding read models.

use std::path::{Path, PathBuf};
use std::time::Duration;

use botd_domain::{
    CommandId, EVENT_SCHEMA_VERSION, Event, Ignored, LogId, ProjectStream, Sequence, StreamId,
    StreamVersion, ThreadStream, Timestamp,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::batch::{Batch, Committed, Decision, NewEffect, Outcome};
use crate::codec::{U64, json};
use crate::error::{CommitError, FormatPart, OpenError, StoreError};
use crate::read::{self, Reader, fold_stream};
use crate::schema::{
    META_EVENT_SCHEMA_VERSION, META_LOG_ID, META_READ_MODEL_VERSION, MIGRATIONS, READ_MODEL_TABLES,
    READ_MODEL_VERSION, SCHEMA_VERSION,
};
use crate::stream::Stream;
use crate::stream::sealed::StreamState as _;

/// How long a write waits for another connection's write to finish.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The size the WAL file is cut back to when SQLite restarts it. SQLite
/// checkpoints at about 4 MiB, so in steady use the WAL stays below this
/// and is never cut; after a long reader let it grow, it shrinks back.
const JOURNAL_SIZE_LIMIT: i64 = 8 * 1024 * 1024;

/// `store.durability`: when a commit is flushed to disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Durability {
    /// Left to the WAL checkpoint. Survives a process crash; a power loss
    /// can lose the last commits.
    Normal,
    /// Flushed before the commit returns, with `F_FULLFSYNC` on macOS.
    /// Survives power loss.
    #[default]
    Full,
}

/// The SQLite settings a store's connection is running with, read back from
/// SQLite itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SqliteSettings {
    pub journal_mode: String,
    /// 0 off, 1 normal, 2 full, 3 extra.
    pub synchronous: i64,
    pub fullfsync: bool,
    pub checkpoint_fullfsync: bool,
    pub busy_timeout_ms: i64,
    /// Bytes the WAL file is cut back to when it restarts.
    pub journal_size_limit: i64,
    /// 0 default, 1 file, 2 memory.
    pub temp_store: i64,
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

/// The event store: one SQLite connection that owns the database file.
///
/// Every method blocks. The engine calls it from one dedicated thread. A
/// second `Store` on the same file is safe: writes wait for each other, and
/// a commit checks the stream version inside its write transaction, so two
/// writers of one stream cannot both succeed. Nothing is cached between
/// transactions.
pub struct Store {
    db: Connection,
    log_id: LogId,
}

impl Store {
    /// Opens or creates the database at `path` with owner-only permissions,
    /// migrates its schema, and rebuilds the read models if they are behind.
    ///
    /// The caller holds the server lock beside the database while migrations
    /// may run.
    pub fn open(path: &Path, durability: Durability) -> Result<Self, OpenError> {
        create_owner_only(path)?;
        let mut db = Connection::open(path)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        check_not_newer(&db)?;
        let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if mode != "wal" {
            return Err(StoreError::corrupt(format!("journal mode is {mode}, not wal")).into());
        }
        let (synchronous, fullfsync) = match durability {
            Durability::Normal => ("NORMAL", "OFF"),
            Durability::Full => ("FULL", "ON"),
        };
        // `temp_store = MEMORY` keeps each savepoint's sub-journal in memory. Every
        // batch of `commit_group` runs in a savepoint, and with the default the
        // sub-journal is a temporary file: a group of 4 then committed at a quarter
        // of the speed. A sub-journal holds the pages one batch changed, and no
        // query here sorts outside an index, so the memory stays small.
        db.execute_batch(&format!(
            "PRAGMA synchronous = {synchronous};
             PRAGMA fullfsync = {fullfsync};
             PRAGMA checkpoint_fullfsync = {fullfsync};
             PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT};
             PRAGMA temp_store = MEMORY;"
        ))?;
        migrate(&mut db)?;
        let log_id = meta(&db, META_LOG_ID)?
            .ok_or_else(|| StoreError::corrupt("no log id"))?
            .parse::<LogId>()
            .map_err(|e| StoreError::corrupt(format!("log id: {e}")))?;
        let mut store = Self { db, log_id };
        if meta_version(&store.db, META_READ_MODEL_VERSION)? < READ_MODEL_VERSION {
            store.rebuild()?;
        }
        // A crash can leave a WAL as large as it ever grew.
        store.checkpoint_truncate()?;
        Ok(store)
    }

    pub const fn log_id(&self) -> LogId {
        self.log_id
    }

    pub fn settings(&self) -> Result<SqliteSettings, StoreError> {
        let pragma = |name: &str| -> rusqlite::Result<i64> {
            self.db
                .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        };
        Ok(SqliteSettings {
            journal_mode: self.db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?,
            synchronous: pragma("synchronous")?,
            fullfsync: pragma("fullfsync")? != 0,
            checkpoint_fullfsync: pragma("checkpoint_fullfsync")? != 0,
            busy_timeout_ms: pragma("busy_timeout")?,
            journal_size_limit: pragma("journal_size_limit")?,
            temp_store: pragma("temp_store")?,
        })
    }

    /// Copies the whole WAL into the database and empties the WAL file.
    /// Waits up to the busy timeout for readers on older snapshots, and
    /// leaves what they still need when they outlast it.
    fn checkpoint_truncate(&self) -> Result<(), StoreError> {
        self.db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Runs `f` against one consistent snapshot of the database.
    ///
    /// `f` runs inside a read transaction. While it is open the WAL cannot
    /// be checkpointed past its snapshot and grows with every commit, so `f`
    /// must be short: it must never wait on network I/O, a client or a lock.
    /// Read what is needed, return, and send it afterwards.
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let tx = self.db.unchecked_transaction()?;
        let out = f(&Reader { db: &tx })?;
        tx.commit()?;
        Ok(out)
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let committed = commit_batch(&tx, state, batch)?;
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
        let mut tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut results = Vec::with_capacity(batches.len());
        for (state, batch) in batches {
            // Dropping a savepoint rolls back what the batch wrote.
            let savepoint = tx.savepoint()?;
            match commit_batch(&savepoint, state, batch) {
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
        let changed = self
            .db
            .prepare_cached(
                "UPDATE pending_effects
                 SET attempts = attempts + 1, last_attempt_at = ?2, last_error = ?3
                 WHERE command_id = ?1",
            )?
            .execute(params![command.to_string(), at.0, error])?;
        Ok(changed == 1)
    }

    /// Drops every read-model table and replays the whole log into new ones
    /// with the domain reducers, in one transaction: a crash leaves the old
    /// read models. Holds one stream's state in memory at a time.
    pub fn rebuild(&mut self) -> Result<RebuildReport, StoreError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tables: Vec<String> = tx
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'rm\\_%' ESCAPE '\\'")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for table in tables {
            tx.execute_batch(&format!("DROP TABLE \"{table}\""))?;
        }
        tx.execute_batch(READ_MODEL_TABLES)?;
        let mut report = RebuildReport::default();
        let mut after = String::new();
        loop {
            let streams: Vec<String> = tx
                .prepare_cached(
                    "SELECT DISTINCT stream FROM events WHERE stream > ?1 ORDER BY stream LIMIT 256",
                )?
                .query_map(params![after], |r| r.get(0))?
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
                        let s = fold_stream(&tx, ProjectStream::new(p), &mut on_ignored)?;
                        s.write_all(&tx)?;
                        s.version()
                    }
                    StreamId::Thread(t) => {
                        let s = fold_stream(&tx, ThreadStream::new(t), &mut on_ignored)?;
                        s.write_all(&tx)?;
                        s.version()
                    }
                };
                report.streams += 1;
                report.events += version.0;
            }
        }
        set_meta(
            &tx,
            META_READ_MODEL_VERSION,
            &READ_MODEL_VERSION.to_string(),
        )?;
        tx.commit()?;
        // The rebuild rewrote every read-model page into the WAL.
        self.checkpoint_truncate()?;
        Ok(report)
    }
}

/// A read-only connection to a store's database, so snapshot reads do not
/// queue behind the writer's commits and flushes.
///
/// It opens a database [`Store::open`] has already created and migrated,
/// runs no migration, and cannot write. WAL mode lets it read while a commit
/// is in flight: each [`read`](Self::read) sees the last commit that
/// finished before it started. Open one per reading thread.
///
/// Each read checks that the database is still the one the handle opened:
/// that the path names the same file and the snapshot carries the same log
/// id. If another file was moved over the path, or the file now holds
/// another log, the read fails with [`ErrorKind::Replaced`](crate::ErrorKind::Replaced)
/// instead of returning rows from a log the caller does not know.
pub struct ReadHandle {
    db: Connection,
    log_id: LogId,
    path: PathBuf,
    file: Option<FileIdentity>,
}

/// The device and inode a path named when a handle opened it, where the
/// platform has them.
type FileIdentity = (u64, u64);

#[cfg(unix)]
fn file_identity(path: &Path) -> std::io::Result<Option<FileIdentity>> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path)?;
    Ok(Some((meta.dev(), meta.ino())))
}

#[cfg(not(unix))]
fn file_identity(_: &Path) -> std::io::Result<Option<FileIdentity>> {
    Ok(None)
}

impl ReadHandle {
    /// Opens the database at `path` read-only. Fails if it does not exist or
    /// its schema or read models are not the versions this build writes.
    pub fn open(path: &Path) -> Result<Self, OpenError> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        db.pragma_update(None, "query_only", true)?;
        check_not_newer(&db)?;
        let schema = user_version(&db)?;
        let read_models = meta_version(&db, META_READ_MODEL_VERSION)?;
        if schema != SCHEMA_VERSION || read_models != READ_MODEL_VERSION {
            return Err(StoreError::other(format!(
                "the database has schema {schema} and read models {read_models}, not \
                 {SCHEMA_VERSION} and {READ_MODEL_VERSION}; open it with Store::open first"
            ))
            .into());
        }
        let log_id = meta(&db, META_LOG_ID)?
            .ok_or_else(|| StoreError::corrupt("no log id"))?
            .parse::<LogId>()
            .map_err(|e| StoreError::corrupt(format!("log id: {e}")))?;
        let file = file_identity(path).map_err(StoreError::from)?;
        Ok(Self {
            db,
            log_id,
            path: path.to_owned(),
            file,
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
        match file_identity(&self.path) {
            Ok(file) if file == self.file => {}
            Ok(_) => return Err(StoreError::replaced()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(StoreError::replaced());
            }
            Err(e) => return Err(e.into()),
        }
        let tx = self.db.unchecked_transaction()?;
        let log_id = meta(&tx, META_LOG_ID)?;
        if log_id.as_deref() != Some(self.log_id.to_string().as_str()) {
            return Err(StoreError::replaced());
        }
        let out = f(&Reader { db: &tx })?;
        tx.commit()?;
        Ok(out)
    }
}

/// Checks and writes one batch inside the caller's transaction or savepoint.
/// On an error the caller rolls back what it wrote.
fn commit_batch<S: Stream>(
    db: &Connection,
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
            db.prepare_cached(
                "INSERT INTO command_receipts (command_id, stream, recorded_at, rejection)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                command,
                stream.to_string(),
                batch.recorded_at.0,
                json(&rejection)?
            ])?;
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
            state.write_changed(db, actual)?;
            let end = append_events(
                db,
                stream,
                actual,
                start,
                &command,
                batch.recorded_at,
                encoded,
            )?;
            add_effects(db, &command, batch.recorded_at, effects)?;
            Outcome::Accepted {
                events: Sequence(start)..Sequence(end),
            }
        }
    };
    db.prepare_cached("DELETE FROM pending_effects WHERE command_id = ?1")?
        .execute(params![command])?;
    Ok(Committed {
        state,
        outcome,
        duplicate: false,
    })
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
    db: &Connection,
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
        db.prepare_cached(
            "INSERT INTO events (sequence, stream, version, command_id, recorded_at,
                 schema_version, type, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute(params![
            U64(next),
            stream,
            U64(version),
            command,
            at.0,
            EVENT_SCHEMA_VERSION,
            kind,
            payload
        ])?;
        next += 1;
    }
    db.prepare_cached(
        "INSERT INTO command_receipts (command_id, stream, recorded_at, first_sequence,
             end_sequence)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![command, stream, at.0, U64(start), U64(next)])?;
    Ok(next)
}

/// Adds the pending effects an accepted batch owes.
fn add_effects(
    db: &Connection,
    source: &str,
    at: Timestamp,
    effects: Vec<NewEffect>,
) -> Result<(), CommitError> {
    for effect in effects {
        let id = effect.command.to_string();
        let taken: bool = db
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM command_receipts WHERE command_id = ?1)
                     OR EXISTS (SELECT 1 FROM pending_effects WHERE command_id = ?1)",
            )?
            .query_row(params![id], |r| r.get(0))?;
        if taken || id == source {
            return Err(CommitError::EffectIdTaken(effect.command));
        }
        db.prepare_cached(
            "INSERT INTO pending_effects (command_id, source_command, target, kind,
                 schema_version, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?
        .execute(params![
            id,
            source,
            effect.target.to_string(),
            effect.kind.0,
            effect.schema_version,
            json(&effect.payload)?,
            at.0
        ])?;
    }
    Ok(())
}

/// Applies the pending migrations in one transaction, stamping the log id
/// with the first.
fn migrate(db: &mut Connection) -> Result<(), StoreError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let from = user_version(&tx)?;
    let pending = MIGRATIONS
        .get(usize::try_from(from).unwrap_or(usize::MAX)..)
        .unwrap_or_default();
    for sql in pending {
        tx.execute_batch(sql)?;
    }
    if from == 0 {
        set_meta(&tx, META_LOG_ID, &Uuid::new_v4().to_string())?;
        set_meta(&tx, META_READ_MODEL_VERSION, "0")?;
    }
    if meta_version(&tx, META_EVENT_SCHEMA_VERSION)? < EVENT_SCHEMA_VERSION {
        set_meta(
            &tx,
            META_EVENT_SCHEMA_VERSION,
            &EVENT_SCHEMA_VERSION.to_string(),
        )?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

fn user_version(db: &Connection) -> rusqlite::Result<u32> {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
}

fn meta(db: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
        r.get(0)
    })
    .optional()
}

fn meta_version(db: &Connection, key: &str) -> Result<u32, StoreError> {
    meta(db, key)?.map_or(Ok(0), |v| {
        v.parse()
            .map_err(|e| StoreError::corrupt(format!("{key} `{v}`: {e}")))
    })
}

fn set_meta(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Refuses a database any of whose versions is newer than this build's.
fn check_not_newer(db: &Connection) -> Result<(), OpenError> {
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
    let schema = user_version(db)?;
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

/// Creates the database file readable and writable by its owner only, or
/// takes group and other access away from an existing one. SQLite gives the
/// WAL and shared-memory files the database file's permissions.
#[cfg(unix)]
fn create_owner_only(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let mut permissions = file.metadata()?.permissions();
    if permissions.mode() & 0o077 != 0 {
        permissions.set_mode(permissions.mode() & 0o700);
        file.set_permissions(permissions)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_owner_only(_: &Path) -> std::io::Result<()> {
    Ok(())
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
