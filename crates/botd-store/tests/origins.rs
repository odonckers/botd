//! What the store keeps of who wrote a fact, and the reads that say whom a
//! stream's work acts for.

mod support;

use botd_domain::{
    ActivityAnswer, ActivityFilter, ActivityQuery, Address, BotName, CommandId, EngineCommand,
    InboxId, InboxSource, Origin, StreamId, ThreadCommand, ThreadStream, TurnId,
};
use botd_store::testing::identity;
use botd_store::{
    Batch, Decision, EffectKind, EventRef, LogReader, NewEffect, NewStep, StepSink, Store, Viewer,
};
use support::{TestDatabase, batch, commit, create_thread, effect, message, open, thread_id};

fn alice() -> Address {
    identity().bot(&BotName::new("alice").unwrap()).unwrap()
}

/// Alice's tool call, for the person who runs the daemon.
fn by_alice() -> Origin {
    identity().tool_origin(alice(), &[identity().owner().clone()])
}

fn cmd(n: u128) -> CommandId {
    CommandId::from_u128(n)
}

fn with_origin<E>(origin: Origin, mut batch: Batch<E>) -> Batch<E> {
    batch.origin = origin;
    batch
}

/// A thread whose creation is the person's and whose first message is
/// `by`'s.
fn thread_with_message(store: &mut Store, n: u8, by: Origin) -> (ThreadStream, TurnId) {
    let id = thread_id(n);
    let n = u128::from(n);
    let created = ThreadStream::new(id).decide(&create_thread());
    let (state, _) = commit(
        store,
        ThreadStream::new(id),
        batch(cmd(n * 10), 1_000, created),
    );
    let turn = TurnId::from_u128(n + 1);
    let sent = state.decide(&ThreadCommand::SendMessage {
        turn,
        item: botd_domain::ItemId::from_u128(n + 2),
        message: message("hello"),
    });
    let (state, _) = commit(
        store,
        state,
        with_origin(by, batch(cmd(n * 10 + 1), 2_000, sent)),
    );
    (state, turn)
}

#[test]
fn the_origin_of_a_turn_and_an_inbox_item_is_found_by_its_id() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let (state, turn) = thread_with_message(&mut store, 1, by_alice());
    let item = InboxId::from_u128(77);
    let queued = state.decide_engine(&EngineCommand::QueueInbox {
        item,
        source: InboxSource::Restart,
        text: "again".to_owned(),
        hops: botd_domain::Hops::ZERO,
    });
    let (_, _) = commit(
        &mut store,
        state,
        with_origin(
            identity().daemon_origin(&[alice()]),
            batch(cmd(30), 3_000, queued),
        ),
    );

    let thread = thread_id(1);
    let mut found = |event| store.read(|r| r.origin_of(thread, event)).unwrap();
    assert_eq!(found(EventRef::TurnQueued(turn)), Some(by_alice()));
    assert_eq!(
        found(EventRef::InboxQueued(item)),
        Some(identity().daemon_origin(&[alice()]))
    );
    // Nothing of that id, and an id of another thread's, are none.
    assert_eq!(found(EventRef::TurnQueued(TurnId::from_u128(999))), None);
    assert_eq!(
        store
            .read(|r| r.origin_of(thread_id(2), EventRef::TurnQueued(turn)))
            .unwrap(),
        None
    );
}

#[test]
fn a_pending_effect_keeps_the_origin_it_was_added_with() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let stream = StreamId::Thread(thread_id(1));
    let created = ThreadStream::new(thread_id(1)).decide(&create_thread());
    let mut owing = batch(cmd(1), 1_000, created);
    let mut owed: NewEffect = effect(cmd(2), stream);
    owed.origin = by_alice();
    owed.kind = EffectKind("test.deliver".to_owned());
    if let Decision::Accept { effects, .. } = &mut owing.decision {
        effects.push(owed);
    }
    commit(&mut store, ThreadStream::new(thread_id(1)), owing);
    let pending = store.read(|r| r.pending_effects(None, 10)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].origin, Some(by_alice()));
}

