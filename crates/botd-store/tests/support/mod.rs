#![allow(dead_code, reason = "each test binary uses part of the support")]

//! Shared by the store's integration tests: fixtures, a dump of the
//! read-model tables, and a check of the log's integrity.
//!
//! The tables are the store's documented format (`event_log_format`), so
//! tests read them directly to check what a commit left in the database.

use std::collections::BTreeMap;

use botd_domain::{
    ClosedStatus, CommandId, EngineCommand, ItemId, ItemOutcome, ModelId, ModelSelection,
    PermissionMode, ProjectCommand, ProjectId, ProjectStream, ProviderContent, ProviderInstanceId,
    StreamId, ThreadCommand, ThreadId, ThreadStream, Timestamp, TurnCheckpoint, TurnId,
    TurnOutcome, TurnPhase, UserMessage,
};
use botd_store::{
    Batch, Committed, Decision, Durability, EffectKind, NewEffect, Outcome, Store, Stream,
};

pub use botd_store::testing::{Session, TestDatabase};

pub const PROJECT: ProjectId = ProjectId::from_u128(0x9);

pub fn thread_id(n: u8) -> ThreadId {
    ThreadId::from_u128(0x7000 + u128::from(n))
}

pub fn open(db: &TestDatabase) -> Store {
    Store::open(db.target(), Durability::Full).expect("open store")
}

pub fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

pub fn create_thread() -> ThreadCommand {
    ThreadCommand::Create {
        spec: botd_domain::ThreadSpec {
            project: PROJECT,
            title: "fix the parser".to_owned(),
            provider: ProviderInstanceId("claude".to_owned()),
            model: model("opus"),
            permission_mode: PermissionMode::ApprovalRequired,
            tools: botd_domain::Tools::all(),
            origin: botd_domain::ThreadOrigin::Session,
        },
    }
}

pub fn create_project() -> ProjectCommand {
    ProjectCommand::Create {
        title: "botd".to_owned(),
        root: "/src/botd".to_owned(),
    }
}

pub fn message(text: &str) -> UserMessage {
    UserMessage {
        text: text.to_owned(),
        attachments: vec![],
    }
}

/// Who the tests' commands are by: the person who runs the daemon, typing.
pub fn origin() -> botd_domain::Origin {
    let daemon = botd_domain::DaemonName::new("test").unwrap();
    botd_domain::Origin::on_device(
        botd_domain::Address::person("owen", &daemon),
        botd_domain::DeviceName::local(),
    )
}

/// A batch with the decision `decide` returned and no effects.
pub fn batch<E>(
    command: CommandId,
    at: i64,
    decided: Result<Vec<E>, botd_domain::Rejection>,
) -> Batch<E> {
    Batch {
        command,
        recorded_at: Timestamp(at),
        origin: origin(),
        steps: vec![],
        decision: match decided {
            Ok(events) => Decision::Accept {
                events,
                effects: vec![],
            },
            Err(rejection) => Decision::Reject(rejection),
        },
    }
}

pub fn effect(command: CommandId, target: StreamId) -> NewEffect {
    NewEffect {
        command,
        target,
        kind: EffectKind("test.deliver".to_owned()),
        schema_version: 1,
        payload: serde_json::json!({ "source": target.to_string() }),
    }
}

/// Commits and returns the new state and outcome, panicking on any error.
pub fn commit<S: Stream>(store: &mut Store, state: S, batch: Batch<S::Event>) -> (S, Outcome) {
    let Committed { state, outcome, .. } = store.commit(state, batch).expect("commit");
    (state, outcome)
}

/// The method path the lint suggests does not satisfy `read`'s higher-ranked bound.
#[allow(clippy::redundant_closure_for_method_calls)]
pub fn high_water(store: &mut Store) -> Option<botd_domain::Sequence> {
    store.read(|r| r.high_water()).expect("high water")
}

pub fn load_thread(store: &mut Store, id: ThreadId) -> ThreadStream {
    store.read(|r| r.load(id)).expect("load thread")
}

pub fn load_project(store: &mut Store, id: ProjectId) -> ProjectStream {
    store.read(|r| r.load(id)).expect("load project")
}

