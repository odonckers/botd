//! A storage failure says what kind it is, so the engine can branch on it.

mod support;

use std::time::{Duration, Instant};

use botd_domain::{CommandId, ThreadStream};
use botd_store::{CommitError, Durability, ErrorKind, OpenError, Store};
use rusqlite::Connection;
use support::{batch, create_thread, open, thread_id};

fn open_kind(path: &std::path::Path) -> ErrorKind {
    match Store::open(path, Durability::Full) {
        Err(OpenError::Storage(e)) => e.kind(),
        Err(e) => panic!("unexpected {e}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
fn a_commit_that_waits_out_the_busy_timeout_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = open(&path);
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();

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
}

#[test]
fn a_file_that_is_not_a_database_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    std::fs::write(&path, vec![0x5a_u8; 8192]).unwrap();
    assert_eq!(open_kind(&path), ErrorKind::Corrupt);
}

#[test]
fn an_unreadable_read_model_row_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = open(&path);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        )
        .unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch("UPDATE rm_threads SET model = 'not json'")
        .unwrap();
    let err = store.read(|r| r.thread(t)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Corrupt, "{err}");
}

#[test]
fn a_folder_that_does_not_exist_is_an_io_error() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        open_kind(&dir.path().join("missing").join("botd.db")),
        ErrorKind::Io
    );
}
