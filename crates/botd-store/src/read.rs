//! Reads, all inside one read transaction, all bounded.

use botd_domain::{
    CommandId, Event, ItemContent, ItemId, ItemResult, ItemStatus, ModelSelection, PermissionMode,
    ProjectId, ProviderInstanceId, RecordedEvent, RequestDetails, RequestId, RequestResolution,
    Sequence, StreamId, StreamVersion, ThreadId, ThreadOrigin, Timestamp, Tools, TurnCheckpoint,
    TurnId, TurnOutcome, TurnPhase, TurnSettings, Usage,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::batch::{EffectKind, EffectPosition, Outcome, PendingEffect, Receipt};
use crate::codec::{StoredContent, U64, from_json, from_opt_json, int, parse, untag};
use crate::error::StoreError;
use crate::stream::Stream;

/// The most rows one paged read returns. A larger `limit` is cut to this.
pub const MAX_PAGE: usize = 1000;

/// Reads from one consistent snapshot of the database: every value read
/// through one `Reader` reflects the same committed sequence.
pub struct Reader<'a> {
    pub(crate) db: &'a Connection,
}

fn limit(n: usize) -> i64 {
    // MAX_PAGE fits in an i64.
    i64::try_from(n.min(MAX_PAGE)).unwrap_or(0)
}

/// A project's row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProjectView {
    pub id: ProjectId,
    pub title: String,
    pub root: String,
    pub removed: bool,
    pub created_at: Timestamp,
}

/// A thread's row: what a list of threads shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ThreadView {
    pub id: ThreadId,
    pub project: ProjectId,
    pub title: String,
    pub provider: ProviderInstanceId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    pub tools: Tools,
    pub origin: ThreadOrigin,
    pub archived: bool,
    pub created_at: Timestamp,
    pub last_activity_at: Timestamp,
    pub turn_count: u32,
    pub queued_turns: u32,
    pub item_count: u64,
    /// The turn that has started and not settled, and its phase.
    pub active_turn: Option<(TurnId, TurnPhase)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TurnView {
    pub ordinal: u32,
    pub id: TurnId,
    pub prompt: ItemId,
    pub phase: TurnPhase,
    pub settings: Option<TurnSettings>,
    pub interrupt_requested: bool,
    pub usage: Option<Usage>,
    pub outcome: Option<TurnOutcome>,
    pub checkpoint: Option<TurnCheckpoint>,
}

/// A transcript item's row. It carries the item's input but not the body of
/// its result, which [`Reader::item_result`] fetches on demand.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ItemView {
    /// 0-based position in the thread's transcript.
    pub position: u64,
    pub id: ItemId,
    pub turn: TurnId,
    pub status: ItemStatus,
    pub content: ItemContent,
    /// What the item produced, without its body. `None` until it closes
    /// with a result.
    pub result: Option<ResultSummary>,
}

/// What an item's [`ItemResult`] is, without its output.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResultSummary {
    Command { exit_code: Option<i32> },
    Tool { is_error: bool },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RequestView {
    /// 0-based position in the order the thread's requests opened.
    pub position: u64,
    pub id: RequestId,
    pub turn: TurnId,
    pub details: RequestDetails,
    pub resolution: Option<RequestResolution>,
}

