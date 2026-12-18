//! Importing the SQLite `botd.db` that botd wrote before it ran on PostgreSQL.
//!
//! A history is committed to a PostgreSQL database, written out as a SQLite
//! file in the old store's schema (copied from botd 0.1, not from this
//! crate), and imported into another database. What the old store would have
//! held and what the import made are then compared table by table.

mod support;

use std::path::Path;

use botd_domain::{CommandId, ProjectStream, Rejection, StreamId, ThreadEvent, ThreadStream};
use botd_store::{Durability, FormatPart, OpenError, Store};
use rusqlite::Connection;
use support::{
    PROJECT, TestDatabase, assert_log_intact, assert_rebuild_equal, batch, commit, count,
    create_project, dump_read_models, effect, load_thread, message, next_turn_step, open,
    thread_id,
};

/// The schema of `PRAGMA user_version` 1, as botd 0.1 created it.
const OLD_SCHEMA: &str = r"
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE events (
    sequence INTEGER PRIMARY KEY,
    stream TEXT NOT NULL,
    version INTEGER NOT NULL,
    command_id TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    type TEXT NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE (stream, version)
) STRICT;

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'the event log is append-only'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'the event log is append-only'); END;

CREATE TABLE command_receipts (
    command_id TEXT PRIMARY KEY,
    stream TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    first_sequence INTEGER,
    end_sequence INTEGER,
    rejection TEXT,
    CHECK ((rejection IS NULL) = (first_sequence IS NOT NULL AND end_sequence IS NOT NULL))
) STRICT;

CREATE TRIGGER command_receipts_no_update BEFORE UPDATE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command receipts are permanent'); END;
CREATE TRIGGER command_receipts_no_delete BEFORE DELETE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command receipts are permanent'); END;

CREATE TABLE pending_effects (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    command_id TEXT NOT NULL UNIQUE,
    source_command TEXT NOT NULL,
    target TEXT NOT NULL,
    kind TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_attempt_at INTEGER,
    last_error TEXT
) STRICT;
";

/// The highest `position` that was once pending and is gone, which SQLite's
/// counter remembers.
const DELETED_POSITION: i64 = 40;

fn cmd(n: u128) -> CommandId {
    CommandId::from_u128(n)
}

/// Two threads that run through turns, a project, effects nobody carried
/// out, a command that was refused, and text SQL and `COPY` both have
/// opinions about.
fn write_history(store: &mut Store) {
    let created = ProjectStream::new(PROJECT).decide(&create_project());
    commit(
        store,
        ProjectStream::new(PROJECT),
        batch(cmd(1), 10, created),
    );
    for t in 1..=2_u8 {
        let mut state = ThreadStream::new(thread_id(t));
        for n in 1..=20_u128 {
            let id = 100 * u128::from(t) + n;
            let mut step = batch(
                cmd(id),
                i64::try_from(1000 + id).unwrap(),
                next_turn_step(&state, id),
            );
            if n % 5 == 0 {
                let botd_store::Decision::Accept { effects, .. } = &mut step.decision else {
                    unreachable!("a turn step is accepted")
                };
                effects.push(effect(cmd(id + 5000), StreamId::Thread(thread_id(t))));
            }
            (state, _) = commit(store, state, step);
        }
        let awkward = state.decide(&botd_domain::ThreadCommand::SendMessage {
            turn: botd_domain::TurnId::from_u128(9000 + u128::from(t)),
            item: botd_domain::ItemId::from_u128(9000 + u128::from(t)),
            message: message("tab\there\nnewline \\ backslash \r nul \0 end \\N"),
        });
        commit(
            store,
            state,
            batch(cmd(9000 + u128::from(t)), 2000, awkward),
        );
    }
    commit(
        store,
        ThreadStream::new(thread_id(3)),
        batch::<ThreadEvent>(cmd(900), 3000, Err(Rejection::NotCreated)),
    );
}

/// Every row of `table`, as text, in text order. When a row was written is
/// the database's own and differs between two databases, so it is left out.
fn rows(db: &TestDatabase, table: &str) -> Vec<String> {
    db.session().column(&format!(
        "SELECT (to_jsonb(r) - 'written_at' - 'origin')::text FROM {table} r ORDER BY 1"
    ))
}

