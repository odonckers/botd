//! The activity log: the `steps` table and its views, steps that commit with
//! a command, and the recorder that writes the rest without making anyone
//! wait.

mod support;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use botd_domain::{CommandId, ContentHash, StepKind, ThreadStream, TurnId};
use botd_store::{
    Attachments, Durability, NewStep, Recorder, RecorderSettings, Redactor, SpanId, StepSink,
};
use serde_json::json;
use support::{
    Session, TestDatabase, batch, commit, count, create_thread, message, open, thread_id,
};
use uuid::Uuid;

fn recorder_with(
    db: &TestDatabase,
    sink: StepSink,
    redactor: Redactor,
    settings: RecorderSettings,
) -> Recorder {
    drop(open(db));
    Recorder::start(
        db.target(),
        Durability::Full,
        sink,
        redactor,
        settings,
        botd_store::testing::origin(),
    )
    .unwrap()
}

fn recorder(db: &TestDatabase) -> Recorder {
    recorder_with(
        db,
        StepSink::inline_only(),
        Redactor::new(),
        RecorderSettings::default(),
    )
}

const FLUSH: Duration = Duration::from_secs(20);

fn restore_schema_1(session: &Session) {
    session.execute(support::UNDO_READERS);
    session.execute(
        "DROP VIEW spans, activity;
         DROP FUNCTION botd_event_uuid, botd_event_sequence;
         DROP INDEX events_thread, events_recorded_at;
         DROP TABLE steps;
         ALTER TABLE events DROP COLUMN origin;
         UPDATE meta SET value = '1' WHERE key = 'schema_version'",
    );
}

#[test]
fn an_empty_schema_1_database_migrates_without_inventing_history() {
    let db = TestDatabase::new();
    drop(open(&db));
    let session = db.session();
    restore_schema_1(&session);
    for _ in 0..2 {
        drop(open(&db));
        assert_eq!(
            session.scalar("SELECT value FROM meta WHERE key = 'schema_version'"),
            "5"
        );
        for table in [
            "events",
            "command_receipts",
            "steps",
            "activity",
            "spans",
            "peer_receipts",
        ] {
            assert_eq!(
                count(&session, &format!("SELECT count(*) FROM {table}")),
                0,
                "{table}"
            );
        }
    }
}

#[test]
fn a_database_at_schema_1_is_migrated_to_the_steps_table() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let thread = thread_id(1);
    let created = ThreadStream::new(thread).decide(&create_thread());
    commit(
        &mut store,
        ThreadStream::new(thread),
        batch(CommandId::from_u128(1), 1, created),
    );
    drop(store);
    let session = db.session();
    let event = "SELECT json_build_array(sequence, stream, version, command_id, recorded_at,
                 schema_version, type, payload)::text FROM events";
    let receipt = "SELECT row_to_json(r)::text FROM command_receipts r";
    let before = (session.scalar(event), session.scalar(receipt));
    restore_schema_1(&session);
    drop(open(&db));
    assert_eq!(
        session.scalar("SELECT value FROM meta WHERE key = 'schema_version'"),
        "5"
    );
    assert_eq!(count(&session, "SELECT count(*) FROM steps"), 0);
    assert_eq!(count(&session, "SELECT count(*) FROM activity"), 1);
    assert_eq!(count(&session, "SELECT count(*) FROM spans"), 0);
    assert_eq!(count(&session, "SELECT count(*) FROM peer_receipts"), 0);
    assert_eq!((session.scalar(event), session.scalar(receipt)), before);
    support::assert_log_intact(&db);
}

#[test]
fn a_step_cannot_be_rewritten_or_removed() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::PromptSent,
        "one",
    ));
    assert!(rec.flush(FLUSH));
    let session = db.session();
    for sql in [
        "UPDATE steps SET summary = 'x'",
        "DELETE FROM steps",
        "TRUNCATE steps",
    ] {
        let error = session.try_execute(sql).expect_err(sql);
        let message = error.as_db_error().map(|e| e.message().to_owned());
        assert!(
            message.is_some_and(|m| m.contains("append-only")),
            "{sql}: {error:?}"
        );
    }
    assert_eq!(count(&session, "SELECT count(*) FROM steps"), 1);
}