/// Every row of every read-model table, as the row's text, in text order,
/// keyed by table name.
pub fn dump_read_models(db: &TestDatabase) -> BTreeMap<String, Vec<String>> {
    let session = db.session();
    session
        .column(
            "SELECT tablename FROM pg_tables
             WHERE schemaname = 'public' AND tablename LIKE 'rm\\_%' ORDER BY 1",
        )
        .into_iter()
        .map(|table| {
            let rows = session.column(&format!("SELECT r::text FROM \"{table}\" r ORDER BY 1"));
            (table, rows)
        })
        .collect()
}

pub fn count(session: &Session, sql: &str) -> i64 {
    session.scalar(sql).parse().unwrap()
}

/// Checks that the log in the database is whole: sequences are 1..=n with no
/// gaps, every stream's versions are 1..=n, every event belongs to the
/// accepted receipt of its command and inside that receipt's range, every
/// accepted receipt's range holds exactly its command's events, no pending
/// effect has a receipt, and every pending effect's source command has one.
pub fn assert_log_intact(db: &TestDatabase) {
    let db = db.session();
    let n = count(&db, "SELECT count(*) FROM events");
    if n > 0 {
        assert_eq!(
            count(&db, "SELECT min(sequence) FROM events"),
            1,
            "sequences do not start at 1"
        );
        assert_eq!(
            count(&db, "SELECT max(sequence) FROM events"),
            n,
            "sequences have a gap"
        );
    }
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM (SELECT stream FROM events GROUP BY stream
                 HAVING min(version) != 1 OR max(version) != count(*)) s"
        ),
        0,
        "a stream's versions are not contiguous from 1"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM events e LEFT JOIN command_receipts r USING (command_id)
             WHERE r.command_id IS NULL OR r.rejection IS NOT NULL
                OR e.sequence < r.first_sequence OR e.sequence >= r.end_sequence
                OR e.stream != r.stream"
        ),
        0,
        "an event is outside its command's receipt"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM command_receipts r WHERE r.rejection IS NULL
               AND r.end_sequence - r.first_sequence
                   != (SELECT count(*) FROM events e WHERE e.command_id = r.command_id)"
        ),
        0,
        "a receipt's range does not hold exactly its events"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM pending_effects JOIN command_receipts USING (command_id)"
        ),
        0,
        "a pending effect already has a receipt"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM pending_effects p LEFT JOIN command_receipts r
                 ON r.command_id = p.source_command WHERE r.command_id IS NULL"
        ),
        0,
        "a pending effect has no source receipt"
    );
}

/// Asserts the read models in the database equal what a rebuild produces,
/// table by table and row by row.
pub fn assert_rebuild_equal(db: &TestDatabase) {
    let incremental = dump_read_models(db);
    open(db).rebuild().expect("rebuild");
    let rebuilt = dump_read_models(db);
    assert_eq!(
        incremental.keys().collect::<Vec<_>>(),
        rebuilt.keys().collect::<Vec<_>>()
    );
    for (table, rows) in &incremental {
        assert_eq!(rows, &rebuilt[table], "table {table} differs after rebuild");
    }
}

/// The next command a scripted engine gives a thread so that the thread
/// keeps moving through whole turns: queue, start, run, record items, end,
/// settle. `n` makes ids unique.
pub fn next_turn_step(
    stream: &ThreadStream,
    n: u128,
) -> Result<Vec<botd_domain::ThreadEvent>, botd_domain::Rejection> {
    let Some(thread) = stream.thread() else {
        return stream.decide(&create_thread());
    };
    if let Some(turn) = thread.in_flight_turn() {
        let id = turn.id();
        let command = match turn.phase() {
            TurnPhase::Starting => EngineCommand::ConfirmTurnStarted { turn: id },
            TurnPhase::Running if thread.items().iter().filter(|i| i.turn() == id).count() < 3 => {
                EngineCommand::RecordItem {
                    turn: id,
                    item: ItemId::from_u128(n),
                    content: ProviderContent::AssistantMessage {
                        text: format!("reply {n}"),
                    },
                    outcome: Some(ItemOutcome {
                        status: ClosedStatus::Completed,
                        result: None,
                    }),
                }
            }
            TurnPhase::Running | TurnPhase::WaitingOnUser => EngineCommand::ReportTurnEnded {
                turn: id,
                outcome: TurnOutcome::Completed,
            },
            _ => EngineCommand::SettleTurn {
                turn: id,
                checkpoint: TurnCheckpoint::NotCaptured,
            },
        };
        return stream.decide_engine(&command);
    }
    if let Some(turn) = thread.next_queued_turn() {
        return stream.decide_engine(&EngineCommand::StartTurn { turn: turn.id() });
    }
    stream.decide(&ThreadCommand::SendMessage {
        turn: TurnId::from_u128(n),
        item: ItemId::from_u128(n),
        message: message(&format!("message {n}")),
    })
}

