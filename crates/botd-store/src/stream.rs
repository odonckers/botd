//! The streams the store can commit, and the read-model rows each one writes.
//!
//! Every row is written from the stream's state after `apply`, never from an
//! event alone, so the rows a commit writes and the rows a rebuild writes come
//! from the same function of the same state. Which rows a commit writes comes
//! from the domain too: the records `apply` stamped after the version the
//! batch was decided against.

use botd_domain::{
    BotEvent, BotId, BotStream, Event, Ignored, Item, ItemContent, ItemResult, ProjectEvent,
    ProjectId, ProjectStream, Request, StreamId, StreamVersion, Thread, ThreadEvent, ThreadId,
    ThreadStream, Timestamp, Turn, TurnPhase,
};
use postgres::Transaction;
use serde::Serialize;

use crate::codec::{StoredContent, int, int4, json, nul_free, params, tag};
use crate::error::StoreError;

/// A stream state the store can load and commit: [`ProjectStream`],
/// [`ThreadStream`] or [`BotStream`]. Sealed, because the store must know each stream's rows.
pub trait Stream: sealed::StreamState {}

impl Stream for ProjectStream {}
impl Stream for ThreadStream {}
impl Stream for BotStream {}

pub(crate) mod sealed {
    use super::{Event, Ignored, StoreError, StreamId, StreamVersion, Timestamp, Transaction};

    pub trait StreamState: Sized {
        type Id: Copy;
        type Event: Clone;

        fn empty(id: Self::Id) -> Self;
        fn stream_id(&self) -> StreamId;
        fn version(&self) -> StreamVersion;
        fn fold(&mut self, event: &Self::Event, at: Timestamp) -> Result<(), Ignored>;
        fn bind_peer(
            &mut self,
            _task: botd_domain::TaskId,
            _command: botd_domain::CommandId,
            _hops: botd_domain::Hops,
        ) -> Result<(), StoreError> {
            Err(StoreError::corrupt("peer task outside a bot stream"))
        }
        fn wrap(&self, event: Self::Event) -> Event;
        fn unwrap(event: Event) -> Option<Self::Event>;
        /// Writes the rows that events after version `since`, already
        /// folded into `self`, changed.
        fn write_changed(
            &self,
            db: &mut Transaction<'_>,
            since: StreamVersion,
        ) -> Result<(), StoreError>;
        /// Writes every row of the stream.
        fn write_all(&self, db: &mut Transaction<'_>) -> Result<(), StoreError>;
    }
}

/// The strings of `event` that a read model keeps in a `text` column as
/// they are, which PostgreSQL refuses when one holds a NUL. Everything else
/// in an event is stored as JSON text, which escapes a NUL, so a transcript
/// may hold one.
pub(crate) fn column_text(event: &Event) -> Vec<(&'static str, &str)> {
    match event {
        Event::Project {
            event: ProjectEvent::ProjectCreated { title, root },
            ..
        } => vec![("title", title), ("root", root)],
        Event::Project {
            event: ProjectEvent::ProjectRenamed { title },
            ..
        }
        | Event::Thread {
            event: ThreadEvent::ThreadRenamed { title },
            ..
        } => vec![("title", title)],
        Event::Thread {
            event: ThreadEvent::ThreadCreated { spec, .. },
            ..
        } => vec![("title", &spec.title), ("profile", &spec.profile.0)],
        _ => Vec::new(),
    }
}

impl sealed::StreamState for ProjectStream {
    type Id = ProjectId;
    type Event = botd_domain::ProjectEvent;

    fn empty(id: ProjectId) -> Self {
        Self::new(id)
    }

    fn stream_id(&self) -> StreamId {
        StreamId::Project(self.id())
    }

    fn version(&self) -> StreamVersion {
        Self::version(self)
    }

    fn fold(&mut self, event: &Self::Event, at: Timestamp) -> Result<(), Ignored> {
        self.apply(event, at)
    }

    fn wrap(&self, event: Self::Event) -> Event {
        Event::Project {
            project: self.id(),
            event,
        }
    }

    fn unwrap(event: Event) -> Option<Self::Event> {
        match event {
            Event::Project { event, .. } => Some(event),
            Event::Thread { .. } | Event::Bot { .. } => None,
        }
    }

    fn write_changed(&self, db: &mut Transaction<'_>, _: StreamVersion) -> Result<(), StoreError> {
        self.write_all(db)
    }

    fn write_all(&self, db: &mut Transaction<'_>) -> Result<(), StoreError> {
        let Some(p) = self.project() else {
            return Ok(());
        };
        db.execute(
            "INSERT INTO rm_projects (project_id, title, root, removed, created_at)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (project_id) DO UPDATE SET title = EXCLUDED.title,
                 root = EXCLUDED.root, removed = EXCLUDED.removed,
                 created_at = EXCLUDED.created_at",
            params![
                p.id().to_string(),
                nul_free(p.title()),
                nul_free(p.root()),
                p.is_removed(),
                p.created_at().0
            ],
        )?;
        Ok(())
    }
}

impl sealed::StreamState for ThreadStream {
    type Id = ThreadId;
    type Event = ThreadEvent;

