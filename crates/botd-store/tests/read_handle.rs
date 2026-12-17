//! A read-only handle reads on its own connection: it never creates or
//! migrates a database, and it reads one consistent snapshot while commits
//! are in flight.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use botd_domain::{CommandId, Event, Sequence, ThreadCommand, ThreadEvent, ThreadStream};
use botd_store::{Durability, ErrorKind, ReadHandle, Store};
use rusqlite::Connection;
use support::{batch, create_thread, open, thread_id};

#[test]
fn it_opens_only_a_database_the_store_created_and_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.db");
    assert!(ReadHandle::open(&missing).is_err());
    assert!(!missing.exists(), "a read handle created a file");

    let empty = dir.path().join("empty.db");
    Connection::open(&empty)
        .unwrap()
        .execute_batch("CREATE TABLE x (y)")
        .unwrap();
    assert!(
        ReadHandle::open(&empty).is_err(),
        "an unmigrated database opened"
    );
    let version: u32 = Connection::open(&empty)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 0, "a read handle migrated");

    let path = dir.path().join("botd.db");
    let store = open(&path);
    let handle = ReadHandle::open(&path).unwrap();
    assert_eq!(handle.log_id(), store.log_id());
}

#[test]
fn it_reads_the_last_commit_while_a_write_transaction_is_open() {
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
    let handle = ReadHandle::open(&path).unwrap();

    // Another writer is in the middle of a commit, holding the write lock.
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch(
            "BEGIN IMMEDIATE; UPDATE rm_threads SET title = 'uncommitted';
             INSERT INTO meta (key, value) VALUES ('in_flight', '1');",
        )
        .unwrap();
    let started = Instant::now();
    let (high_water, title) = handle
        .read(|r| Ok((r.high_water()?, r.thread(t)?.unwrap().title)))
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the read waited"
    );
    assert_eq!(high_water, Some(Sequence(1)));
    assert_eq!(title, "fix the parser");
    writer.execute_batch("ROLLBACK").unwrap();
}

/// A writer renames a thread over and over, one commit per rename; a reader
/// checks that each snapshot's read model and log agree.
#[test]
fn each_read_is_one_snapshot_while_commits_land() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let t = thread_id(1);
    let mut store = Store::open(&path, Durability::Normal).unwrap();
    let created = ThreadStream::new(t).decide(&create_thread());
    let mut state = store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        )
        .unwrap()
        .state;
    let handle = ReadHandle::open(&path).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let writer = {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            for n in 2..3000_u128 {
                let decided = state.decide(&ThreadCommand::Rename {
                    title: format!("title {n}"),
                });
                let at = i64::try_from(n).unwrap();
                state = store
                    .commit(state, batch(CommandId::from_u128(n), at, decided))
                    .unwrap()
                    .state;
            }
            done.store(true, Ordering::Relaxed);
        })
    };
    let mut reads = 0;
    let mut moved = 0;
    let mut last = None;
    while !done.load(Ordering::Relaxed) {
        let (high_water, thread, tail) = handle
            .read(|r| {
                let high_water = r.high_water()?;
                let thread = r.thread(t)?.unwrap();
                let tail = r.events_after(high_water.map(|s| Sequence(s.0 - 1)), 10)?;
                Ok((high_water, thread, tail))
            })
            .unwrap();
        assert_eq!(tail.len(), 1, "events after the high-water mark");
        let last_event = &tail[0];
        let expected_title = match &last_event.event {
            Event::Thread {
                event: ThreadEvent::ThreadRenamed { title },
                ..
            } => title.clone(),
            _ => "fix the parser".to_owned(),
        };
        assert_eq!(thread.title, expected_title, "read model and log disagree");
        assert_eq!(thread.last_activity_at, last_event.recorded_at);
        reads += 1;
        if last != high_water {
            moved += 1;
            last = high_water;
        }
    }
    writer.join().unwrap();
    println!("{reads} reads saw {moved} different high-water marks");
    assert!(moved > 10, "the reads did not overlap the commits");
}

#[test]
fn a_read_after_the_database_is_replaced_fails_until_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    drop(open(&path));
    let handle = ReadHandle::open(&path).unwrap();
    handle.read(|r| r.high_water().map(drop)).unwrap();

    // A restore moves another database over the path.
    let other = dir.path().join("restored.db");
    drop(open(&other));
    std::fs::rename(&other, &path).unwrap();
    let err = handle.read(|r| r.high_water().map(drop)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Replaced, "{err}");
    let reopened = ReadHandle::open(&path).unwrap();
    assert_ne!(reopened.log_id(), handle.log_id());
    reopened.read(|r| r.high_water().map(drop)).unwrap();

    // The same file now holds another log.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE meta SET value = '00000000-0000-0000-0000-0000000000ff' WHERE key = 'log_id'",
            [],
        )
        .unwrap();
    let err = reopened.read(|r| r.high_water().map(drop)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Replaced, "{err}");

    std::fs::remove_file(&path).unwrap();
    let err = reopened.read(|r| r.high_water().map(drop)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Replaced, "{err}");
}
