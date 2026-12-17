#![allow(dead_code)]

//! Shared by the store's integration tests: fixtures, a dump of the
//! read-model tables, and a check of the log's integrity.
//!
//! The SQLite schema is the store's documented format (`event_log_format`),
//! so tests read the tables directly to check what a commit left on disk.

use std::collections::BTreeMap;
use std::path::Path;

use botd_domain::{
    ClosedStatus, CommandId, EngineCommand, ItemId, ItemOutcome, ModelId, ModelSelection,
    PermissionMode, ProjectCommand, ProjectId, ProjectStream, ProviderContent, ProviderInstanceId,
    StreamId, ThreadCommand, ThreadId, ThreadStream, Timestamp, TurnCheckpoint, TurnId,
    TurnOutcome, TurnPhase, UserMessage,
};
use botd_store::{
    Batch, Committed, Decision, Durability, EffectKind, NewEffect, Outcome, Store, Stream,
};
use rusqlite::{Connection, types::Value};

pub const PROJECT: ProjectId = ProjectId::from_u128(0x9);

pub fn thread_id(n: u8) -> ThreadId {
    ThreadId::from_u128(0x7000 + u128::from(n))
}

pub fn open(path: &Path) -> Store {
    Store::open(path, Durability::Full).expect("open store")
}

pub fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

pub fn create_thread() -> ThreadCommand {
    ThreadCommand::Create {
        project: PROJECT,
        title: "fix the parser".to_owned(),
        provider: ProviderInstanceId("claude".to_owned()),
        model: model("opus"),
        permission_mode: PermissionMode::ApprovalRequired,
        tools: botd_domain::Tools::all(),
        origin: botd_domain::ThreadOrigin::Session,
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

/// A batch with the decision `decide` returned and no effects.
pub fn batch<E>(
    command: CommandId,
    at: i64,
    decided: Result<Vec<E>, botd_domain::Rejection>,
) -> Batch<E> {
    Batch {
        command,
        recorded_at: Timestamp(at),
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
pub fn high_water(store: &Store) -> Option<botd_domain::Sequence> {
    store.read(|r| r.high_water()).expect("high water")
}

pub fn load_thread(store: &Store, id: ThreadId) -> ThreadStream {
    store.read(|r| r.load(id)).expect("load thread")
}

pub fn load_project(store: &Store, id: ProjectId) -> ProjectStream {
    store.read(|r| r.load(id)).expect("load project")
}

/// Every row of every read-model table, in key order, keyed by table name.
pub fn dump_read_models(path: &Path) -> BTreeMap<String, Vec<Vec<Value>>> {
    let db = Connection::open(path).expect("open raw");
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'rm\\_%' ESCAPE '\\' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = db
                .prepare(&format!("SELECT * FROM \"{table}\" ORDER BY 1, 2"))
                .unwrap();
            let columns = stmt.column_count();
            let rows = stmt
                .query_map([], |row| {
                    (0..columns).map(|i| row.get::<_, Value>(i)).collect()
                })
                .unwrap()
                .collect::<Result<Vec<Vec<Value>>, _>>()
                .unwrap();
            (table, rows)
        })
        .collect()
}

pub fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Checks that the log on disk is whole: sequences are 1..=n with no gaps,
/// every stream's versions are 1..=n, every event belongs to the accepted
/// receipt of its command and inside that receipt's range, every accepted
/// receipt's range holds exactly its command's events, no pending effect has
/// a receipt, and every pending effect's source command has one.
pub fn assert_log_intact(path: &Path) {
    let db = Connection::open(path).expect("open raw");
    let (n, min, max): (i64, Option<i64>, Option<i64>) = db
        .query_row(
            "SELECT COUNT(*), MIN(sequence), MAX(sequence) FROM events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    if n > 0 {
        assert_eq!((min, max), (Some(1), Some(n)), "sequences have a gap");
    }
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM (SELECT stream FROM events GROUP BY stream
                 HAVING MIN(version) != 1 OR MAX(version) != COUNT(*))"
        ),
        0,
        "a stream's versions are not contiguous from 1"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM events e LEFT JOIN command_receipts r USING (command_id)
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
            "SELECT COUNT(*) FROM command_receipts r WHERE r.rejection IS NULL
               AND r.end_sequence - r.first_sequence
                   != (SELECT COUNT(*) FROM events e WHERE e.command_id = r.command_id)"
        ),
        0,
        "a receipt's range does not hold exactly its events"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM pending_effects JOIN command_receipts USING (command_id)"
        ),
        0,
        "a pending effect already has a receipt"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM pending_effects p LEFT JOIN command_receipts r
                 ON r.command_id = p.source_command WHERE r.command_id IS NULL"
        ),
        0,
        "a pending effect has no source receipt"
    );
}

/// Asserts the read models on disk equal what a rebuild produces, table by
/// table and value by value.
pub fn assert_rebuild_equal(path: &Path) {
    let incremental = dump_read_models(path);
    open(path).rebuild().expect("rebuild");
    let rebuilt = dump_read_models(path);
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