    fn empty(id: ThreadId) -> Self {
        Self::new(id)
    }

    fn stream_id(&self) -> StreamId {
        StreamId::Thread(self.id())
    }

    fn version(&self) -> StreamVersion {
        Self::version(self)
    }

    fn fold(&mut self, event: &ThreadEvent, at: Timestamp) -> Result<(), Ignored> {
        self.apply(event, at)
    }

    fn wrap(&self, event: ThreadEvent) -> Event {
        Event::Thread {
            thread: self.id(),
            event,
        }
    }

    fn unwrap(event: Event) -> Option<ThreadEvent> {
        match event {
            Event::Thread { event, .. } => Some(event),
            Event::Project { .. } | Event::Bot { .. } => None,
        }
    }

    fn write_changed(
        &self,
        db: &mut Transaction<'_>,
        since: StreamVersion,
    ) -> Result<(), StoreError> {
        let Some(thread) = self.thread() else {
            return Ok(());
        };
        write_thread(db, thread)?;
        for turn in thread.turns_changed_after(since) {
            write_turn(db, thread.id(), turn)?;
        }
        for (n, item) in thread.items_changed_after(since) {
            write_item(db, thread.id(), n, item)?;
        }
        for (n, request) in thread.requests_changed_after(since) {
            write_request(db, thread.id(), n, request)?;
        }
        Ok(())
    }

    fn write_all(&self, db: &mut Transaction<'_>) -> Result<(), StoreError> {
        let Some(thread) = self.thread() else {
            return Ok(());
        };
        write_thread(db, thread)?;
        for turn in thread.turns() {
            write_turn(db, thread.id(), turn)?;
        }
        for (n, item) in thread.items().iter().enumerate() {
            write_item(db, thread.id(), n, item)?;
        }
        for (n, request) in thread.requests().iter().enumerate() {
            write_request(db, thread.id(), n, request)?;
        }
        Ok(())
    }
}

impl sealed::StreamState for BotStream {
    type Id = BotId;
    type Event = BotEvent;

    fn empty(id: BotId) -> Self {
        Self::new(id)
    }

    fn stream_id(&self) -> StreamId {
        StreamId::Bot(self.id())
    }

    fn version(&self) -> StreamVersion {
        Self::version(self)
    }

    fn fold(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        self.apply(event, at)
    }

    fn bind_peer(
        &mut self,
        task: botd_domain::TaskId,
        command: botd_domain::CommandId,
        hops: botd_domain::Hops,
    ) -> Result<(), StoreError> {
        self.bind_peer_task(task, command, hops)
            .map_err(|_| StoreError::corrupt("inconsistent peer task"))
    }

    fn wrap(&self, event: BotEvent) -> Event {
        Event::Bot {
            bot: self.id(),
            event,
        }
    }

    fn unwrap(event: Event) -> Option<BotEvent> {
        match event {
            Event::Bot { event, .. } => Some(event),
            Event::Project { .. } | Event::Thread { .. } => None,
        }
    }

    fn write_changed(&self, db: &mut Transaction<'_>, _: StreamVersion) -> Result<(), StoreError> {
        self.write_all(db)
    }