impl Reader<'_> {
    /// The sequence of the last committed event, `None` for an empty log.
    pub fn high_water(&self) -> Result<Option<Sequence>, StoreError> {
        high_water(self.db)
    }

    /// Up to `limit` events after `after` (from the start for `None`), in sequence order.
    pub fn events_after(
        &self,
        after: Option<Sequence>,
        limit: usize,
    ) -> Result<Vec<RecordedEvent>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT sequence, stream, version, command_id, recorded_at, schema_version, payload
             FROM events WHERE sequence > ?1 ORDER BY sequence LIMIT ?2",
        )?;
        let rows = stmt.query(params![U64(after.map_or(0, |s| s.0)), self::limit(limit)])?;
        collect(rows, recorded_event)
    }

    /// Up to `limit` events of one stream after version `after`, in version order.
    pub fn stream_events(
        &self,
        stream: StreamId,
        after: StreamVersion,
        limit: usize,
    ) -> Result<Vec<RecordedEvent>, StoreError> {
        stream_events(self.db, stream, after, limit)
    }

    /// The current state of a stream, for a writer to decide against. An
    /// empty stream loads at version 0.
    ///
    /// Folds the stream's events page by page with the domain reducer. An
    /// event the reducer ignores still advances the version, as in a rebuild.
    pub fn load<S: Stream>(&self, id: S::Id) -> Result<S, StoreError> {
        fold_stream(self.db, S::empty(id), |_, _| {})
    }

    pub fn receipt(&self, command: CommandId) -> Result<Option<Receipt>, StoreError> {
        receipt(self.db, command)
    }

    /// Up to `limit` pending effects after `after`, oldest first.
    pub fn pending_effects(
        &self,
        after: Option<EffectPosition>,
        limit: usize,
    ) -> Result<Vec<PendingEffect>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT position, command_id, source_command, target, kind, schema_version, payload,
                 created_at, attempts, last_attempt_at, last_error
             FROM pending_effects WHERE position > ?1 ORDER BY position LIMIT ?2",
        )?;
        let rows = stmt.query(params![U64(after.map_or(0, |p| p.0)), self::limit(limit)])?;
        collect(rows, |row| {
            Ok(PendingEffect {
                position: EffectPosition(row.get::<_, U64>(0)?.0),
                command: parse(row, 1)?,
                source_command: parse(row, 2)?,
                target: parse(row, 3)?,
                kind: EffectKind(row.get(4)?),
                schema_version: row.get(5)?,
                payload: from_json(row, 6)?,
                created_at: Timestamp(row.get(7)?),
                attempts: row.get(8)?,
                last_attempt_at: row.get::<_, Option<i64>>(9)?.map(Timestamp),
                last_error: row.get(10)?,
            })
        })
    }

    /// Up to `limit` projects with ids after `after`, in id order.
    pub fn projects(
        &self,
        after: Option<ProjectId>,
        limit: usize,
    ) -> Result<Vec<ProjectView>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT project_id, title, root, removed, created_at FROM rm_projects
             WHERE project_id > ?1 ORDER BY project_id LIMIT ?2",
        )?;
        let rows = stmt.query(params![
            after.map(|p| p.to_string()).unwrap_or_default(),
            self::limit(limit)
        ])?;
        collect(rows, |row| {
            Ok(ProjectView {
                id: parse(row, 0)?,
                title: row.get(1)?,
                root: row.get(2)?,
                removed: row.get(3)?,
                created_at: Timestamp(row.get(4)?),
            })
        })
    }

    /// Up to `limit` threads with ids after `after`, in id order.
    pub fn threads(
        &self,
        after: Option<ThreadId>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {THREAD_COLUMNS} FROM rm_threads
             WHERE thread_id > ?1 ORDER BY thread_id LIMIT ?2"
        ))?;
        let rows = stmt.query(params![
            after.map(|t| t.to_string()).unwrap_or_default(),
            self::limit(limit)
        ])?;
        collect(rows, thread_view)
    }

    /// Up to `limit` threads, most recently active first, starting after
    /// the cursor `before` (the newest for `None`). Pass the last row's
    /// `(last_activity_at, id)` to get the next page.
    ///
    /// Each page is its own snapshot, and activity only moves a thread up.
    /// A thread not yet returned that becomes active between two pages can
    /// move above the cursor, and then no later page returns it. A client
    /// that must see every thread pages by id with [`threads`](Self::threads),
    /// or reads the events after its first page's high-water mark, which
    /// name every thread that moved.
    pub fn threads_by_activity(
        &self,
        before: Option<(Timestamp, ThreadId)>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {THREAD_COLUMNS} FROM rm_threads
             WHERE (last_activity_at, thread_id) < (?1, ?2)
             ORDER BY last_activity_at DESC, thread_id DESC LIMIT ?3"
        ))?;
        let (at, id) = activity_cursor(before);
        let rows = stmt.query(params![at, id, self::limit(limit)])?;
        collect(rows, thread_view)
    }

    /// Up to `limit` threads of one project, most recently active first,
    /// paged like [`threads_by_activity`](Self::threads_by_activity).
    pub fn project_threads(
        &self,
        project: ProjectId,
        before: Option<(Timestamp, ThreadId)>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {THREAD_COLUMNS} FROM rm_threads
             WHERE project_id = ?1 AND (last_activity_at, thread_id) < (?2, ?3)
             ORDER BY last_activity_at DESC, thread_id DESC LIMIT ?4"
        ))?;
        let (at, id) = activity_cursor(before);
        let rows = stmt.query(params![project.to_string(), at, id, self::limit(limit)])?;
        collect(rows, thread_view)
    }

    /// Up to `limit` threads with a turn that started and has not settled,
    /// with ids after `after`, in id order. Recovery settles these at boot.
    pub fn threads_with_active_turn(
        &self,
        after: Option<ThreadId>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {THREAD_COLUMNS} FROM rm_threads
             WHERE active_turn IS NOT NULL AND thread_id > ?1 ORDER BY thread_id LIMIT ?2"
        ))?;
        let rows = stmt.query(params![
            after.map(|t| t.to_string()).unwrap_or_default(),
            self::limit(limit)
        ])?;
        collect(rows, thread_view)
    }

    pub fn thread(&self, id: ThreadId) -> Result<Option<ThreadView>, StoreError> {
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {THREAD_COLUMNS} FROM rm_threads WHERE thread_id = ?1"
        ))?;
        let rows = stmt.query(params![id.to_string()])?;
        Ok(collect(rows, thread_view)?.pop())
    }

    /// The last `limit` turns of a thread with ordinals below `before`
    /// (the newest for `None`), oldest first.
    pub fn turns(
        &self,
        thread: ThreadId,
        before: Option<u32>,
        limit: usize,
    ) -> Result<Vec<TurnView>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT ordinal, turn_id, prompt_item, phase, settings, interrupt_requested, usage,
                 outcome, checkpoint
             FROM rm_turns WHERE thread_id = ?1 AND ordinal < ?2
             ORDER BY ordinal DESC LIMIT ?3",
        )?;
        let before = before.map_or(i64::MAX, i64::from);
        let rows = stmt.query(params![thread.to_string(), before, self::limit(limit)])?;
        let mut turns = collect(rows, |row| {
            Ok(TurnView {
                ordinal: row.get(0)?,
                id: parse(row, 1)?,
                prompt: parse(row, 2)?,
                phase: untag(row, 3)?,
                settings: from_opt_json(row, 4)?,
                interrupt_requested: row.get(5)?,
                usage: from_opt_json(row, 6)?,
                outcome: from_opt_json(row, 7)?,
                checkpoint: from_opt_json(row, 8)?,
            })
        })?;
        turns.reverse();
        Ok(turns)
    }

    /// The last `limit` transcript items of a thread with positions below
    /// `before` (the newest for `None`), oldest first. This is the bounded
    /// transcript window; earlier items are fetched by passing the first
    /// position of the window as `before`.
    pub fn items(
        &self,
        thread: ThreadId,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ItemView>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT position, item_id, turn_id, status, content, result_kind, exit_code, is_error
             FROM rm_items
             WHERE thread_id = ?1 AND position < ?2 ORDER BY position DESC LIMIT ?3",
        )?;
        let before = before.map_or(Ok(i64::MAX), int)?;
        let rows = stmt.query(params![thread.to_string(), before, self::limit(limit)])?;
        let mut items = collect(rows, |row| {
            Ok(ItemView {
                position: row.get::<_, U64>(0)?.0,
                id: parse(row, 1)?,
                turn: parse(row, 2)?,
                status: untag(row, 3)?,
                content: from_json::<StoredContent>(row, 4)?.into(),
                result: result_summary(row, 5)?,
            })
        })?;
        items.reverse();
        Ok(items)
    }

    /// The result body of one item, `None` if the item does not exist or has
    /// not closed with a result.
    pub fn item_result(
        &self,
        thread: ThreadId,
        item: ItemId,
    ) -> Result<Option<ItemResult>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT result FROM rm_item_results WHERE thread_id = ?1 AND item_id = ?2",
        )?;
        let rows = stmt.query(params![thread.to_string(), item.to_string()])?;
        Ok(collect(rows, |row| from_json(row, 0))?.pop())
    }

    /// The last `limit` requests of a thread with positions below `before`
    /// (the newest for `None`), oldest first.
    pub fn requests(
        &self,
        thread: ThreadId,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<RequestView>, StoreError> {
        let mut stmt = self.db.prepare_cached(
            "SELECT position, request_id, turn_id, details, resolution FROM rm_requests
             WHERE thread_id = ?1 AND position < ?2 ORDER BY position DESC LIMIT ?3",
        )?;
        let before = before.map_or(Ok(i64::MAX), int)?;
        let rows = stmt.query(params![thread.to_string(), before, self::limit(limit)])?;
        let mut requests = collect(rows, |row| {
            Ok(RequestView {
                position: row.get::<_, U64>(0)?.0,
                id: parse(row, 1)?,
                turn: parse(row, 2)?,
                details: from_json(row, 3)?,
                resolution: from_opt_json(row, 4)?,
            })
        })?;
        requests.reverse();
        Ok(requests)
    }
}