#[test]
fn the_table_refuses_rows_that_break_its_shape() {
    let db = TestDatabase::new();
    drop(open(&db));
    let session = db.session();
    let row = |id: Uuid, phase: &str, span: &str| {
        format!(
            "INSERT INTO steps (id, at, kind, phase, span, origin, summary)
             VALUES ('{id}', now(), 'k', '{phase}', {span}, '{{}}', 's')"
        )
    };
    let span = format!("'{}'", Uuid::now_v7());
    assert!(
        session
            .try_execute(&row(Uuid::new_v4(), "point", "NULL"))
            .is_err(),
        "a version 4 id"
    );
    assert!(
        session
            .try_execute(&row(Uuid::now_v7(), "point", &span))
            .is_err(),
        "a point with a span"
    );
    assert!(
        session
            .try_execute(&row(Uuid::now_v7(), "start", "NULL"))
            .is_err(),
        "a start with no span"
    );
    assert!(
        session
            .try_execute(&row(Uuid::now_v7(), "middle", &span))
            .is_err(),
        "an unknown phase"
    );
    session.execute(&row(Uuid::now_v7(), "point", "NULL"));
}

#[test]
fn the_activity_view_lists_steps_and_events_as_one_log() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let turn = TurnId::from_u128(0x55);
    let fresh = ThreadStream::new(t);
    let created = fresh.decide(&create_thread());
    let (state, _) = commit(
        &mut store,
        fresh,
        batch(CommandId::from_u128(1), 1_000, created),
    );
    let sent = state.decide(&botd_domain::ThreadCommand::SendMessage {
        turn,
        item: botd_domain::ItemId::from_u128(0x56),
        message: message("hello"),
    });
    commit(
        &mut store,
        state,
        batch(CommandId::from_u128(2), 2_000, sent),
    );

    let rec = recorder(&db);
    rec.record(
        NewStep::point(botd_store::testing::origin(), StepKind::PromptSent, "hello")
            .on_thread(t)
            .in_turn(turn)
            .with_body(json!({ "text": "hello" })),
    );
    assert!(rec.flush(FLUSH));

    let session = db.session();
    let kinds = session.column(&format!(
        "SELECT kind FROM activity WHERE thread = '{t}' ORDER BY at"
    ));
    assert_eq!(
        kinds,
        ["event.thread_created", "event.turn_queued", "prompt.sent"]
    );
    // An event's row carries what its stream and payload say.
    assert_eq!(
        session.scalar("SELECT turn FROM activity WHERE kind = 'event.turn_queued'"),
        turn.to_string()
    );
    assert_eq!(
        session.scalar("SELECT session FROM activity WHERE kind = 'event.turn_queued'"),
        t.to_string()
    );
    assert_eq!(
        session.scalar(
            "SELECT extract(epoch FROM at)::bigint FROM activity WHERE kind = 'event.turn_queued'"
        ),
        "2"
    );
    // Its id is the UUID of its sequence, which reads back.
    assert_eq!(
        session.column(
            "SELECT botd_event_sequence(id) FROM activity
             WHERE kind LIKE 'event.%' ORDER BY 1"
        ),
        ["1", "2"]
    );
    assert_eq!(
        session.scalar("SELECT botd_event_sequence(id) FROM activity WHERE kind = 'prompt.sent'"),
        "NULL"
    );
    assert_eq!(
        session.scalar("SELECT body->>'type' FROM activity WHERE kind = 'event.turn_queued'"),
        "turn_queued"
    );
    assert_eq!(
        session.scalar("SELECT origin->>'author' FROM activity WHERE kind = 'prompt.sent'"),
        "owen@test"
    );
}