    fn write_all(&self, db: &mut Transaction<'_>) -> Result<(), StoreError> {
        let Some(bot) = self.bot() else {
            return Ok(());
        };
        let standing = bot.standing();
        db.execute(
            "INSERT INTO rm_bots (bot_id, name, description, standing_thread,
                 standing_profile, removed, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (bot_id) DO UPDATE SET name = EXCLUDED.name,
                 description = EXCLUDED.description,
                 standing_thread = EXCLUDED.standing_thread,
                 standing_profile = EXCLUDED.standing_profile,
                 removed = EXCLUDED.removed, created_at = EXCLUDED.created_at",
            params![
                bot.id().to_string(),
                bot.name().as_str(),
                nul_free(bot.description()),
                standing.map(|s| s.thread.to_string()),
                standing.map(|s| nul_free(&s.profile().0)),
                bot.is_removed(),
                bot.created_at().0
            ],
        )?;
        Ok(())
    }
}

fn write_thread(db: &mut Transaction<'_>, thread: &Thread) -> Result<(), StoreError> {
    let active = thread.in_flight_turn();
    let queued = thread
        .turns()
        .iter()
        .filter(|t| t.phase() == TurnPhase::Queued)
        .count();
    db.execute(
        "INSERT INTO rm_threads (thread_id, project_id, title, profile, model,
             permission_mode, archived, created_at, last_activity_at, turn_count, queued_turns,
             item_count, active_turn, active_phase, tools, origin, bot_id, opened_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
         ON CONFLICT (thread_id) DO UPDATE SET project_id = EXCLUDED.project_id,
             title = EXCLUDED.title, profile = EXCLUDED.profile, model = EXCLUDED.model,
             permission_mode = EXCLUDED.permission_mode, archived = EXCLUDED.archived,
             created_at = EXCLUDED.created_at, last_activity_at = EXCLUDED.last_activity_at,
             turn_count = EXCLUDED.turn_count, queued_turns = EXCLUDED.queued_turns,
             item_count = EXCLUDED.item_count, active_turn = EXCLUDED.active_turn,
             active_phase = EXCLUDED.active_phase, tools = EXCLUDED.tools,
             origin = EXCLUDED.origin, bot_id = EXCLUDED.bot_id,
             opened_by = EXCLUDED.opened_by",
        params![
            thread.id().to_string(),
            thread.project().to_string(),
            nul_free(thread.title()),
            nul_free(&thread.profile().0),
            json(thread.model())?,
            tag(&thread.permission_mode())?,
            thread.is_archived(),
            thread.created_at().0,
            thread.last_activity_at().0,
            int4(thread.turns().len())?,
            int4(queued)?,
            int(thread.items().len())?,
            active.map(|t| t.id().to_string()),
            active.map(|t| tag(&t.phase())).transpose()?,
            json(thread.tools())?,
            tag(&thread.origin())?,
            thread.role().bot().map(|b| b.to_string()),
            thread.opened_by().map(|b| b.to_string()),
        ],
    )?;
    Ok(())
}

fn write_turn(db: &mut Transaction<'_>, thread: ThreadId, turn: &Turn) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO rm_turns (thread_id, ordinal, turn_id, prompt_item, phase,
             settings, interrupt_requested, usage, outcome, checkpoint)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (thread_id, ordinal) DO UPDATE SET turn_id = EXCLUDED.turn_id,
             prompt_item = EXCLUDED.prompt_item, phase = EXCLUDED.phase,
             settings = EXCLUDED.settings, interrupt_requested = EXCLUDED.interrupt_requested,
             usage = EXCLUDED.usage, outcome = EXCLUDED.outcome,
             checkpoint = EXCLUDED.checkpoint",
        params![
            thread.to_string(),
            int4(turn.ordinal())?,
            turn.id().to_string(),
            turn.prompt().to_string(),
            tag(&turn.phase())?,
            opt_json(turn.settings())?,
            turn.interrupt_requested(),
            opt_json(turn.usage().as_ref())?,
            opt_json(turn.outcome())?,
            opt_json(turn.checkpoint())?,
        ],
    )?;
    Ok(())
}

fn write_item(
    db: &mut Transaction<'_>,
    thread: ThreadId,
    position: usize,
    item: &Item,
) -> Result<(), StoreError> {
    let content = match item.content() {
        ItemContent::UserMessage(m) => StoredContent::User(m.clone()),
        ItemContent::Harness(p) => StoredContent::Harness(p.clone()),
    };
    let (result_kind, exit_code, is_error) = match item.result() {
        None => (None, None, None),
        Some(ItemResult::Command { exit_code, .. }) => (Some("command"), *exit_code, None),
        Some(ItemResult::Tool { is_error, .. }) => (Some("tool"), None, Some(*is_error)),
    };
    db.execute(
        "INSERT INTO rm_items (thread_id, position, item_id, turn_id, status, content,
             result_kind, exit_code, is_error)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (thread_id, position) DO UPDATE SET item_id = EXCLUDED.item_id,
             turn_id = EXCLUDED.turn_id, status = EXCLUDED.status, content = EXCLUDED.content,
             result_kind = EXCLUDED.result_kind, exit_code = EXCLUDED.exit_code,
             is_error = EXCLUDED.is_error",
        params![
            thread.to_string(),
            int(position)?,
            item.id().to_string(),
            item.turn().to_string(),
            tag(&item.status())?,
            json(&content)?,
            result_kind,
            exit_code,
            is_error,
        ],
    )?;
    // The body sits in its own table so that a transcript window never reads it.
    if let Some(result) = item.result() {
        db.execute(
            "INSERT INTO rm_item_results (thread_id, item_id, result)
             VALUES ($1, $2, $3)
             ON CONFLICT (thread_id, item_id) DO UPDATE SET result = EXCLUDED.result",
            params![thread.to_string(), item.id().to_string(), json(result)?],
        )?;
    }
    Ok(())
}

fn write_request(
    db: &mut Transaction<'_>,
    thread: ThreadId,
    position: usize,
    request: &Request,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO rm_requests (thread_id, position, request_id, turn_id, details,
             resolution)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (thread_id, position) DO UPDATE SET request_id = EXCLUDED.request_id,
             turn_id = EXCLUDED.turn_id, details = EXCLUDED.details,
             resolution = EXCLUDED.resolution",
        params![
            thread.to_string(),
            int(position)?,
            request.id().to_string(),
            request.turn().to_string(),
            json(request.details())?,
            opt_json(request.resolution())?,
        ],
    )?;
    Ok(())
}

fn opt_json<T: Serialize>(value: Option<&T>) -> Result<Option<String>, StoreError> {
    value.map(json).transpose()
}
