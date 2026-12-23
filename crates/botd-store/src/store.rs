//! Opening the database, committing batches and rebuilding read models.
mod peer;
pub use peer::{PeerBinding, PeerCommitError, PeerSource, PeerTask};

use std::path::Path;

use botd_domain::{
    BotStream, CommandId, EVENT_SCHEMA_VERSION, Event, Ignored, LogId, Origin, ProjectStream,
    Sequence, StreamId, StreamVersion, ThreadStream, Timestamp,
};
use postgres::{Client, Transaction};
use uuid::Uuid;

use crate::activity::{self, StepSink};
use crate::batch::{Batch, Committed, Decision, NewEffect, Outcome};
use crate::codec::{int, int4, json, params};
use crate::connection::{self, Connection, Durability, begin_migration, begin_write};
use crate::error::{CommitError, OpenError, StoreError};
use crate::import::{self, Imported};
use crate::meta::{check_not_newer, meta_version, read_log_id, schema_version, set_meta};
use crate::read::{self, Reader, fold_stream};
use crate::schema::{
    HARDENING, META_EVENT_SCHEMA_VERSION, META_LOG_ID, META_READ_MODEL_VERSION,
    META_SCHEMA_VERSION, MIGRATIONS, READ_MODEL_TABLES, READ_MODEL_VERSION, SCHEMA_VERSION,
};
use crate::stream::sealed::StreamState as _;
use crate::stream::{self, Stream};
use crate::target::Target;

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
/// Every method blocks. The engine calls it from one dedicated thread. A
/// second `Store` on the same database is safe: every write locks the same
/// table first, so writers take turns, and a commit checks the
/// stream version inside its write transaction, so two writers of one
/// stream cannot both succeed. Nothing is cached between transactions.
pub struct Store {
    conn: Connection,
    imported: Option<Imported>,
    /// Where the steps of a batch go: [`Batch::steps`].
    sink: StepSink,
}

impl Store {
    /// Opens the database `target` names, creating its tables if it has
    /// none, migrates its schema, and rebuilds the read models if they are
    /// behind. The database must exist.
    ///
    /// The caller holds the server lock while migrations may run.
    pub fn open(target: &Target, durability: Durability) -> Result<Self, OpenError> {
        Self::open_inner(target, durability, None)
    }

    /// Does what [`open`](Self::open) does, and first imports the SQLite
    /// `botd.db` of botd before 0.2, if the file is at `legacy` and the
    /// database holds no log yet. The import and the rebuild after it are
    /// one transaction, so a failure leaves the database as it was. A
    /// database that holds a log is never imported into, and the file is
    /// never changed. See [`imported`](Self::imported) for what happened.
    pub fn open_importing(
        target: &Target,
        durability: Durability,
        legacy: &Path,
    ) -> Result<Self, OpenError> {
        Self::open_inner(target, durability, Some(legacy))
    }

    fn open_inner(
        target: &Target,
        durability: Durability,
        legacy: Option<&Path>,
    ) -> Result<Self, OpenError> {
        let mut client = connection::open(target, Some(durability))?;
        migrate(&mut client)?;
        let mut tx = begin_write(&mut client)?;
        let imported = match legacy {
            Some(path) => import::run(&mut tx, path)?,
            None => None,
        };
        // An import brings events the read models have never seen, even into
        // a database whose read models are already of the current version.
        if imported.is_some()
            || meta_version(&mut tx, META_READ_MODEL_VERSION)? < READ_MODEL_VERSION
        {
            rebuild_in(&mut tx).map_err(|error| match legacy {
                Some(path) if imported.is_some() => import::after_copy(path, error),
                _ => error.into(),
            })?;
        }
        let log_id = read_log_id(&mut tx)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(Self {
            conn: Connection::new(client, target.clone(), Some(durability), log_id),
            imported,
            sink: StepSink::inline_only(),
        })
    }