#[test]
fn an_event_with_a_nul_in_its_payload_does_not_break_the_view() {
    let db = TestDatabase::new();
    drop(open(&db));
    let session = db.session();
    // The store refuses to write one now, but a log imported from before
    // that may hold one, and `jsonb` cannot.
    session.execute(
        "INSERT INTO events (sequence, stream, version, command_id, recorded_at,
             schema_version, type, payload)
         VALUES (1, 'thread:00000000-0000-0000-0000-000000000001', 1, 'c', 1000, 2, 'odd',
             '{\"type\":\"odd\",\"text\":\"a\\u0000b\"}'),
                (2, 'thread:00000000-0000-0000-0000-000000000001', 2, 'c', 1000, 2, 'plain',
             '{\"type\":\"plain\"}')",
    );
    assert_eq!(count(&session, "SELECT count(*) FROM activity"), 2);
    assert_eq!(
        session
            .scalar("SELECT coalesce(body::text, 'none') FROM activity WHERE kind = 'event.odd'"),
        "none"
    );
    assert_eq!(
        session.scalar("SELECT body::text FROM activity WHERE kind = 'event.plain'"),
        r#"{"type": "plain"}"#
    );
}

#[test]
fn the_spans_view_pairs_starts_with_ends_and_shows_open_ones() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let t0 = SystemTime::now() - Duration::from_secs(60);
    let done = SpanId::new();
    let open_span = SpanId::new();
    rec.record(
        NewStep::start(
            botd_store::testing::origin(),
            StepKind::ToolCall,
            done,
            "ls",
        )
        .at(t0)
        .with_body(json!({ "in": 1 })),
    );
    rec.record(
        NewStep::end(
            botd_store::testing::origin(),
            StepKind::ToolCall,
            done,
            "ls",
        )
        .at(t0 + Duration::from_millis(2500))
        .with_body(json!({ "out": 2 })),
    );
    rec.record(
        NewStep::start(
            botd_store::testing::origin(),
            StepKind::ModelWait,
            open_span,
            "waiting",
        )
        .at(t0),
    );
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::PromptSent,
        "not a span",
    ));
    assert!(rec.flush(FLUSH));

    let session = db.session();
    assert_eq!(count(&session, "SELECT count(*) FROM spans"), 2);
    assert_eq!(
        session.scalar(
            "SELECT extract(epoch FROM duration)::text FROM spans WHERE kind = 'tool.call'"
        ),
        "2.500000"
    );
    assert_eq!(
        session
            .scalar("SELECT (start_body->>'in') || (end_body->>'out') FROM spans WHERE NOT open"),
        "12"
    );
    assert_eq!(
        session.scalar("SELECT ended IS NULL AND duration IS NULL FROM spans WHERE open"),
        "t"
    );
    assert_eq!(
        session.scalar("SELECT kind FROM spans WHERE open"),
        "model.wait"
    );
}

#[test]
fn span_ids_derived_from_the_same_source_meet_and_others_do_not() {
    let source = Uuid::now_v7();
    assert_eq!(
        SpanId::derived("turn", source),
        SpanId::derived("turn", source)
    );
    assert_ne!(
        SpanId::derived("turn", source),
        SpanId::derived("tool", source)
    );
    assert_ne!(
        SpanId::derived("turn", source),
        SpanId::derived("turn", Uuid::now_v7())
    );
}

#[test]
fn a_step_written_twice_leaves_one_row() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let step = rec.prepare(NewStep::point(
        botd_store::testing::origin(),
        StepKind::PromptSent,
        "once",
    ));
    rec.record_prepared(step.clone());
    assert!(rec.flush(FLUSH));
    rec.record_prepared(step.clone());
    rec.record_prepared(step);
    assert!(rec.flush(FLUSH));
    assert_eq!(count(&db.session(), "SELECT count(*) FROM steps"), 1);
}

#[test]
fn the_writer_reconnects_after_its_connection_is_cut() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::PromptSent,
        "before",
    ));
    assert!(rec.flush(FLUSH));
    let session = db.session();
    session.execute(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = current_database() AND pid <> pg_backend_pid()",
    );
    for n in 0..5 {
        rec.record(NewStep::point(
            botd_store::testing::origin(),
            StepKind::ReplyReceived,
            format!("after {n}"),
        ));
    }
    assert!(rec.flush(FLUSH));
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'reply.received'"
        ),
        5
    );
    assert_eq!(rec.stats().dropped, 0);
}

/// Holds `steps` locked on a connection of its own until it is released or
/// dropped, so the writer's insert waits.
struct Stall(Session);

