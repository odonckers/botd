//! A read-only handle reads on its own connection: it never creates or
//! migrates a database, and it reads one consistent snapshot while commits
//! are in flight.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use botd_domain::{CommandId, Event, Sequence, ThreadCommand, ThreadEvent, ThreadStream};
use botd_store::{Durability, ErrorKind, ReadHandle, Store};
use support::{TestDatabase, batch, create_thread, open, thread_id};

#[test]
fn it_opens_only_a_database_the_store_created_and_migrated() {
    let db = TestDatabase::new();
    let session = db.session();
    session.execute("CREATE TABLE x (y integer)");
    assert!(
        ReadHandle::open(db.target()).is_err(),
        "an unmigrated database opened"
    );
    assert_eq!(
        session.scalar("SELECT to_regclass('public.meta') IS NULL"),
        "t",
        "a read handle migrated"
    );

    let store = open(&db);
    let handle = ReadHandle::open(db.target()).unwrap();
    assert_eq!(handle.log_id(), store.log_id());
}

#[test]
fn it_reads_the_last_commit_while_a_write_transaction_is_open() {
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
    let mut handle = ReadHandle::open(db.target()).unwrap();

    // Another writer is in the middle of a commit, holding the write lock.
    let writer = db.session();
    writer.execute(
        "BEGIN; LOCK TABLE botd_write_lock IN EXCLUSIVE MODE; UPDATE rm_threads SET title = 'uncommitted';
         INSERT INTO meta (key, value) VALUES ('in_flight', '1');",
    );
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
    writer.execute("ROLLBACK");
}

/// A writer renames a thread over and over, one commit per rename; a reader
/// checks that each snapshot's read model and log agree.
#[test]
fn each_read_is_one_snapshot_while_commits_land() {
    let db = TestDatabase::new();
    let t = thread_id(1);
    let mut store = Store::open(db.target(), Durability::Normal).unwrap();
    let created = ThreadStream::new(t).decide(&create_thread());
    let mut state = store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        )
        .unwrap()
        .state;
    let mut handle = ReadHandle::open(db.target()).unwrap();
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
fn a_read_after_the_log_is_replaced_fails_until_reopened() {
    let db = TestDatabase::new();
    drop(open(&db));
    let mut handle = ReadHandle::open(db.target()).unwrap();
    handle.read(|r| r.high_water().map(drop)).unwrap();

    // The same database now holds another log.
    let session = db.session();
    session.execute(
        "UPDATE meta SET value = '00000000-0000-0000-0000-0000000000ff' WHERE key = 'log_id'",
    );
    let err = handle.read(|r| r.high_water().map(drop)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Replaced, "{err}");
    let mut reopened = ReadHandle::open(db.target()).unwrap();
    assert_ne!(reopened.log_id(), handle.log_id());
    reopened.read(|r| r.high_water().map(drop)).unwrap();

    // The tables are gone, as in a database made again empty.
    session.execute("DROP TABLE meta");
    let err = reopened.read(|r| r.high_water().map(drop)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Replaced, "{err}");
}

#[test]
fn a_closed_connection_is_opened_again_by_the_next_read() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let mut handle = ReadHandle::open(db.target()).unwrap();
    handle.read(|r| r.high_water().map(drop)).unwrap();

    let session = db.session();
    let ended = session.column(
        "SELECT pid, pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE application_name = 'botd' AND datname = current_database()
           AND pid <> pg_backend_pid()",
    );
    // pg_terminate_backend only signals. Wait until those backends are gone,
    // or a read could still reach one and the broken one comes a read later.
    let gone = format!(
        "SELECT count(*) FROM pg_stat_activity WHERE pid IN ({})",
        if ended.is_empty() {
            "0".to_owned()
        } else {
            ended.join(",")
        }
    );
    while session.scalar(&gone) != "0" {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // The read that finds the connection broken may fail, as a storage error.
    for handle_read in 0..2 {
        match handle.read(|r| r.high_water().map(drop)) {
            Ok(()) => {}
            Err(e) => {
                assert_eq!(e.kind(), ErrorKind::Io, "{e}");
                assert_eq!(handle_read, 0, "the second read failed too: {e}");
            }
        }
    }
    handle.read(|r| r.high_water().map(drop)).unwrap();

    // The writer's connection was ended too, and commits go on after it.
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    let mut committed = None;
    for n in 1..=2_u128 {
        let attempt = store.commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(n), 1, created.clone()),
        );
        if let Ok(done) = attempt {
            committed = Some(done);
            break;
        }
    }
    assert!(committed.is_some(), "the store did not reconnect");
}
