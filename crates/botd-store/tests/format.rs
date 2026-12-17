//! The on-disk format: the pinned SQL schema, refusing a newer database,
//! durability pragmas, owner-only permissions and the log id.
//!
//! Regenerate the golden schema after a deliberate change with
//! `BOTD_UPDATE_GOLDEN=1 cargo test -p botd-store --test format`.

mod support;

use std::fmt::Write as _;
use std::path::Path;

use botd_domain::{CommandId, ThreadStream};
use botd_store::{Durability, FormatPart, OpenError, READ_MODEL_VERSION, SCHEMA_VERSION, Store};
use rusqlite::Connection;
use support::{assert_log_intact, batch, commit, create_thread, open, thread_id};

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/schema.sql");

fn schema_text(path: &Path) -> String {
    let db = Connection::open(path).unwrap();
    let mut out = String::new();
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    writeln!(out, "-- user_version {version}").unwrap();
    let mut stmt = db
        .prepare("SELECT key, value FROM meta WHERE key != 'log_id' ORDER BY key")
        .unwrap();
    let meta = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap();
    for row in meta {
        let (key, value) = row.unwrap();
        writeln!(out, "-- meta {key} {value}").unwrap();
    }
    let mut stmt = db
        .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type DESC, name")
        .unwrap();
    for sql in stmt.query_map([], |r| r.get::<_, String>(0)).unwrap() {
        out.push('\n');
        out.push_str(&sql.unwrap());
        out.push_str(";\n");
    }
    out
}

#[test]
fn schema_matches_the_golden_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    drop(open(&path));
    let actual = schema_text(&path);
    if std::env::var_os("BOTD_UPDATE_GOLDEN").is_some() {
        std::fs::write(GOLDEN, &actual).unwrap();
    }
    let golden = std::fs::read_to_string(GOLDEN).expect("golden schema; see the module docs");
    assert_eq!(
        actual, golden,
        "the SQL schema changed. A durable-table change needs a new migration and SCHEMA_VERSION; \
         a read-model change needs READ_MODEL_VERSION bumped. Then regenerate the golden file."
    );
}

fn set_raw(path: &Path, sql: &str) {
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

#[test]
fn a_newer_database_is_refused_and_left_unchanged() {
    let cases = [
        (
            format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1),
            FormatPart::Schema,
            SCHEMA_VERSION + 1,
        ),
        (
            format!(
                "UPDATE meta SET value = '{}' WHERE key = 'read_model_version'",
                READ_MODEL_VERSION + 1
            ),
            FormatPart::ReadModels,
            READ_MODEL_VERSION + 1,
        ),
        (
            "UPDATE meta SET value = '99' WHERE key = 'event_schema_version'".to_owned(),
            FormatPart::Events,
            99,
        ),
    ];
    for (sql, part, found) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("botd.db");
        let mut store = open(&path);
        let t = thread_id(1);
        let created = ThreadStream::new(t).decide(&create_thread());
        commit(
            &mut store,
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        );
        drop(store);
        set_raw(&path, &sql);
        let before = schema_text(&path);

        match Store::open(&path, Durability::Full) {
            Err(OpenError::NewerDatabase {
                part: p, found: f, ..
            }) => assert_eq!((p, f), (part, found)),
            Err(e) => panic!("{part:?}: wrong error {e}"),
            Ok(_) => panic!("{part:?}: a newer database opened"),
        }
        assert_eq!(
            schema_text(&path),
            before,
            "{part:?}: refusing changed the file"
        );
        assert_log_intact(&path);
    }
}

#[test]
fn durability_sets_the_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    for (durability, synchronous, fullfsync) in [
        (Durability::Full, 2, true),
        (Durability::Normal, 1, false),
        (Durability::default(), 2, true),
    ] {
        let s = Store::open(&path, durability).unwrap().settings().unwrap();
        println!("{durability:?}: {s:?}");
        assert_eq!(s.journal_mode, "wal");
        assert_eq!(s.synchronous, synchronous, "{durability:?}");
        assert_eq!(s.fullfsync, fullfsync, "{durability:?}");
        assert_eq!(s.checkpoint_fullfsync, fullfsync, "{durability:?}");
        assert_eq!(s.busy_timeout_ms, 5000);
        assert_eq!(s.journal_size_limit, 8 * 1024 * 1024);
        assert_eq!(s.temp_store, 2, "savepoint sub-journals stay in memory");
    }
}

#[cfg(unix)]
#[test]
fn database_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let store = open(&path);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&dir.path().join("botd.db-wal")), 0o600);
    drop(store);

    let loose = dir.path().join("loose.db");
    std::fs::write(&loose, b"").unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(open(&loose));
    assert_eq!(mode(&loose), 0o600);
}

#[test]
fn log_id_is_stamped_at_creation_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(&dir.path().join("a.db")).log_id();
    assert_eq!(open(&dir.path().join("a.db")).log_id(), first);
    assert_ne!(open(&dir.path().join("b.db")).log_id(), first);
}

#[test]
fn the_log_cannot_be_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let mut store = open(&path);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    commit(
        &mut store,
        ThreadStream::new(t),
        batch(CommandId::from_u128(1), 1, created),
    );
    let db = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE events SET payload = '{}'",
        "DELETE FROM events",
        "UPDATE command_receipts SET recorded_at = 0",
        "DELETE FROM command_receipts",
    ] {
        let err = db.execute_batch(sql).unwrap_err().to_string();
        assert!(
            err.contains("append-only") || err.contains("permanent"),
            "{sql}: {err}"
        );
    }
}