impl Stall {
    fn new(db: &TestDatabase) -> Self {
        let session = db.session();
        session.execute("BEGIN; LOCK TABLE steps IN ACCESS EXCLUSIVE MODE");
        Self(session)
    }

    fn release(self) {
        self.0.execute("COMMIT");
    }
}

/// Waits until some statement of `db` waits on a lock, which is the writer's
/// insert when `steps` is stalled.
fn wait_until_a_writer_waits(db: &TestDatabase) {
    let session = db.session();
    let until = Instant::now() + Duration::from_secs(10);
    while count(
        &session,
        "SELECT count(*) FROM pg_locks
         WHERE NOT granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
    ) == 0
    {
        assert!(Instant::now() < until, "the writer never waited on the lock");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn recording_does_not_wait_for_a_stalled_writer() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let stall = Stall::new(&db);

    let (done, finished) = mpsc::channel();
    let recording = rec.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        for n in 0..2000 {
            recording.record(
                NewStep::point(
                    botd_store::testing::origin(),
                    StepKind::ReplyReceived,
                    format!("step {n}"),
                )
                .with_body(json!({ "n": n })),
            );
        }
        let _ = done.send(started.elapsed());
    });
    let took = finished
        .recv_timeout(Duration::from_secs(10))
        .expect("recording waited for the stalled writer");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(rec.stats().written, 0, "nothing could be written yet");

    stall.release();
    assert!(rec.flush(FLUSH));
    assert_eq!(
        count(
            &db.session(),
            "SELECT count(*) FROM steps WHERE kind = 'reply.received'"
        ),
        2000
    );
}

#[test]
fn a_full_queue_drops_the_oldest_steps_and_writes_log_dropped() {
    let db = TestDatabase::new();
    let rec = recorder_with(
        &db,
        StepSink::inline_only(),
        Redactor::new(),
        RecorderSettings {
            max_steps: 8,
            ..RecorderSettings::default()
        },
    );
    let stall = Stall::new(&db);
    // The writer takes this one and waits on the lock with it in hand.
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::ReplyReceived,
        "held",
    ));
    wait_until_a_writer_waits(&db);
    for n in 0..20 {
        rec.record(NewStep::point(
            botd_store::testing::origin(),
            StepKind::ReplyReceived,
            format!("step {n}"),
        ));
    }
    assert_eq!(rec.stats().queued, 8);
    assert_eq!(rec.stats().dropped, 12);

    stall.release();
    assert!(rec.flush(FLUSH));
    let session = db.session();
    let mut kept = session.column("SELECT summary FROM steps WHERE kind = 'reply.received'");
    kept.sort();
    let mut expected: Vec<String> = (12..20).map(|n| format!("step {n}")).collect();
    expected.push("held".to_owned());
    expected.sort();
    assert_eq!(kept, expected, "the newest eight and the one in hand");
    assert_eq!(
        session.scalar("SELECT body->>'count' FROM steps WHERE kind = 'log.dropped'"),
        "12"
    );
    assert_eq!(
        session.scalar("SELECT body->>'reason' FROM steps WHERE kind = 'log.dropped'"),
        "the queue was full"
    );
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'log.dropped'"
        ),
        1
    );
}

#[test]
fn a_flood_of_large_bodies_is_held_to_the_byte_bound() {
    let db = TestDatabase::new();
    let rec = recorder_with(
        &db,
        StepSink::inline_only(),
        Redactor::new(),
        RecorderSettings {
            max_bytes: 10_000,
            ..RecorderSettings::default()
        },
    );
    let stall = Stall::new(&db);
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::ReplyReceived,
        "held",
    ));
    wait_until_a_writer_waits(&db);
    for n in 0..10 {
        rec.record(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::ReplyReceived,
                format!("big {n}"),
            )
            .with_body(json!("x".repeat(4000))),
        );
    }
    // Two fit in 10 000 bytes with what else a step weighs.
    assert!(rec.stats().queued <= 3, "{:?}", rec.stats());
    assert!(rec.stats().dropped >= 7, "{:?}", rec.stats());
    let newest = rec.stats().queued;
    stall.release();
    assert!(rec.flush(FLUSH));
    assert_eq!(
        count(
            &db.session(),
            "SELECT count(*) FROM steps WHERE kind = 'reply.received'"
        ),
        i64::try_from(newest).unwrap() + 1
    );
}