#[test]
fn from_finds_what_an_author_wrote_among_events_and_steps() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    thread_with_message(&mut store, 1, by_alice());
    let recorder = botd_store::Recorder::start(
        db.target(),
        botd_store::Durability::Full,
        StepSink::inline_only(),
        botd_store::Redactor::new(),
        botd_store::RecorderSettings::default(),
        identity().daemon_origin(&[]),
    )
    .unwrap();
    recorder.record(NewStep::point(
        by_alice(),
        botd_domain::StepKind::PromptSent,
        "hello",
    ));
    assert!(recorder.flush(std::time::Duration::from_secs(20)));

    let mut reader = LogReader::open(db.target()).unwrap();
    let mut kinds = |from: &str| -> Vec<String> {
        let query = ActivityQuery::Filter(Box::new(ActivityFilter {
            from: Some(from.parse().unwrap()),
            ..ActivityFilter::default()
        }));
        match reader.query(&Viewer::Admin, &query).unwrap() {
            ActivityAnswer::Rows { rows, .. } => rows.into_iter().map(|r| r.kind).collect(),
            other => panic!("not rows: {other:?}"),
        }
    };
    assert_eq!(kinds("alice@test"), ["event.turn_queued", "prompt.sent"]);
    assert_eq!(
        kinds("owen@test"),
        ["event.thread_created"],
        "the person's own event, not the bot's"
    );
    assert_eq!(kinds("nobody@test"), Vec::<String>::new());
}

/// What `EXPLAIN` says a statement is run with, with sequential scans off so
/// a small table does not hide the index.
fn plan(db: &TestDatabase, statement: &str) -> String {
    let session = db.session();
    session.execute("SET enable_seqscan = off");
    session.column(&format!("EXPLAIN {statement}")).join("\n")
}

#[test]
fn the_author_filter_and_the_origin_lookup_use_their_indexes() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    thread_with_message(&mut store, 1, by_alice());
    let from = plan(
        &db,
        "SELECT id FROM activity WHERE origin->>'author' = 'alice@test'",
    );
    assert!(from.contains("events_author"), "{from}");
    assert!(from.contains("steps_author"), "{from}");
    let lookup = plan(
        &db,
        &format!(
            "SELECT origin FROM events WHERE stream = 'thread:{}' AND type = 'turn_queued'
             ORDER BY version DESC LIMIT 1",
            thread_id(1)
        ),
    );
    assert!(lookup.contains("events_origin_roots"), "{lookup}");
}

#[test]
fn unreadable_event_origin_cannot_be_used_as_legacy_owner_authority() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    // Simulate a future writer during insert. Never edit a committed event.
    db.session().execute(
        "CREATE FUNCTION future_origin() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.type = 'turn_queued' THEN
                 NEW.origin := CASE WHEN NEW.stream = 'thread:' || TG_ARGV[0]
                                    THEN 'null'::jsonb
                                    WHEN NEW.stream = 'thread:' || TG_ARGV[1]
                                    THEN jsonb_set(NEW.origin, '{via,type}', to_jsonb('future'::text))
                                    WHEN NEW.stream = 'thread:' || TG_ARGV[2]
                                    THEN jsonb_set(NEW.origin, '{on_behalf_of}', jsonb_build_array(NEW.origin->'author'))
                                    ELSE NULL END;
             END IF;
             RETURN NEW;
         END $$;",
    );
    db.session().execute(&format!(
        "CREATE TRIGGER future_writer BEFORE INSERT ON events FOR EACH ROW
         EXECUTE FUNCTION future_origin('{}','{}','{}')",
        thread_id(1),
        thread_id(3),
        thread_id(4)
    ));
    let (_, unknown) = thread_with_message(&mut store, 1, by_alice());
    let (_, old) = thread_with_message(&mut store, 2, by_alice());
    store
        .read(|r| r.load::<ThreadStream>(thread_id(1)))
        .unwrap();
    assert_eq!(
        store
            .read(|r| r.required_origin_of(thread_id(2), EventRef::TurnQueued(old)))
            .unwrap(),
        None
    );
    assert!(
        store
            .read(|r| r.origin_of(thread_id(1), EventRef::TurnQueued(unknown)))
            .is_err()
    );
    assert!(
        store
            .read(|r| r.required_origin_of(thread_id(1), EventRef::TurnQueued(old)))
            .is_err()
    );
    for n in [3, 4] {
        let (_, turn) = thread_with_message(&mut store, n, by_alice());
        store
            .read(|r| r.load::<ThreadStream>(thread_id(n)))
            .unwrap();
        assert!(
            store
                .read(|r| r.origin_of(thread_id(n), EventRef::TurnQueued(turn)))
                .is_err()
        );
    }
}