    /// Sets where a batch's steps go and when a body is too large to keep in
    /// its row. Until it is called every body stays in its row.
    pub fn set_step_sink(&mut self, sink: StepSink) {
        self.sink = sink;
    }

    /// What [`open_importing`](Self::open_importing) copied from `botd.db`
    /// when it opened this store, or `None` if it copied nothing.
    pub const fn imported(&self) -> Option<&Imported> {
        self.imported.as_ref()
    }

    pub const fn log_id(&self) -> LogId {
        self.conn.log_id()
    }

    pub fn settings(&mut self) -> Result<StoreSettings, StoreError> {
        let row = self.conn.client()?.query_one(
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
        &mut self,
        f: impl FnOnce(&mut Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.conn.read(false, f)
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
        let mut tx = self.conn.begin_write()?;
        let committed = commit_local(&mut tx, &self.sink, state, batch)?;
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
        let mut tx = self.conn.begin_write()?;
        let mut results = Vec::with_capacity(batches.len());
        for (state, batch) in batches {
            // Dropping a savepoint rolls back what the batch wrote.
            let mut savepoint = tx.transaction()?;
            match commit_local(&mut savepoint, &self.sink, state, batch) {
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

    /// Commit an audit step before the caller settles its effect. Unlike
    /// queued activity, a refused insert must reach the caller as an error.
    pub fn commit_audit(&mut self, step: activity::PreparedStep) -> Result<(), StoreError> {
        let mut tx = self.conn.begin_write()?;
        if activity::insert(&mut tx, &self.sink, &[step])? != 1 {
            return Err(StoreError::other("audit step was not inserted"));
        }
        tx.commit()?;
        Ok(())
    }

    /// Counts one attempt at a pending effect, with the error if it failed.
    /// Returns `false` when the effect is no longer pending.
    pub fn record_effect_attempt(
        &mut self,
        command: CommandId,
        at: Timestamp,
        error: Option<&str>,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.client()?.execute(
            "UPDATE pending_effects
             SET attempts = attempts + 1, last_attempt_at = $2, last_error = $3
             WHERE command_id = $1",
            params![command.to_string(), at.0, error],
        )?;
        Ok(changed == 1)
    }

    /// Start an attempt unless an earlier one still has an unknown outcome.
    /// Check even when this attempt would not need its own marker.
    pub fn claim_effect_attempt(
        &mut self,
        command: CommandId,
        at: Timestamp,
        marker: &str,
        mark: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.client()?.execute(
            "UPDATE pending_effects
             SET attempts = attempts + 1, last_attempt_at = $2, last_error = $4
             WHERE command_id = $1 AND last_error IS DISTINCT FROM $3",
            params![command.to_string(), at.0, marker, mark.then_some(marker)],
        )?;
        Ok(changed == 1)
    }

    /// Clears a matching attempt error without counting another attempt.
    /// A missing effect or a different error leaves the row untouched.
    pub fn clear_effect_error(
        &mut self,
        command: CommandId,
        expected: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.client()?.execute(
            "UPDATE pending_effects SET last_error = NULL
             WHERE command_id = $1 AND last_error = $2",
            params![command.to_string(), expected],
        )?;
        Ok(changed == 1)
    }

    /// Drops every read-model table and replays the whole log into new ones
    /// with the domain reducers, in one transaction: a crash leaves the old
    /// read models. Holds one stream's state in memory at a time.
    pub fn rebuild(&mut self) -> Result<RebuildReport, StoreError> {
        let mut tx = self.conn.begin_write()?;
        let report = rebuild_in(&mut tx)?;
        tx.commit()?;
        Ok(report)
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
/// rows from a log the caller does not know.
pub struct ReadHandle {
    conn: Connection,
}

impl ReadHandle {
    /// Opens the database `target` names. Fails if it has no store, or its
    /// schema or read models are not the versions this build writes.
    pub fn open(target: &Target) -> Result<Self, OpenError> {
        let mut client = connection::open(target, None)?;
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
            conn: Connection::new(client, target.clone(), None, log_id),
        })
    }

    pub const fn log_id(&self) -> LogId {
        self.conn.log_id()
    }

    /// Runs `f` against one consistent snapshot, under the same rules as
    /// [`Store::read`]: `f` must be short and never wait on network I/O.
    pub fn read<T>(
        &mut self,
        f: impl FnOnce(&mut Reader<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.conn.read(true, f)
    }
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
                StreamId::Bot(b) => {
                    let s = fold_stream(tx, BotStream::new(b), &mut on_ignored)?;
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
fn commit_local<S: Stream>(
    db: &mut Transaction<'_>,
    sink: &StepSink,
    state: S,
    batch: Batch<S::Event>,
) -> Result<Committed<S>, CommitError> {
    if matches!(state.stream_id(), StreamId::Bot(_))
        && batch.origin.carries_foreign_work()
        && let Decision::Accept { events, .. } = &batch.decision
        && let Some(index) = events.iter().position(|event| {
            matches!(
                state.wrap(event.clone()),
                Event::Bot {
                    event: botd_domain::BotEvent::TaskSubmitted { .. },
                    ..
                }
            )
        })
    {
        return Err(CommitError::Unencodable {
            index,
            reason: "foreign task requires a peer receipt".into(),
        });
    }
    commit_batch(db, sink, state, batch)
}

fn commit_batch<S: Stream>(
    db: &mut Transaction<'_>,
    sink: &StepSink,
    mut state: S,
    batch: Batch<S::Event>,
) -> Result<Committed<S>, CommitError> {
    let stream = state.stream_id();
    if let Some(receipt) = read::receipt(db, batch.command)? {
        // Peer retries have their own guarded lookup. A local command must
        // never take the ordinary same-stream shortcut for that receipt.
        if receipt.stream != stream
            || (matches!(stream, StreamId::Bot(_))
                && db
                    .query_opt(
                        "SELECT 1 FROM peer_receipts WHERE local_command = $1",
                        params![batch.command.to_string()],
                    )?
                    .is_some())
        {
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
            check_effects(&effects)?;
            state.write_changed(db, actual)?;
            let end = append_events(
                db,
                &Append {
                    stream,
                    after: actual,
                    start,
                    command: &command,
                    at: batch.recorded_at,
                    origin: &batch.origin,
                },
                encoded,
            )?;
            add_effects(db, &command, batch.recorded_at, effects)?;
            Outcome::Accepted {
                events: Sequence(start)..Sequence(end),
            }
        }
    };
    db.execute(
        "DELETE FROM pending_effects WHERE command_id = $1",
        params![command],
    )?;
    write_steps(db, sink, &batch.steps)?;
    Ok(Committed {
        state,
        outcome,
        duplicate: false,
    })
}

/// Writes the steps that belong to a command, in the command's transaction.
/// A step the database refuses for what it holds is left out: the record
/// never fails the work. A connection that broke fails the commit, as
/// anything would.
fn write_steps(
    db: &mut Transaction<'_>,
    sink: &StepSink,
    steps: &[activity::PreparedStep],
) -> Result<(), StoreError> {
    if steps.is_empty() {
        return Ok(());
    }
    // A refused statement aborts its transaction, so it runs in a savepoint
    // that rolls back alone.
    let mut savepoint = db.transaction()?;
    match activity::insert(&mut savepoint, sink, steps) {
        Ok(_) => savepoint.commit()?,
        Err(e) if e.is_transient() => return Err(e),
        // Dropping the savepoint rolls the steps back.
        Err(_) => {}
    }
    Ok(())
}

/// An event's `type` and payload text, or why it cannot be stored.
fn encode(event: &Event, index: usize) -> Result<(String, String), CommitError> {
    let unencodable = |reason: String| CommitError::Unencodable { index, reason };
    if let Some((field, _)) = stream::column_text(event)
        .into_iter()
        .find(|(_, text)| text.contains('\0'))
    {
        return Err(unencodable(nul_in(field)));
    }
    let payload = event.encode().map_err(|e| unencodable(e.to_string()))?;
    let kind = event_type(&payload).map_err(unencodable)?;
    let text = serde_json::to_string(&payload).map_err(|e| unencodable(e.to_string()))?;
    Ok((kind, text))
}

/// Refuses an effect whose text PostgreSQL could not keep. Its payload is
/// JSON text, which escapes a NUL; its kind is a column of its own.
fn check_effects(effects: &[NewEffect]) -> Result<(), CommitError> {
    match effects
        .iter()
        .position(|effect| effect.kind.0.contains('\0'))
    {
        Some(index) => Err(CommitError::UnencodableEffect {
            index,
            reason: nul_in("kind"),
        }),
        None => Ok(()),
    }
}

fn nul_in(field: &str) -> String {
    format!("the {field} holds a NUL character, which PostgreSQL cannot store in text")
}

/// The payload's `type`, which every stored event must name.
fn event_type(payload: &serde_json::Value) -> Result<String, String> {
    match payload.get("type").and_then(serde_json::Value::as_str) {
        Some(kind) if !kind.is_empty() => Ok(kind.to_owned()),
        _ => Err(format!("the payload names no type: {payload}")),
    }
}

/// Where an accepted batch's events go and what every one of them carries:
/// the batch's command, time and origin.
struct Append<'a> {
    stream: StreamId,
    /// The version the stream is at, after which the events go.
    after: StreamVersion,
    /// The sequence of the first event.
    start: u64,
    command: &'a str,
    at: Timestamp,
    origin: &'a Origin,
}

/// Inserts the encoded events of an accepted batch and its receipt, and
/// returns the sequence after the last event.
fn append_events(
    db: &mut Transaction<'_>,
    put: &Append<'_>,
    events: Vec<(String, String)>,
) -> Result<u64, CommitError> {
    let (stream, command, at) = (put.stream.to_string(), put.command, put.at);
    let origin = json(put.origin)?;
    let mut next = put.start;
    for (version, (kind, payload)) in (put.after.0 + 1..).zip(events) {
        db.execute(
            "INSERT INTO events (sequence, stream, version, command_id, recorded_at,
                 schema_version, type, payload, origin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::text::jsonb)",
            params![
                int(next)?,
                stream,
                int(version)?,
                command,
                at.0,
                int4(EVENT_SCHEMA_VERSION)?,
                kind,
                payload,
                origin
            ],
        )?;
        next += 1;
    }
    db.execute(
        "INSERT INTO command_receipts (command_id, stream, recorded_at, first_sequence,
             end_sequence)
         VALUES ($1, $2, $3, $4, $5)",
        params![command, stream, at.0, int(put.start)?, int(next)?],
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
                 schema_version, payload, created_at, origin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::jsonb)",
            params![
                id,
                source,
                effect.target.to_string(),
                effect.kind.0,
                int4(effect.schema_version)?,
                json(&effect.payload)?,
                at.0,
                json(&effect.origin)?
            ],
        )?;
    }
    Ok(())
}

/// Applies the pending migrations in one transaction, stamping the log id
/// with the first, and then [`HARDENING`]. Refuses a database any of whose versions is newer than
/// this build's before it changes anything.
fn migrate(client: &mut Client) -> Result<(), OpenError> {
    let mut tx = begin_migration(client)?;
    check_not_newer(&mut tx)?;
    let from = schema_version(&mut tx)?;
    let pending = MIGRATIONS
        .get(usize::try_from(from).unwrap_or(usize::MAX)..)
        .unwrap_or_default();
    for sql in pending {
        tx.batch_execute(sql).map_err(StoreError::from)?;
    }
    // Every open, not only the one that migrates: see `HARDENING`.
    tx.batch_execute(HARDENING).map_err(StoreError::from)?;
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