#[test]
fn a_body_over_the_inline_limit_goes_to_an_attachment() {
    let db = TestDatabase::new();
    let dir = tempfile::tempdir().unwrap();
    let sink = StepSink::new(Arc::new(Attachments::open(dir.path()).unwrap()), 1024);
    let rec = recorder_with(
        &db,
        sink.clone(),
        Redactor::new(),
        RecorderSettings::default(),
    );
    let big = json!({ "output": "y".repeat(5000) });
    rec.record(
        NewStep::point(botd_store::testing::origin(), StepKind::ToolCall, "big")
            .with_body(big.clone()),
    );
    rec.record(
        NewStep::point(botd_store::testing::origin(), StepKind::ToolCall, "small")
            .with_body(json!({ "output": "z" })),
    );
    assert!(rec.flush(FLUSH));

    let session = db.session();
    assert_eq!(
        session.scalar("SELECT body IS NULL FROM steps WHERE summary = 'big'"),
        "t"
    );
    let hash: ContentHash = session
        .scalar("SELECT body_attachment FROM steps WHERE summary = 'big'")
        .parse()
        .unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(
        &mut Attachments::open(dir.path())
            .unwrap()
            .open_file(&hash)
            .unwrap(),
        &mut text,
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        big
    );
    assert_eq!(
        session.scalar("SELECT body->>'output' FROM steps WHERE summary = 'small'"),
        "z"
    );
    assert_eq!(
        session.scalar("SELECT body_attachment IS NULL FROM steps WHERE summary = 'small'"),
        "t"
    );

    // The limit is a setting that changes while botd runs.
    sink.set_inline_limit(0);
    rec.record(
        NewStep::point(
            botd_store::testing::origin(),
            StepKind::ToolCall,
            "now small too",
        )
        .with_body(json!({ "output": "z" })),
    );
    assert!(rec.flush(FLUSH));
    assert_eq!(
        session.scalar("SELECT body IS NULL FROM steps WHERE summary = 'now small too'"),
        "t"
    );
}

#[test]
fn a_body_that_cannot_be_attached_is_lost_and_never_fails_the_command() {
    let db = TestDatabase::new();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("attachments");
    let sink = StepSink::new(Arc::new(Attachments::open(&folder).unwrap()), 100);
    let rec = recorder_with(
        &db,
        sink.clone(),
        Redactor::new(),
        RecorderSettings::default(),
    );
    let mut store = open(&db);
    store.set_step_sink(sink);
    // The folder goes, and a file takes its place: nothing can be written.
    std::fs::remove_dir(&folder).unwrap();
    std::fs::write(&folder, b"in the way").unwrap();
    let big = json!({ "output": "y".repeat(500) });
    let bytes = big.to_string().len().to_string();

    // Through the writer: the step is written with its body marked lost,
    // not retried for ever, and nothing is dropped.
    rec.record(
        NewStep::point(botd_store::testing::origin(), StepKind::ToolCall, "queued")
            .with_body(big.clone()),
    );
    assert!(rec.flush(Duration::from_secs(5)), "the writer is stuck");

    // With a command: the command commits.
    let t = thread_id(1);
    let fresh = ThreadStream::new(t);
    let decided = fresh.decide(&create_thread());
    let mut with_big = batch(CommandId::from_u128(1), 1, decided);
    with_big.steps.push(
        rec.prepare(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::ToolCall,
                "committed",
            )
            .with_body(big),
        ),
    );
    commit(&mut store, fresh, with_big);

    let session = db.session();
    assert_eq!(count(&session, "SELECT count(*) FROM events"), 1);
    for summary in ["queued", "committed"] {
        assert_eq!(
            session.scalar(&format!(
                "SELECT body->'body_lost'->>'bytes' FROM steps WHERE summary = '{summary}'"
            )),
            bytes,
            "{summary}"
        );
        assert_eq!(
            session.scalar(&format!(
                "SELECT body_attachment IS NULL FROM steps WHERE summary = '{summary}'"
            )),
            "t"
        );
    }
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'log.dropped'"
        ),
        0
    );
}

