//! Reads, all inside one read transaction, all bounded.

use botd_domain::{
    BotId, CommandId, Event, ItemContent, ItemId, ItemResult, ItemStatus, ModelSelection, Origin,
    PermissionMode, ProfileId, ProjectId, RecordedEvent, RequestDetails, RequestId,
    RequestResolution, Sequence, StreamId, StreamVersion, ThreadId, ThreadOrigin, Timestamp, Tools,
    TurnCheckpoint, TurnId, TurnOutcome, TurnPhase, TurnSettings, Usage,
};
use postgres::{Row, Transaction};

use crate::batch::{EffectKind, EffectPosition, Outcome, PendingEffect, Receipt};
use crate::codec::{
    StoredContent, from_json, from_opt_json, int, opt_u64_at, params, parse, u32_at, u64_at, untag,
};
use crate::error::StoreError;
use crate::stream::Stream;

/// The most rows one paged read returns. A larger `limit` is cut to this.
pub const MAX_PAGE: usize = 1000;

/// Reads from one consistent snapshot of the database: every value read
/// through one `Reader` reflects the same committed sequence.
pub struct Reader<'a> {
    pub(crate) tx: Transaction<'a>,
}

fn limit(n: usize) -> i64 {
    // MAX_PAGE fits in an i64.
    i64::try_from(n.min(MAX_PAGE)).unwrap_or(0)
}

/// A bot's row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BotView {
    pub id: BotId,
    pub name: String,
    pub description: String,
    /// The standing thread and the harness it was started on.
    pub standing: Option<(ThreadId, ProfileId)>,
    pub removed: bool,
    pub created_at: Timestamp,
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
    pub profile: ProfileId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    pub tools: Tools,
    pub origin: ThreadOrigin,
    /// The bot the thread belongs to, if it is not a session.
    pub bot: Option<BotId>,
    /// The bot that opened the thread, for a session a bot's agent opened.
    pub opened_by: Option<BotId>,
    pub archived: bool,
    pub created_at: Timestamp,
    pub last_activity_at: Timestamp,
    pub turn_count: u32,
    pub queued_turns: u32,
    pub item_count: u64,
    /// The turn that has started and not settled, and its phase.
    pub active_turn: Option<(TurnId, TurnPhase)>,
}