const THREAD_COLUMNS: &str = "thread_id, project_id, title, provider, model, permission_mode,
    archived, created_at, last_activity_at, turn_count, queued_turns, item_count, active_turn,
    active_phase, tools, origin";

/// The SQL values of an activity cursor. `None` sorts after every thread:
/// ids are lowercase hex, which sorts before `~`.
fn activity_cursor(before: Option<(Timestamp, ThreadId)>) -> (i64, String) {
    before.map_or((i64::MAX, "~".to_owned()), |(at, id)| {
        (at.0, id.to_string())
    })
}

fn thread_view(row: &Row<'_>) -> Result<ThreadView, StoreError> {
    let active_turn = match row.get::<_, Option<String>>(12)? {
        None => None,
        Some(_) => Some((parse(row, 12)?, untag(row, 13)?)),
    };
    Ok(ThreadView {
        id: parse(row, 0)?,
        project: parse(row, 1)?,
        title: row.get(2)?,
        provider: ProviderInstanceId(row.get(3)?),
        model: from_json(row, 4)?,
        permission_mode: untag(row, 5)?,
        tools: from_json(row, 14)?,
        origin: untag(row, 15)?,
        archived: row.get(6)?,
        created_at: Timestamp(row.get(7)?),
        last_activity_at: Timestamp(row.get(8)?),
        turn_count: row.get(9)?,
        queued_turns: row.get(10)?,
        item_count: row.get::<_, U64>(11)?.0,
        active_turn,
    })
}