#[test]
fn a_secret_never_reaches_the_table_by_either_path() {
    let db = TestDatabase::new();
    let redactor = Redactor::new();
    assert!(redactor.add("sk-live-0123456789"));
    let rec = recorder_with(
        &db,
        StepSink::inline_only(),
        redactor,
        RecorderSettings::default(),
    );
    let mut store = open(&db);
    store.set_step_sink(rec.sink().clone());

    rec.record(
        NewStep::point(
            botd_store::testing::origin(),
            StepKind::ToolCall,
            "curl -H sk-live-0123456789",
        )
        .with_body(json!({ "env": { "KEY": "sk-live-0123456789" }, "n\0ul": "a\0b" })),
    );
    let t = thread_id(3);
    let fresh = ThreadStream::new(t);
    let decided = fresh.decide(&create_thread());
    let mut with_step = batch(CommandId::from_u128(1), 1, decided);
    with_step.steps.push(
        rec.prepare(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::ToolCall,
                "again sk-live-0123456789",
            )
            .with_body(json!(["sk-live-0123456789"])),
        ),
    );
    commit(&mut store, fresh, with_step);
    assert!(rec.flush(FLUSH));

    let session = db.session();
    assert_eq!(count(&session, "SELECT count(*) FROM steps"), 2);
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps
             WHERE summary LIKE '%sk-live%' OR body::text LIKE '%sk-live%'"
        ),
        0
    );
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE summary LIKE '%[redacted]%'"
        ),
        2
    );
    // A NUL, which `jsonb` cannot hold, is stored as the replacement character.
    assert_eq!(
        session.scalar("SELECT body->>(E'n\\uFFFDul') FROM steps WHERE summary LIKE 'curl%'"),
        "a\u{FFFD}b"
    );
}

#[test]
fn a_step_that_belongs_to_a_command_commits_and_rolls_back_with_it() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let mut store = open(&db);
    let t = thread_id(1);
    let fresh = ThreadStream::new(t);
    let decided = fresh.decide(&create_thread());

    // Accepted: the events and the steps are there together.
    let mut accepted = batch(CommandId::from_u128(1), 1, decided.clone());
    accepted.steps.push(
        rec.prepare(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::PromptSent,
                "created",
            )
            .on_thread(t),
        ),
    );
    let (state, _) = commit(&mut store, fresh.clone(), accepted);
    let session = db.session();
    assert_eq!(count(&session, "SELECT count(*) FROM events"), 1);
    assert_eq!(count(&session, "SELECT count(*) FROM steps"), 1);

    // Retried: the command is a duplicate, and its steps are not written again.
    let mut retried = batch(CommandId::from_u128(1), 2, decided);
    retried.steps.push(
        rec.prepare(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::PromptSent,
                "created again",
            )
            .on_thread(t),
        ),
    );
    let again = store.commit(fresh.clone(), retried).unwrap();
    assert!(again.duplicate);
    assert_eq!(count(&session, "SELECT count(*) FROM steps"), 1);

    // Rejected: the refusal and its step are kept.
    let refused = state.decide(&botd_domain::ThreadCommand::Create {
        spec: botd_domain::ThreadSpec {
            project: support::PROJECT,
            title: "again".to_owned(),
            profile: botd_domain::ProfileId("claude".to_owned()),
            model: support::model("opus"),
            permission_mode: botd_domain::PermissionMode::ApprovalRequired,
            tools: botd_domain::Tools::all(),
            origin: botd_domain::ThreadOrigin::Session,
            ..botd_domain::ThreadSpec::for_test()
        },
    });
    assert!(refused.is_err());
    let mut rejected = batch(CommandId::from_u128(2), 3, refused);
    rejected.steps.push(
        rec.prepare(
            NewStep::point(
                botd_store::testing::origin(),
                StepKind::CommandRefused,
                "no",
            )
            .on_thread(t),
        ),
    );
    commit(&mut store, state.clone(), rejected);
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'command.refused'"
        ),
        1
    );

    // A command the store refuses writes none of its steps. This one was
    // decided against a state a version behind the stream.
    let mut behind = batch(
        CommandId::from_u128(3),
        4,
        state.decide(&botd_domain::ThreadCommand::Rename { title: "x".into() }),
    );
    behind.steps.push(rec.prepare(NewStep::point(
        botd_store::testing::origin(),
        StepKind::SessionStopped,
        "behind",
    )));
    let error = store.commit(fresh, behind).unwrap_err();
    assert!(
        matches!(error, botd_store::CommitError::VersionConflict { .. }),
        "{error:?}"
    );
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'session.stopped'"
        ),
        0
    );
}