/// Takes a database at the current schema back to what version 2 left, so a
/// test can migrate it forward again.
pub const UNDO_READERS: &str = r"
    DROP POLICY events_scoped ON events;
    ALTER TABLE events DISABLE ROW LEVEL SECURITY;
    DROP POLICY steps_scoped ON steps;
    ALTER TABLE steps DISABLE ROW LEVEL SECURITY;
    DROP TRIGGER steps_append_only ON steps;
    CREATE TRIGGER steps_append_only BEFORE UPDATE OR DELETE ON steps
        FOR EACH ROW EXECUTE FUNCTION botd_refuse_change('the activity log is append-only');
    DROP FUNCTION botd_steps_guard, botd_prune_steps(timestamptz),
        botd_ensure_bot_role(text, text[]), botd_ensure_session_role(text),
        botd_make_reader(text, text), botd_ensure_log_roles(text), botd_role_tag,
        botd_visible(text), botd_reader_hash(text);
    DROP TABLE botd_reach, botd_body_files;
    DROP INDEX steps_session;
    DROP INDEX steps_attachment;
    DROP INDEX steps_written;
    DROP INDEX events_written;
    -- The index and the views as version 2 made them, in terms of the stream.
    DROP VIEW spans;
    DROP VIEW activity;
    ALTER TABLE steps DROP COLUMN written_at;
    ALTER TABLE events DROP COLUMN written_at;
    DROP INDEX events_thread;
    DROP FUNCTION botd_stream_thread;
    CREATE INDEX events_thread ON events ((CASE WHEN stream LIKE 'thread:%' THEN substr(stream, 8) END));
    CREATE VIEW activity WITH (security_invoker = true) AS
    SELECT id, at, bot, session, thread, task, turn, kind, phase, span, origin, summary,
           body, body_attachment
    FROM steps
    UNION ALL
    SELECT botd_event_uuid(e.sequence),
           to_timestamp(e.recorded_at / 1000.0),
           NULL::text,
           CASE WHEN e.stream LIKE 'thread:%' THEN substr(e.stream, 8) END,
           CASE WHEN e.stream LIKE 'thread:%' THEN substr(e.stream, 8) END,
           NULL::text,
           e.doc->>'turn',
           'event.' || e.type,
           'point',
           NULL::uuid,
           '{}'::jsonb,
           left(e.payload, 200),
           e.doc,
           NULL::text
    FROM (SELECT events.*,
                 CASE WHEN position('\u0000' IN payload) > 0 THEN NULL ELSE payload::jsonb END AS doc
          FROM events) e;
    CREATE VIEW spans WITH (security_invoker = true) AS
    SELECT s.span, s.kind, s.bot, s.session, s.thread, s.task, s.turn, s.origin, s.summary,
           s.at AS started, e.at AS ended, e.at - s.at AS duration, e.id IS NULL AS open,
           s.id AS start_id, e.id AS end_id, s.body AS start_body, e.body AS end_body,
           s.body_attachment AS start_attachment, e.body_attachment AS end_attachment
    FROM steps s
    LEFT JOIN steps e ON e.span = s.span AND e.phase = 'end'
    WHERE s.phase = 'start';
    UPDATE meta SET value = '2' WHERE key = 'schema_version'";