/// Reads `result_kind` at `idx`, then `exit_code` and `is_error`.
fn result_summary(row: &Row<'_>, idx: usize) -> Result<Option<ResultSummary>, StoreError> {
    match row.get::<_, Option<String>>(idx)?.as_deref() {
        None => Ok(None),
        Some("command") => Ok(Some(ResultSummary::Command {
            exit_code: row.get(idx + 1)?,
        })),
        Some("tool") => Ok(Some(ResultSummary::Tool {
            is_error: row.get(idx + 2)?,
        })),
        Some(other) => Err(StoreError::corrupt(format!("result kind `{other}`"))),
    }
}

fn collect<T>(
    mut rows: rusqlite::Rows<'_>,
    read: impl Fn(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(read(row)?);
    }
    Ok(out)
}

fn recorded_event(row: &Row<'_>) -> Result<RecordedEvent, StoreError> {
    let sequence = Sequence(row.get::<_, U64>(0)?.0);
    let stream: StreamId = parse(row, 1)?;
    let payload: serde_json::Value = from_json(row, 6)?;
    let event = Event::decode(stream, row.get(5)?, payload)
        .map_err(|e| StoreError::corrupt(format!("event {}: {e}", sequence.0)))?;
    Ok(RecordedEvent {
        sequence,
        version: StreamVersion(row.get::<_, U64>(2)?.0),
        command: parse(row, 3)?,
        recorded_at: Timestamp(row.get(4)?),
        event,
    })
}