#[test]
fn a_step_the_database_refuses_does_not_fail_the_command() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let mut store = open(&db);
    db.session().execute(
        "CREATE FUNCTION refuse_poison() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.kind = 'log.pruned' THEN RAISE EXCEPTION 'no poison'; END IF;
             RETURN NEW;
         END $$;
         CREATE TRIGGER poison BEFORE INSERT ON steps
             FOR EACH ROW EXECUTE FUNCTION refuse_poison()",
    );
    let t = thread_id(1);
    let fresh = ThreadStream::new(t);
    let decided = fresh.decide(&create_thread());
    let mut with_poison = batch(CommandId::from_u128(1), 1, decided);
    with_poison.steps = vec![
        rec.prepare(NewStep::point(
            botd_store::testing::origin(),
            StepKind::LogPruned,
            "refused",
        )),
        rec.prepare(NewStep::point(
            botd_store::testing::origin(),
            StepKind::SessionStarted,
            "kept?",
        )),
    ];
    commit(&mut store, fresh, with_poison);
    let session = db.session();
    assert_eq!(count(&session, "SELECT count(*) FROM events"), 1);
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'log.pruned'"
        ),
        0
    );

    // On the writer's path the bad step is dropped and the rest are kept.
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::LogPruned,
        "refused",
    ));
    rec.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::SessionStarted,
        "kept",
    ));
    assert!(rec.flush(FLUSH));
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE summary = 'kept'"
        ),
        1
    );
    assert_eq!(
        count(
            &session,
            "SELECT count(*) FROM steps WHERE kind = 'log.dropped'"
        ),
        1
    );
    assert!(
        session
            .scalar("SELECT body->>'reason' FROM steps WHERE kind = 'log.dropped'")
            .starts_with("refused:")
    );
}

#[test]
fn an_event_keeps_its_origin_and_a_row_from_before_origins_has_none() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let fresh = ThreadStream::new(thread_id(1));
    let created = fresh.decide(&create_thread());
    commit(
        &mut store,
        fresh,
        batch(CommandId::from_u128(1), 1_000, created),
    );
    // A row an older daemon wrote has no origin: a copy of the first event
    // on another thread, without one.
    let session = db.session();
    session.execute(&format!(
        "INSERT INTO events (sequence, stream, version, command_id, recorded_at, schema_version, type, payload)
         SELECT 99, 'thread:{}', 1, '00000000-0000-0000-0000-0000000000aa', recorded_at + 1, schema_version, type, payload
         FROM events WHERE sequence = 1",
        thread_id(2)
    ));
    let events = store.read(|r| r.events_after(None, 10)).unwrap();
    assert_eq!(events[0].origin, Some(support::origin()));
    assert_eq!(events.last().unwrap().origin, None);

    assert_eq!(
        session.column("SELECT coalesce(origin->>'author', '-') FROM activity ORDER BY at, id"),
        ["owen@test", "-"]
    );
}

#[test]
fn an_audit_is_visible_on_return_and_an_ignored_insert_is_an_error() {
    let db = TestDatabase::new();
    let rec = recorder(&db);
    let mut store = open(&db);
    let audit = rec.prepare(NewStep::point(
        botd_store::testing::origin(),
        StepKind::BotRememberDropped,
        "scoped memory write denied",
    ));
    store.commit_audit(audit.clone()).unwrap();
    let session = db.session();
    let sql = "SELECT count(*) FROM steps WHERE kind = 'bot.remember_dropped'";
    assert_eq!(count(&session, sql), 1);
    assert!(store.commit_audit(audit).is_err());
    assert_eq!(count(&session, sql), 1);
}
