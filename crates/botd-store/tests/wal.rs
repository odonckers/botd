//! The WAL file does not stay large: it is cut back after a long reader, at
//! open, and after a rebuild.

mod support;

use std::path::{Path, PathBuf};

use botd_domain::{CommandId, ItemId, ThreadCommand, ThreadStream, TurnId};
use botd_store::{Durability, Store};
use rusqlite::Connection;
use support::{batch, create_thread, message, thread_id};

const LIMIT: u64 = 8 * 1024 * 1024;

fn wal(path: &Path) -> PathBuf {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn wal_size(path: &Path) -> u64 {
    std::fs::metadata(wal(path)).map_or(0, |m| m.len())
}

/// Queues `n` turns whose messages are 64 KiB each, from id `from`.
fn send_big(store: &mut Store, mut state: ThreadStream, from: u128, n: u128) -> ThreadStream {
    let text = "x".repeat(64 * 1024);
    for k in from..from + n {
        let decided = state.decide(&ThreadCommand::SendMessage {
            turn: TurnId::from_u128(k),
            item: ItemId::from_u128(k),
            message: message(&text),
        });
        state = store
            .commit(state, batch(CommandId::from_u128(k), 1, decided))
            .unwrap()
            .state;
    }
    state
}

fn created(store: &mut Store) -> ThreadStream {
    let t = thread_id(1);
    let decided = ThreadStream::new(t).decide(&create_thread());
    store
        .commit(
            ThreadStream::new(t),
            batch(CommandId::from_u128(0), 1, decided),
        )
        .unwrap()
        .state
}

/// Holds a read transaction on its own connection, so no checkpoint can
/// pass its snapshot.
fn long_reader(path: &Path) -> Connection {
    let reader = Connection::open(path).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    reader
}

#[test]
fn the_wal_shrinks_after_a_long_reader_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = Store::open(&path, Durability::Normal).unwrap();
    let state = created(&mut store);
    let reader = long_reader(&path);
    let state = send_big(&mut store, state, 1, 300);
    let grown = wal_size(&path);
    assert!(grown > 4 * LIMIT, "the reader let the WAL grow: {grown}");

    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    send_big(&mut store, state, 1000, 3);
    let after = wal_size(&path);
    println!("WAL grew to {grown} bytes behind a reader and is {after} bytes after it finished");
    assert!(after <= LIMIT, "the WAL stayed at {after} bytes");
}

#[test]
fn opening_cuts_a_large_wal_left_by_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = Store::open(&path, Durability::Normal).unwrap();
    let state = created(&mut store);
    let reader = long_reader(&path);
    send_big(&mut store, state, 1, 300);
    // The files as a crash would leave them: a WAL that was never cut.
    let image = dir.path().join("image");
    std::fs::create_dir(&image).unwrap();
    let copy = image.join("botd.db");
    std::fs::copy(&path, &copy).unwrap();
    std::fs::copy(wal(&path), wal(&copy)).unwrap();
    drop(reader);
    drop(store);
    let left = wal_size(&copy);
    assert!(left > 4 * LIMIT, "{left}");

    let reopened = Store::open(&copy, Durability::Normal).unwrap();
    assert!(
        wal_size(&copy) <= LIMIT,
        "{} bytes after open",
        wal_size(&copy)
    );
    let thread = reopened.read(|r| r.thread(thread_id(1))).unwrap().unwrap();
    assert_eq!(thread.turn_count, 300, "the WAL's commits were kept");
}

#[test]
fn a_rebuild_leaves_no_large_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = Store::open(&path, Durability::Normal).unwrap();
    let state = created(&mut store);
    send_big(&mut store, state, 1, 300);
    store.rebuild().unwrap();
    assert!(
        wal_size(&path) <= LIMIT,
        "{} bytes after a rebuild",
        wal_size(&path)
    );
}
