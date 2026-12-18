//! A storage failure says what kind it is, so the engine can branch on it.

mod support;

use std::time::{Duration, Instant};

use botd_domain::{
    CommandId, ItemId, ProjectEvent, ProjectId, ProjectStream, StreamId, ThreadCommand,
    ThreadStream, Timestamp, TurnId,
};
use botd_store::{
    Batch, CommitError, Decision, Durability, EffectKind, ErrorKind, OpenError, Store, Target,
    WRITE_LOCK_TABLE,
};
use support::{
    TestDatabase, assert_log_intact, batch, commit, count, create_thread, effect, high_water,
    load_thread, message, open, thread_id,
};

fn open_kind(target: &Target) -> ErrorKind {
    match Store::open(target, Durability::Full) {
        Err(OpenError::Storage(e)) => e.kind(),
        Err(e) => panic!("unexpected {e}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
fn a_commit_that_waits_out_the_lock_timeout_is_busy() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let holder = db.session();
    holder.execute(&format!(
        "BEGIN; LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE"
    ));

    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    let started = Instant::now();
    let err = store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        )
        .unwrap_err();
    assert!(started.elapsed() >= Duration::from_secs(4), "waited");
    match err {
        CommitError::Storage(e) => assert_eq!(e.kind(), ErrorKind::Busy, "{e}"),
        other => panic!("{other:?}"),
    }
    holder.execute("ROLLBACK");
}

#[test]
fn a_database_whose_meta_is_not_readable_is_corrupt() {
    let db = TestDatabase::new();
    drop(open(&db));
    db.session()
        .execute("UPDATE meta SET value = 'x' WHERE key = 'schema_version'");
    assert_eq!(open_kind(db.target()), ErrorKind::Corrupt);
}

#[test]
fn an_unreadable_read_model_row_is_corrupt() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        )
        .unwrap();
    db.session()
        .execute("UPDATE rm_threads SET model = 'not json'");
    let err = store.read(|r| r.thread(t)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Corrupt, "{err}");
}

#[test]
fn a_server_that_is_not_there_is_an_io_error() {
    #[cfg(unix)]
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let url = format!(
        "postgresql://botd@{}/botd",
        dir.path().display().to_string().replace('/', "%2F")
    );
    // Windows has no PostgreSQL sockets: a loopback port nothing listens on.
    #[cfg(windows)]
    let url = "postgresql://botd@127.0.0.1:1/botd".to_owned();
    assert_eq!(open_kind(&Target::from_url(&url).unwrap()), ErrorKind::Io);
}

#[test]
fn a_database_that_does_not_exist_is_an_io_error() {
    let db = TestDatabase::new();
    assert_eq!(
        open_kind(&db.target().with_database("botd_test_missing")),
        ErrorKind::Io
    );
}

/// A project created and then renamed in one batch, the rename to `title`.
fn create_then_rename(title: &str) -> Batch<ProjectEvent> {
    Batch {
        command: CommandId::from_u128(1),
        recorded_at: Timestamp(1),
        steps: vec![],
        decision: Decision::Accept {
            events: vec![
                ProjectEvent::ProjectCreated {
                    title: "botd".to_owned(),
                    root: "/src".to_owned(),
                },
                ProjectEvent::ProjectRenamed {
                    title: title.to_owned(),
                },
            ],
            effects: vec![],
        },
    }
}

#[test]
fn a_nul_in_a_column_is_refused_at_the_event_that_holds_it_and_nothing_is_written() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let project = ProjectId::from_u128(9);
    let err = store
        .commit(ProjectStream::new(project), create_then_rename("a\0b"))
        .unwrap_err();
    match err {
        CommitError::Unencodable { index, reason } => {
            assert_eq!(index, 1);
            assert!(reason.contains("title"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(high_water(&mut store), None);
    assert_eq!(count(&db.session(), "SELECT count(*) FROM rm_projects"), 0);

    // The same batch without the NUL commits, so the NUL was the reason.
    store
        .commit(ProjectStream::new(project), create_then_rename("ab"))
        .unwrap();
}

#[test]
fn a_nul_in_a_thread_title_or_provider_is_refused_too() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    for field in ["title", "provider"] {
        let mut create = create_thread();
        let ThreadCommand::Create {
            title, provider, ..
        } = &mut create
        else {
            unreachable!()
        };
        match field {
            "title" => title.push('\0'),
            _ => provider.0.push('\0'),
        }
        let created = ThreadStream::new(t).decide(&create);
        let err = store
            .commit(
                ThreadStream::new(t),
                batch(CommandId::from_u128(1), 1, created),
            )
            .unwrap_err();
        assert!(
            matches!(&err, CommitError::Unencodable { index: 0, reason } if reason.contains(field)),
            "{field}: {err:?}"
        );
    }
    assert_eq!(high_water(&mut store), None);
}

/// Everything else in an event is JSON text, which escapes a NUL: a command's
/// output may be binary.
#[test]
fn a_nul_in_a_transcript_is_stored_and_read_back() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let mut state = ThreadStream::new(t);
    let created = state.decide(&create_thread());
    (state, _) = commit(
        &mut store,
        state,
        batch(CommandId::from_u128(1), 1, created),
    );
    let send = state.decide(&ThreadCommand::SendMessage {
        turn: TurnId::from_u128(2),
        item: ItemId::from_u128(3),
        message: message("a\0b"),
    });
    commit(&mut store, state, batch(CommandId::from_u128(2), 2, send));

    let loaded = load_thread(&mut store, t);
    let thread = loaded.thread().unwrap();
    assert!(
        format!("{:?}", thread.items()).contains("a\\0b"),
        "{:?}",
        thread.items()
    );
    assert_log_intact(&db);
}

#[test]
fn a_nul_in_an_effect_kind_is_refused_at_that_effect() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let project = ProjectId::from_u128(9);
    let target = StreamId::Project(project);
    let mut batch = create_then_rename("ab");
    let Decision::Accept { effects, .. } = &mut batch.decision else {
        unreachable!()
    };
    effects.push(effect(CommandId::from_u128(10), target));
    effects.push(effect(CommandId::from_u128(11), target));
    effects[1].kind = EffectKind("test\0deliver".to_owned());
    let err = store
        .commit(ProjectStream::new(project), batch)
        .unwrap_err();
    match err {
        CommitError::UnencodableEffect { index, reason } => {
            assert_eq!(index, 1);
            assert!(reason.contains("kind"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(high_water(&mut store), None);
}