pub(crate) fn high_water(db: &Connection) -> Result<Option<Sequence>, StoreError> {
    let max: Option<U64> = db
        .prepare_cached("SELECT MAX(sequence) FROM events")?
        .query_row([], |r| r.get(0))?;
    Ok(max.map(|m| Sequence(m.0)))
}

pub(crate) fn stream_version(
    db: &Connection,
    stream: StreamId,
) -> Result<StreamVersion, StoreError> {
    let max: Option<U64> = db
        .prepare_cached("SELECT MAX(version) FROM events WHERE stream = ?1")?
        .query_row(params![stream.to_string()], |r| r.get(0))?;
    Ok(StreamVersion(max.map_or(0, |m| m.0)))
}

pub(crate) fn stream_events(
    db: &Connection,
    stream: StreamId,
    after: StreamVersion,
    limit: usize,
) -> Result<Vec<RecordedEvent>, StoreError> {
    let mut stmt = db.prepare_cached(
        "SELECT sequence, stream, version, command_id, recorded_at, schema_version, payload
         FROM events WHERE stream = ?1 AND version > ?2 ORDER BY version LIMIT ?3",
    )?;
    let rows = stmt.query(params![
        stream.to_string(),
        U64(after.0),
        self::limit(limit)
    ])?;
    collect(rows, recorded_event)
}

/// Folds every event of `state`'s stream into it, a page at a time, calling
/// `ignored` for each event the reducer leaves out.
pub(crate) fn fold_stream<S: Stream>(
    db: &Connection,
    mut state: S,
    mut ignored: impl FnMut(Sequence, botd_domain::Ignored),
) -> Result<S, StoreError> {
    let stream = state.stream_id();
    loop {
        let page = stream_events(db, stream, state.version(), MAX_PAGE)?;
        if page.is_empty() {
            return Ok(state);
        }
        for recorded in page {
            if recorded.version != state.version().next() {
                return Err(StoreError::corrupt(format!(
                    "{stream} skips from version {} to {}",
                    state.version().0,
                    recorded.version.0
                )));
            }
            let event = S::unwrap(recorded.event).ok_or_else(|| {
                StoreError::corrupt(format!(
                    "event {} is not a {stream} event",
                    recorded.sequence.0
                ))
            })?;
            if let Err(reason) = state.fold(&event, recorded.recorded_at) {
                ignored(recorded.sequence, reason);
            }
        }
    }
}

pub(crate) fn receipt(db: &Connection, command: CommandId) -> Result<Option<Receipt>, StoreError> {
    let mut stmt = db.prepare_cached(
        "SELECT stream, recorded_at, first_sequence, end_sequence, rejection
         FROM command_receipts WHERE command_id = ?1",
    )?;
    let row = stmt
        .query_row(params![command.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<U64>>(2)?,
                row.get::<_, Option<U64>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .optional()?;
    let Some((stream, recorded_at, first, end, rejection)) = row else {
        return Ok(None);
    };
    let outcome = match (first, end, rejection) {
        (_, _, Some(rejection)) => Outcome::Rejected(serde_json::from_str(&rejection)?),
        (Some(first), Some(end), None) => Outcome::Accepted {
            events: Sequence(first.0)..Sequence(end.0),
        },
        _ => {
            return Err(StoreError::corrupt(format!(
                "receipt {command} has no outcome"
            )));
        }
    };
    Ok(Some(Receipt {
        command,
        stream: stream
            .parse()
            .map_err(|e| StoreError::corrupt(format!("receipt {command}: {e}")))?,
        recorded_at: Timestamp(recorded_at),
        outcome,
    }))
}