/// The rows of `select`, every column as the text PostgreSQL prints, which
/// the old store's `STRICT` tables take for an integer too.
fn export(source: &TestDatabase, select: &str) -> Vec<Vec<Option<String>>> {
    let select = select.to_owned();
    source.session().run(move |client| {
        client
            .simple_query(&select)
            .unwrap()
            .iter()
            .filter_map(|message| match message {
                postgres::SimpleQueryMessage::Row(row) => Some(
                    (0..row.len())
                        .map(|i| row.get(i).map(str::to_owned))
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    })
}

/// Writes the log in `source` to a SQLite file as botd 0.1 would have left it.
fn write_legacy(source: &TestDatabase, path: &Path) {
    let log_id = source
        .session()
        .scalar("SELECT value FROM meta WHERE key = 'log_id'");
    let mut old = Connection::open(path).unwrap();
    old.pragma_update(None, "journal_mode", "WAL").unwrap();
    old.execute_batch(OLD_SCHEMA).unwrap();
    let tx = old.transaction().unwrap();
    for (key, value) in [
        ("log_id", log_id.as_str()),
        ("read_model_version", "3"),
        ("event_schema_version", "2"),
    ] {
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            [key, value],
        )
        .unwrap();
    }
    for (table, columns) in [
        (
            "events",
            "sequence, stream, version, command_id, recorded_at, schema_version, type, payload",
        ),
        (
            "command_receipts",
            "command_id, stream, recorded_at, first_sequence, end_sequence, rejection",
        ),
        (
            "pending_effects",
            "position, command_id, source_command, target, kind, schema_version, payload, created_at, attempts, last_attempt_at, last_error",
        ),
    ] {
        let marks = vec!["?"; columns.split(',').count()].join(", ");
        for row in export(source, &format!("SELECT {columns} FROM {table}")) {
            tx.execute(
                &format!("INSERT INTO {table} ({columns}) VALUES ({marks})"),
                rusqlite::params_from_iter(row),
            )
            .unwrap();
        }
    }
    // An effect that was carried out and deleted: SQLite does not reuse its position.
    tx.execute(
        "INSERT INTO pending_effects (position, command_id, source_command, target, kind,
             schema_version, payload, created_at)
         VALUES (?1, 'gone', 'gone', 'gone', 'gone', 1, '{}', 0)",
        [DELETED_POSITION],
    )
    .unwrap();
    tx.execute("DELETE FROM pending_effects WHERE command_id = 'gone'", [])
        .unwrap();
    tx.commit().unwrap();
    old.pragma_update(None, "user_version", 1).unwrap();
    old.close().unwrap();
}

/// A history in `source` and its SQLite twin in a directory.
fn legacy() -> (TestDatabase, Store, tempfile::TempDir, std::path::PathBuf) {
    let source = TestDatabase::new();
    let mut store = open(&source);
    write_history(&mut store);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    write_legacy(&source, &path);
    (source, store, dir, path)
}

#[test]
fn the_log_in_botd_db_is_imported_with_everything_it_held() {
    let (source, source_store, _dir, path) = legacy();
    let before = std::fs::read(&path).unwrap();
    let events = count(&source.session(), "SELECT count(*) FROM events");
    let pending = count(&source.session(), "SELECT count(*) FROM pending_effects");
    assert!(
        events > 40 && pending == 8,
        "{events} events, {pending} pending"
    );

    let db = TestDatabase::new();
    let mut store = Store::open_importing(db.target(), Durability::Full, &path).unwrap();

    let imported = store.imported().expect("something was imported").clone();
    assert_eq!(i64::try_from(imported.events).unwrap(), events);
    assert_eq!(imported.pending_effects, 8);
    assert_eq!(
        i64::try_from(imported.receipts).unwrap(),
        count(&source.session(), "SELECT count(*) FROM command_receipts")
    );
    assert_eq!(
        store.log_id(),
        source_store.log_id(),
        "the log keeps its identity"
    );
    for table in ["events", "command_receipts", "pending_effects"] {
        assert_eq!(rows(&db, table), rows(&source, table), "{table}");
    }
    assert_eq!(dump_read_models(&db), dump_read_models(&source));
    assert_log_intact(&db);
    assert_rebuild_equal(&db);
    assert!(
        db.session()
            .scalar("SELECT value FROM meta WHERE key = 'imported_botd_db'")
            .starts_with(&format!("{events} events")),
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "botd.db is kept as it was"
    );

    // It goes on from where the old store stopped: the next event, and a
    // position past every one the old store ever gave.
    let state = load_thread(&mut store, thread_id(1));
    let mut next = batch(cmd(77_777), 9000, next_turn_step(&state, 77_777));
    let botd_store::Decision::Accept { effects, .. } = &mut next.decision else {
        unreachable!()
    };
    effects.push(effect(cmd(88_888), StreamId::Thread(thread_id(1))));
    commit(&mut store, state, next);
    assert_eq!(
        count(&db.session(), "SELECT max(sequence) FROM events"),
        events + 1
    );
    assert_eq!(
        count(
            &db.session(),
            &format!(
                "SELECT position FROM pending_effects WHERE command_id = '{}'",
                cmd(88_888)
            )
        ),
        DELETED_POSITION + 1
    );
}

/// A database that was opened before has read models of the current version,
/// and an import into it still has to fill them.
#[test]
fn an_import_into_a_database_with_current_read_models_rebuilds_them() {
    let (source, _store, _dir, path) = legacy();
    let db = TestDatabase::new();
    drop(open(&db));
    assert!(dump_read_models(&db).values().all(Vec::is_empty));

    let store = Store::open_importing(db.target(), Durability::Full, &path).unwrap();
    assert!(store.imported().is_some());
    assert!(dump_read_models(&db).values().any(|rows| !rows.is_empty()));
    assert_eq!(dump_read_models(&db), dump_read_models(&source));
    assert_rebuild_equal(&db);
}

#[test]
fn a_second_start_imports_nothing() {
    let (_source, _store, _dir, path) = legacy();
    let db = TestDatabase::new();
    let first = Store::open_importing(db.target(), Durability::Full, &path).unwrap();
    assert!(first.imported().is_some());
    drop(first);
    let events = rows(&db, "events");

    let second = Store::open_importing(db.target(), Durability::Full, &path).unwrap();
    assert!(second.imported().is_none());
    assert_eq!(rows(&db, "events"), events);
}

#[test]
fn a_database_that_holds_a_log_is_not_imported_into() {
    let (_source, _store, _dir, path) = legacy();
    let before = std::fs::read(&path).unwrap();
    let db = TestDatabase::new();
    let mut store = open(&db);
    let created = ProjectStream::new(PROJECT).decide(&create_project());
    commit(
        &mut store,
        ProjectStream::new(PROJECT),
        batch(cmd(1), 10, created),
    );
    let log_id = store.log_id();
    drop(store);

    let store = Store::open_importing(db.target(), Durability::Full, &path).unwrap();
    assert!(store.imported().is_none());
    assert_eq!(store.log_id(), log_id);
    assert_eq!(count(&db.session(), "SELECT count(*) FROM events"), 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn no_file_and_an_empty_file_are_nothing_to_import() {
    let dir = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    let missing = dir.path().join("botd.db");
    let store = Store::open_importing(db.target(), Durability::Full, &missing).unwrap();
    assert!(store.imported().is_none());
    drop(store);

    std::fs::write(&missing, b"").unwrap();
    let store = Store::open_importing(db.target(), Durability::Full, &missing).unwrap();
    assert!(store.imported().is_none());
    assert_eq!(std::fs::metadata(&missing).unwrap().len(), 0);
}

#[test]
fn a_botd_db_from_a_newer_botd_is_refused_and_nothing_is_written() {
    let (_source, _store, _dir, path) = legacy();
    let old = Connection::open(&path).unwrap();
    old.pragma_update(None, "user_version", 2).unwrap();
    old.close().unwrap();

    let db = TestDatabase::new();
    match Store::open_importing(db.target(), Durability::Full, &path) {
        Err(OpenError::NewerDatabase {
            part: FormatPart::Schema,
            found: 2,
            supported: 1,
        }) => {}
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("opened"),
    }
    assert_eq!(count(&db.session(), "SELECT count(*) FROM events"), 0);
}

#[test]
fn a_botd_db_that_cannot_be_imported_leaves_postgres_as_it_was() {
    let (_source, _store, _dir, path) = legacy();
    // A gap in the sequence, which the old store never wrote and a new
    // commit could not live with.
    let old = Connection::open(&path).unwrap();
    old.execute_batch("DROP TRIGGER events_no_delete; DELETE FROM events WHERE sequence = 3")
        .unwrap();
    old.close().unwrap();

    let db = TestDatabase::new();
    let log_id = db.session();
    let error = Store::open_importing(db.target(), Durability::Full, &path)
        .err()
        .expect("a gap is refused");
    match &error {
        OpenError::Import { path: named, .. } => assert_eq!(named, &path),
        other => panic!("{other:?}"),
    }
    assert!(error.to_string().contains("no event 3"), "{error}");
    assert_eq!(count(&log_id, "SELECT count(*) FROM events"), 0);
    assert_eq!(count(&log_id, "SELECT count(*) FROM command_receipts"), 0);
    assert_eq!(count(&log_id, "SELECT count(*) FROM pending_effects"), 0);
    assert_eq!(
        count(
            &log_id,
            "SELECT count(*) FROM meta WHERE key = 'imported_botd_db'"
        ),
        0
    );

    // The file is as wrong as it was, and the database still opens without it.
    drop(open(&db));
}

/// Runs `sql` on the old file, with its append-only triggers out of the way.
fn rewrite_legacy(path: &Path, sql: &str) {
    let old = Connection::open(path).unwrap();
    old.execute_batch("DROP TRIGGER events_no_update").unwrap();
    old.execute_batch(sql).unwrap();
    old.close().unwrap();
}

/// The old store took any text, a `\u0000` in a title included, and a rebuild
/// of the new one could not write it to a `text` column.
#[test]
fn a_title_with_a_nul_in_an_old_event_is_imported_and_rebuilds_the_same() {
    let (_source, _store, _dir, path) = legacy();
    rewrite_legacy(
        &path,
        r"UPDATE events SET payload = replace(payload, 'fix the parser', 'fix\u0000the parser')
           WHERE type = 'thread_created'",
    );
    let payload = |db: &TestDatabase| {
        db.session()
            .column("SELECT payload FROM events WHERE type = 'thread_created' ORDER BY sequence")
    };

    let db = TestDatabase::new();
    let store = Store::open_importing(db.target(), Durability::Full, &path).unwrap();
    assert!(store.imported().is_some());
    drop(store);

    let stored = payload(&db);
    assert!(stored.len() >= 2, "{stored:?}");
    for text in &stored {
        assert!(
            text.contains(r"fix\u0000the parser"),
            "kept as written: {text}"
        );
    }
    assert_eq!(
        db.session()
            .column("SELECT title FROM rm_threads ORDER BY thread_id"),
        ["fix\u{FFFD}the parser"; 2],
        "the read model cannot hold the NUL"
    );
    assert_rebuild_equal(&db);
    // The next start has nothing left to do, and the database opens.
    drop(open(&db));
}

/// A NUL that is raw in the old file, not escaped in JSON, is in a column the
/// new store could never read back, and the import says where it is.
#[test]
fn a_raw_nul_in_an_old_event_is_refused_naming_the_event() {
    let (_source, _store, _dir, path) = legacy();
    rewrite_legacy(
        &path,
        "UPDATE events SET type = 'thread_' || char(0) WHERE sequence = 4",
    );
    let db = TestDatabase::new();
    let error = Store::open_importing(db.target(), Durability::Full, &path)
        .err()
        .expect("a raw NUL is refused");
    match &error {
        OpenError::Import { path: named, .. } => assert_eq!(named, &path),
        other => panic!("{other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("event 4"), "{text}");
    assert!(text.contains("NUL"), "{text}");
    assert_eq!(count(&db.session(), "SELECT count(*) FROM events"), 0);
}

/// Whatever PostgreSQL refuses while the read models are built after the
/// copy, the error says it was the import, which file, and the server's own
/// words, not `db error`.
#[test]
fn a_rebuild_that_fails_after_the_copy_names_the_import_and_what_postgres_said() {
    let (_source, _store, _dir, path) = legacy();
    let db = TestDatabase::new();
    drop(open(&db));
    db.session().run(|client| {
        client
            .batch_execute(
                "CREATE FUNCTION refuse_version() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN RAISE EXCEPTION 'the read models are refused' USING ERRCODE = '54000'; END
                 $$;
                 CREATE TRIGGER refuse_version BEFORE INSERT OR UPDATE ON meta
                     FOR EACH ROW WHEN (NEW.key = 'read_model_version')
                     EXECUTE FUNCTION refuse_version();",
            )
            .unwrap();
    });

    let error = Store::open_importing(db.target(), Durability::Full, &path)
        .err()
        .expect("the rebuild fails");
    match &error {
        OpenError::Import { path: named, .. } => assert_eq!(named, &path),
        other => panic!("{other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("importing"), "{text}");
    assert!(text.contains("botd.db"), "{text}");
    assert!(text.contains("read models"), "{text}");
    assert!(text.contains("54000"), "{text}");
    assert!(text.contains("the read models are refused"), "{text}");
    assert_eq!(
        count(&db.session(), "SELECT count(*) FROM events"),
        0,
        "all of it is rolled back"
    );
}

#[test]
fn a_file_that_is_not_a_database_is_an_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    std::fs::write(
        &path,
        b"this is not a SQLite database, and it is long enough to look like one",
    )
    .unwrap();
    let db = TestDatabase::new();
    match Store::open_importing(db.target(), Durability::Full, &path) {
        Err(OpenError::Import { .. }) => {}
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("opened"),
    }
    assert_eq!(count(&db.session(), "SELECT count(*) FROM events"), 0);
}
