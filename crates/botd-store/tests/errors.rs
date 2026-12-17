//! A storage failure says what kind it is, so the engine can branch on it.

mod support;

use std::time::{Duration, Instant};

use botd_domain::{CommandId, ThreadStream};
use botd_store::{CommitError, Durability, ErrorKind, OpenError, Store, Target, WRITE_LOCK};
use support::{TestDatabase, batch, create_thread, open, thread_id};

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
        "BEGIN; SELECT pg_advisory_xact_lock({WRITE_LOCK})"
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
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "postgresql://botd@{}/botd",
        dir.path().display().to_string().replace('/', "%2F")
    );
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

#[test]
fn text_with_a_nul_is_unencodable_not_a_storage_failure() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let project = botd_domain::ProjectId::from_u128(9);
    let decided =
        botd_domain::ProjectStream::new(project).decide(&botd_domain::ProjectCommand::Create {
            title: "a\0b".to_owned(),
            root: "/src".to_owned(),
        });
    let err = store
        .commit(
            botd_domain::ProjectStream::new(project),
            batch(CommandId::from_u128(1), 1, decided),
        )
        .unwrap_err();
    assert!(matches!(err, CommitError::Unencodable { .. }), "{err:?}");
}