/// A plain session as a list shows it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PlainSession {
    pub id: ThreadId,
    pub title: String,
    /// The root of the project the session runs in.
    pub root: String,
    pub last_activity_at: Timestamp,
    /// The bot that opened it, if a bot did.
    pub opened_by: Option<BotId>,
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
    pub fn high_water(&mut self) -> Result<Option<Sequence>, StoreError> {
        high_water(&mut self.tx)
    }

    /// Up to `limit` events after `after` (from the start for `None`), in sequence order.
    pub fn events_after(
        &mut self,
        after: Option<Sequence>,
        limit: usize,
    ) -> Result<Vec<RecordedEvent>, StoreError> {
        let rows = self.tx.query(
            "SELECT sequence, stream, version, command_id, recorded_at, schema_version, payload, origin::text
             FROM events WHERE sequence > $1 ORDER BY sequence LIMIT $2",
            params![int(after.map_or(0, |s| s.0))?, self::limit(limit)],
        )?;
        collect(&rows, recorded_event)
    }

    /// Up to `limit` events of one stream after version `after`, in version order.
    pub fn stream_events(
        &mut self,
        stream: StreamId,
        after: StreamVersion,
        limit: usize,
    ) -> Result<Vec<RecordedEvent>, StoreError> {
        stream_events(&mut self.tx, stream, after, limit)
    }

    /// The current state of a stream, for a writer to decide against. An
    /// empty stream loads at version 0.
    ///
    /// Folds the stream's events page by page with the domain reducer. An
    /// event the reducer ignores still advances the version, as in a rebuild.
    pub fn load<S: Stream>(&mut self, id: S::Id) -> Result<S, StoreError> {
        fold_stream(&mut self.tx, S::empty(id), |_, _| {})
    }

    pub fn receipt(&mut self, command: CommandId) -> Result<Option<Receipt>, StoreError> {
        receipt(&mut self.tx, command)
    }

    /// Up to `limit` pending effects after `after`, oldest first.
    pub fn pending_effects(
        &mut self,
        after: Option<EffectPosition>,
        limit: usize,
    ) -> Result<Vec<PendingEffect>, StoreError> {
        let rows = self.tx.query(
            "SELECT position, command_id, source_command, target, kind, schema_version, payload,
                 created_at, attempts, last_attempt_at, last_error, origin::text
             FROM pending_effects WHERE position > $1 ORDER BY position LIMIT $2",
            params![int(after.map_or(0, |p| p.0))?, self::limit(limit)],
        )?;
        collect(&rows, |row| {
            let raw: Option<String> = row.try_get(11)?;
            let origin = raw.as_deref().and_then(acting_origin);
            Ok(PendingEffect {
                position: EffectPosition(u64_at(row, 0)?),
                command: parse(row, 1)?,
                source_command: parse(row, 2)?,
                target: parse(row, 3)?,
                kind: EffectKind(row.try_get(4)?),
                schema_version: u32_at(row, 5)?,
                payload: from_json(row, 6)?,
                created_at: Timestamp(row.try_get(7)?),
                attempts: u32_at(row, 8)?,
                last_attempt_at: row.try_get::<_, Option<i64>>(9)?.map(Timestamp),
                last_error: row.try_get(10)?,
                origin_unreadable: raw.is_some() && origin.is_none(),
                origin,
            })
        })
    }

    /// Up to `limit` projects with ids after `after`, in id order.
    pub fn projects(
        &mut self,
        after: Option<ProjectId>,
        limit: usize,
    ) -> Result<Vec<ProjectView>, StoreError> {
        let rows = self.tx.query(
            "SELECT project_id, title, root, removed, created_at FROM rm_projects
             WHERE project_id > $1 ORDER BY project_id LIMIT $2",
            params![
                after.map(|p| p.to_string()).unwrap_or_default(),
                self::limit(limit)
            ],
        )?;
        collect(&rows, |row| {
            Ok(ProjectView {
                id: parse(row, 0)?,
                title: row.try_get(1)?,
                root: row.try_get(2)?,
                removed: row.try_get(3)?,
                created_at: Timestamp(row.try_get(4)?),
            })
        })
    }

    /// Every bot ever registered, in id order.
    pub fn bots(&mut self) -> Result<Vec<BotView>, StoreError> {
        let rows = self.tx.query(
            "SELECT bot_id, name, description, standing_thread, standing_profile, removed,
                 created_at
             FROM rm_bots ORDER BY bot_id",
            &[],
        )?;
        collect(&rows, |row| {
            // The table holds the thread and its harness together or neither.
            let standing = match (
                row.try_get::<_, Option<String>>(3)?,
                row.try_get::<_, Option<String>>(4)?,
            ) {
                (Some(_), Some(profile)) => Some((parse(row, 3)?, ProfileId(profile))),
                _ => None,
            };
            Ok(BotView {
                id: parse(row, 0)?,
                name: row.try_get(1)?,
                description: row.try_get(2)?,
                standing,
                removed: row.try_get(5)?,
                created_at: Timestamp(row.try_get(6)?),
            })
        })
    }

    /// Up to `limit` threads with ids after `after`, in id order.
    pub fn threads(
        &mut self,
        after: Option<ThreadId>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let rows = self.tx.query(
            &format!(
                "SELECT {THREAD_COLUMNS} FROM rm_threads
                 WHERE thread_id > $1 ORDER BY thread_id LIMIT $2"
            ),
            params![
                after.map(|t| t.to_string()).unwrap_or_default(),
                self::limit(limit)
            ],
        )?;
        collect(&rows, thread_view)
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
        &mut self,
        before: Option<(Timestamp, ThreadId)>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let (at, id) = activity_cursor(before);
        let rows = self.tx.query(
            &format!(
                "SELECT {THREAD_COLUMNS} FROM rm_threads
                 WHERE (last_activity_at, thread_id) < ($1, $2)
                 ORDER BY last_activity_at DESC, thread_id DESC LIMIT $3"
            ),
            params![at, id, self::limit(limit)],
        )?;
        collect(&rows, thread_view)
    }

    /// Up to `limit` threads of one project, most recently active first,
    /// paged like [`threads_by_activity`](Self::threads_by_activity).
    pub fn project_threads(
        &mut self,
        project: ProjectId,
        before: Option<(Timestamp, ThreadId)>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let (at, id) = activity_cursor(before);
        let rows = self.tx.query(
            &format!(
                "SELECT {THREAD_COLUMNS} FROM rm_threads
                 WHERE project_id = $1 AND (last_activity_at, thread_id) < ($2, $3)
                 ORDER BY last_activity_at DESC, thread_id DESC LIMIT $4"
            ),
            params![project.to_string(), at, id, self::limit(limit)],
        )?;
        collect(&rows, thread_view)
    }

    /// Up to `limit` threads with a turn that started and has not settled,
    /// with ids after `after`, in id order. Recovery settles these at boot.
    pub fn threads_with_active_turn(
        &mut self,
        after: Option<ThreadId>,
        limit: usize,
    ) -> Result<Vec<ThreadView>, StoreError> {
        let rows = self.tx.query(
            &format!(
                "SELECT {THREAD_COLUMNS} FROM rm_threads
                 WHERE active_turn IS NOT NULL AND thread_id > $1 ORDER BY thread_id LIMIT $2"
            ),
            params![
                after.map(|t| t.to_string()).unwrap_or_default(),
                self::limit(limit)
            ],
        )?;
        collect(&rows, thread_view)
    }

    /// Up to `limit` plain sessions that are not archived, most recently
    /// active first, paged like [`threads_by_activity`](Self::threads_by_activity),
    /// each with the root of its project. A plain session is a thread of no
    /// bot.
    pub fn plain_sessions(
        &mut self,
        before: Option<(Timestamp, ThreadId)>,
        limit: usize,
    ) -> Result<Vec<PlainSession>, StoreError> {
        let (at, id) = activity_cursor(before);
        let rows = self.tx.query(
            &format!(
                "{PLAIN_SESSION_SELECT} AND NOT t.archived
                     AND (t.last_activity_at, t.thread_id) < ($1, $2)
                 ORDER BY t.last_activity_at DESC, t.thread_id DESC LIMIT $3"
            ),
            params![at, id, self::limit(limit)],
        )?;
        collect(&rows, plain_row)
    }

    /// One plain session, archived or not, with the root of its project.
    /// `None` for an id that is no thread or the thread of a bot.
    pub fn plain_session(&mut self, id: ThreadId) -> Result<Option<PlainSession>, StoreError> {
        let rows = self.tx.query(
            &format!("{PLAIN_SESSION_SELECT} AND t.thread_id = $1"),
            params![id.to_string()],
        )?;
        Ok(collect(&rows, plain_row)?.pop())
    }

    /// Tool-visible plain sessions. Filter before limiting, so restricted
    /// rows cannot displace local sessions from the result.
    pub fn local_plain_sessions(
        &mut self,
        daemon: &botd_domain::DaemonName,
        limit: usize,
    ) -> Result<Vec<PlainSession>, StoreError> {
        let rows = self.tx.query(
            &format!(
                "{PLAIN_SESSION_SELECT} AND NOT t.archived AND {LOCAL_HISTORY}
                      ORDER BY t.last_activity_at DESC, t.thread_id DESC LIMIT $2"
            ),
            params![daemon.as_str(), self::limit(limit)],
        )?;
        collect(&rows, plain_row)
    }

    /// Look up a tool-visible session in the same snapshot as its stream.
    pub fn local_plain_session(
        &mut self,
        daemon: &botd_domain::DaemonName,
        id: ThreadId,
    ) -> Result<Option<PlainSession>, StoreError> {
        let rows = self.tx.query(
            &format!("{PLAIN_SESSION_SELECT} AND t.thread_id = $2 AND {LOCAL_HISTORY}"),
            params![daemon.as_str(), id.to_string()],
        )?;
        Ok(collect(&rows, plain_row)?.pop())
    }

    /// How many sessions `bot` opened that are open: not archived, with a
    /// turn running or waiting.
    pub fn open_sessions_of(&mut self, bot: BotId) -> Result<u64, StoreError> {
        let row = self.tx.query_one(
            "SELECT count(*) FROM rm_threads
             WHERE opened_by = $1 AND NOT archived
                 AND (active_turn IS NOT NULL OR queued_turns > 0)",
            params![bot.to_string()],
        )?;
        u64_at(&row, 0)
    }

    pub fn thread(&mut self, id: ThreadId) -> Result<Option<ThreadView>, StoreError> {
        let rows = self.tx.query(
            &format!("SELECT {THREAD_COLUMNS} FROM rm_threads WHERE thread_id = $1"),
            params![id.to_string()],
        )?;
        Ok(collect(&rows, thread_view)?.pop())
    }

    /// The last `limit` turns of a thread with ordinals below `before`
    /// (the newest for `None`), oldest first.
    pub fn turns(
        &mut self,
        thread: ThreadId,
        before: Option<u32>,
        limit: usize,
    ) -> Result<Vec<TurnView>, StoreError> {
        let before = before.map_or(i32::MAX, |n| i32::try_from(n).unwrap_or(i32::MAX));
        let rows = self.tx.query(
            "SELECT ordinal, turn_id, prompt_item, phase, settings, interrupt_requested, usage,
                 outcome, checkpoint
             FROM rm_turns WHERE thread_id = $1 AND ordinal < $2
             ORDER BY ordinal DESC LIMIT $3",
            params![thread.to_string(), before, self::limit(limit)],
        )?;
        let mut turns = collect(&rows, |row| {
            Ok(TurnView {
                ordinal: u32_at(row, 0)?,
                id: parse(row, 1)?,
                prompt: parse(row, 2)?,
                phase: untag(row, 3)?,
                settings: from_opt_json(row, 4)?,
                interrupt_requested: row.try_get(5)?,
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
        &mut self,
        thread: ThreadId,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ItemView>, StoreError> {
        let before = before.map_or(Ok(i64::MAX), int)?;
        let rows = self.tx.query(
            "SELECT position, item_id, turn_id, status, content, result_kind, exit_code, is_error
             FROM rm_items
             WHERE thread_id = $1 AND position < $2 ORDER BY position DESC LIMIT $3",
            params![thread.to_string(), before, self::limit(limit)],
        )?;
        let mut items = collect(&rows, |row| {
            Ok(ItemView {
                position: u64_at(row, 0)?,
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
        &mut self,
        thread: ThreadId,
        item: ItemId,
    ) -> Result<Option<ItemResult>, StoreError> {
        let rows = self.tx.query(
            "SELECT result FROM rm_item_results WHERE thread_id = $1 AND item_id = $2",
            params![thread.to_string(), item.to_string()],
        )?;
        Ok(collect(&rows, |row| from_json(row, 0))?.pop())
    }

    /// The last `limit` requests of a thread with positions below `before`
    /// (the newest for `None`), oldest first.
    pub fn requests(
        &mut self,
        thread: ThreadId,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<RequestView>, StoreError> {
        let before = before.map_or(Ok(i64::MAX), int)?;
        let rows = self.tx.query(
            "SELECT position, request_id, turn_id, details, resolution FROM rm_requests
             WHERE thread_id = $1 AND position < $2 ORDER BY position DESC LIMIT $3",
            params![thread.to_string(), before, self::limit(limit)],
        )?;
        let mut requests = collect(&rows, |row| {
            Ok(RequestView {
                position: u64_at(row, 0)?,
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

const THREAD_COLUMNS: &str = "thread_id, project_id, title, profile, model, permission_mode,
    archived, created_at, last_activity_at, turn_count, queued_turns, item_count, active_turn,
    active_phase, tools, origin, bot_id, opened_by";

/// What reads a plain session with the root of its project: a thread of no
/// bot. What follows adds to its `WHERE`.
const PLAIN_SESSION_SELECT: &str =
    "SELECT t.thread_id, t.title, p.root, t.last_activity_at, t.opened_by
     FROM rm_threads t JOIN rm_projects p ON p.project_id = t.project_id
     WHERE t.bot_id IS NULL";

// Addresses serialize as name@daemon. SQL NULL predates origin recording.
// Any recorded foreign author or intermediary permanently restricts the row.
const LOCAL_HISTORY: &str =
    "NOT EXISTS (
        SELECT 1 FROM events e
        WHERE e.stream = 'thread:' || t.thread_id AND e.origin IS NOT NULL
          AND (split_part(e.origin->>'author', '@', 2) IS DISTINCT FROM $1
               OR EXISTS (
                   SELECT 1 FROM jsonb_array_elements_text(e.origin->'on_behalf_of') AS actor(address)
                   WHERE split_part(actor.address, '@', 2) IS DISTINCT FROM $1
               ))
    )";

/// A plain session from a row of [`PLAIN_SESSION_SELECT`].
fn plain_row(row: &postgres::Row) -> Result<PlainSession, StoreError> {
    Ok(PlainSession {
        id: parse(row, 0)?,
        title: row.try_get(1)?,
        root: row.try_get(2)?,
        last_activity_at: Timestamp(row.try_get(3)?),
        opened_by: row
            .try_get::<_, Option<String>>(4)?
            .map(|_| parse(row, 4))
            .transpose()?,
    })
}

/// The SQL values of an activity cursor. `None` sorts after every thread:
/// ids are lowercase hex, which sorts before `~`.
fn activity_cursor(before: Option<(Timestamp, ThreadId)>) -> (i64, String) {
    before.map_or((i64::MAX, "~".to_owned()), |(at, id)| {
        (at.0, id.to_string())
    })
}

fn thread_view(row: &Row) -> Result<ThreadView, StoreError> {
    let active_turn = match row.try_get::<_, Option<String>>(12)? {
        None => None,
        Some(_) => Some((parse(row, 12)?, untag(row, 13)?)),
    };
    Ok(ThreadView {
        id: parse(row, 0)?,
        project: parse(row, 1)?,
        title: row.try_get(2)?,
        profile: ProfileId(row.try_get(3)?),
        model: from_json(row, 4)?,
        permission_mode: untag(row, 5)?,
        tools: from_json(row, 14)?,
        origin: untag(row, 15)?,
        bot: row
            .try_get::<_, Option<String>>(16)?
            .map(|_| parse(row, 16))
            .transpose()?,
        opened_by: row
            .try_get::<_, Option<String>>(17)?
            .map(|_| parse(row, 17))
            .transpose()?,
        archived: row.try_get(6)?,
        created_at: Timestamp(row.try_get(7)?),
        last_activity_at: Timestamp(row.try_get(8)?),
        turn_count: u32_at(row, 9)?,
        queued_turns: u32_at(row, 10)?,
        item_count: u64_at(row, 11)?,
        active_turn,
    })
}

/// Reads `result_kind` at `idx`, then `exit_code` and `is_error`.
fn result_summary(row: &Row, idx: usize) -> Result<Option<ResultSummary>, StoreError> {
    match row.try_get::<_, Option<String>>(idx)?.as_deref() {
        None => Ok(None),
        Some("command") => Ok(Some(ResultSummary::Command {
            exit_code: row.try_get(idx + 1)?,
        })),
        Some("tool") => Ok(Some(ResultSummary::Tool {
            is_error: row
                .try_get::<_, Option<bool>>(idx + 2)?
                .ok_or_else(|| StoreError::corrupt("a tool result with no is_error"))?,
        })),
        Some(other) => Err(StoreError::corrupt(format!("result kind `{other}`"))),
    }
}

fn collect<T>(
    rows: &[Row],
    read: impl Fn(&Row) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    rows.iter().map(read).collect()
}

/// History is forward compatible. Running work needs a known route and
/// a chain consistent with the domain constructors.
pub(crate) fn acting_origin(raw: &str) -> Option<Origin> {
    use botd_domain::{MAX_CHAIN, Via};

    let origin: Origin = serde_json::from_str(raw).ok()?;
    let author = origin.author();
    let chain = origin.on_behalf_of();
    let valid = match origin.via() {
        Via::Unknown => false,
        Via::Daemon => author.is_daemon(),
        Via::Device { .. } => !author.is_daemon() && chain.is_empty(),
        Via::Tool => !author.is_daemon(),
        Via::Harness => true,
    };
    if !valid
        || chain.len() >= MAX_CHAIN
        || chain
            .iter()
            .enumerate()
            .any(|(i, actor)| actor == author || actor.is_daemon() || chain[..i].contains(actor))
    {
        return None;
    }
    Some(origin)
}

/// The origin in column `at`, `None` when it is null or this build cannot
/// read it, as one a newer daemon wrote: the row itself still reads.
pub(crate) fn parse_origin(row: &Row, at: usize) -> Result<Option<Origin>, StoreError> {
    Ok(row
        .try_get::<_, Option<String>>(at)?
        .and_then(|text| serde_json::from_str(&text).ok()))
}

fn recorded_event(row: &Row) -> Result<RecordedEvent, StoreError> {
    let sequence = Sequence(u64_at(row, 0)?);
    let stream: StreamId = parse(row, 1)?;
    let payload: serde_json::Value = from_json(row, 6)?;
    let event = Event::decode(stream, u32_at(row, 5)?, payload)
        .map_err(|e| StoreError::corrupt(format!("event {}: {e}", sequence.0)))?;
    Ok(RecordedEvent {
        sequence,
        version: StreamVersion(u64_at(row, 2)?),
        command: parse(row, 3)?,
        recorded_at: Timestamp(row.try_get(4)?),
        // An origin this build cannot read, as a newer daemon wrote it,
        // reads as none: the event itself still folds.
        origin: parse_origin(row, 7)?,
        event,
    })
}

pub(crate) fn high_water(db: &mut Transaction<'_>) -> Result<Option<Sequence>, StoreError> {
    let row = db.query_one("SELECT max(sequence) FROM events", &[])?;
    Ok(opt_u64_at(&row, 0)?.map(Sequence))
}

pub(crate) fn stream_version(
    db: &mut Transaction<'_>,
    stream: StreamId,
) -> Result<StreamVersion, StoreError> {
    let row = db.query_one(
        "SELECT max(version) FROM events WHERE stream = $1",
        params![stream.to_string()],
    )?;
    Ok(StreamVersion(opt_u64_at(&row, 0)?.unwrap_or(0)))
}

pub(crate) fn stream_events(
    db: &mut Transaction<'_>,
    stream: StreamId,
    after: StreamVersion,
    limit: usize,
) -> Result<Vec<RecordedEvent>, StoreError> {
    let rows = db.query(
        "SELECT sequence, stream, version, command_id, recorded_at, schema_version, payload, origin::text
         FROM events WHERE stream = $1 AND version > $2 ORDER BY version LIMIT $3",
        params![stream.to_string(), int(after.0)?, self::limit(limit)],
    )?;
    collect(&rows, recorded_event)
}

/// Folds every event of `state`'s stream into it, a page at a time, calling
/// `ignored` for each event the reducer leaves out.
pub(crate) fn fold_stream<S: Stream>(
    db: &mut Transaction<'_>,
    mut state: S,
    mut ignored: impl FnMut(Sequence, botd_domain::Ignored),
) -> Result<S, StoreError> {
    let stream = state.stream_id();
    loop {
        let page = stream_events(db, stream, state.version(), MAX_PAGE)?;
        if page.is_empty() {
            return Ok(state);
        }
        let mut peer = peer_submissions(db, &page)?;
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
            if let Some((task, hops)) = peer.remove(&recorded.command) {
                state.bind_peer(task, recorded.command, hops)?;
            }
        }
    }
}

pub(crate) fn receipt(
    db: &mut Transaction<'_>,
    command: CommandId,
) -> Result<Option<Receipt>, StoreError> {
    let Some(row) = db.query_opt(
        "SELECT stream, recorded_at, first_sequence, end_sequence, rejection
         FROM command_receipts WHERE command_id = $1",
        params![command.to_string()],
    )?
    else {
        return Ok(None);
    };
    let stream: String = row.try_get(0)?;
    let first = opt_u64_at(&row, 2)?;
    let end = opt_u64_at(&row, 3)?;
    let rejection: Option<String> = row.try_get(4)?;
    let outcome = match (first, end, rejection) {
        (_, _, Some(rejection)) => Outcome::Rejected(serde_json::from_str(&rejection)?),
        (Some(first), Some(end), None) => Outcome::Accepted {
            events: Sequence(first)..Sequence(end),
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
        recorded_at: Timestamp(row.try_get(1)?),
        outcome,
    }))
}

/// Resolve one bounded page using the private local-command index. Never let
/// an ordinary inbox treat a foreign submission with missing evidence as local.
fn peer_submissions(
    db: &mut Transaction<'_>,
    page: &[RecordedEvent],
) -> Result<
    std::collections::HashMap<CommandId, (botd_domain::TaskId, botd_domain::Hops)>,
    StoreError,
> {
    use botd_domain::{BotEvent, Hops, TaskId};
    use std::collections::HashMap;
    let mut submissions = HashMap::new();
    for record in page {
        if let Event::Bot {
            event: BotEvent::TaskSubmitted { task, .. },
            ..
        } = &record.event
        {
            submissions.insert(record.command, (*task, record.origin.as_ref()));
        }
    }
    let mut peers = HashMap::new();
    if submissions.is_empty() {
        return Ok(peers);
    }
    let commands: Vec<_> = submissions.keys().map(ToString::to_string).collect();
    let invalid = || StoreError::corrupt("inconsistent peer task submission");
    for row in db.query(
        "SELECT local_command, task_id FROM peer_receipts WHERE local_command = ANY($1)",
        params![commands],
    )? {
        let command: CommandId = parse(&row, 0)?;
        let task: TaskId = parse(&row, 1)?;
        let (expected, origin) = submissions.remove(&command).ok_or_else(invalid)?;
        let origin = origin.ok_or_else(invalid)?;
        let chain = origin.on_behalf_of();
        if expected != task
            || !origin.author().is_daemon()
            || !matches!(origin.via(), botd_domain::Via::Daemon)
            || chain.len() < 2
            || chain
                .iter()
                .any(|actor| actor.daemon_name() == origin.author().daemon_name())
        {
            return Err(invalid());
        }
        peers.insert(
            command,
            (
                task,
                Hops::new(u32::try_from(chain.len() - 1).map_err(|_| invalid())?),
            ),
        );
    }
    if submissions
        .values()
        .any(|(_, origin)| origin.is_some_and(Origin::carries_foreign_work))
    {
        return Err(invalid());
    }
    Ok(peers)
}
