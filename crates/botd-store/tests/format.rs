//! The on-disk format: the pinned PostgreSQL schema, refusing a newer database,
//! durability setting and the log id.
//!
//! Regenerate the golden schema after a deliberate change with
//! `BOTD_UPDATE_GOLDEN=1 cargo test -p botd-store --test format`.

mod support;

use botd_domain::{CommandId, ThreadStream};
use botd_store::{Durability, FormatPart, OpenError, READ_MODEL_VERSION, SCHEMA_VERSION, Store};
use support::{
    Session, TestDatabase, assert_log_intact, batch, commit, create_thread, open, thread_id,
};

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/schema.txt");

/// What the catalog says about every table, view, index, trigger and function the
/// store made, as text that does not depend on the server's locale or the
/// order objects were made in, followed by the versions in `meta`.
fn schema_text(session: &Session) -> String {
    let mut out = String::new();
    for (sorted, sql) in [
        (
            true,
            "SELECT '-- meta ' || key || ' ' || value FROM meta WHERE key != 'log_id'",
        ),
        (
            false,
            "SELECT 'column ' || c.relname || '.' || a.attname || ' '
                 || format_type(a.atttypid, a.atttypmod)
                 || CASE WHEN a.attnotnull THEN ' not null' ELSE '' END
                 || CASE WHEN a.attcollation <> t.typcollation
                         THEN ' collate '
                              || (SELECT collname FROM pg_collation WHERE oid = a.attcollation)
                         ELSE '' END
                 || CASE WHEN a.attidentity <> '' THEN ' identity ' || a.attidentity::text ELSE '' END
                 || coalesce(' default ' || pg_get_expr(d.adbin, d.adrelid), '')
             FROM pg_attribute a
             JOIN pg_class c ON c.oid = a.attrelid
             JOIN pg_type t ON t.oid = a.atttypid
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'v')
               AND a.attnum > 0 AND NOT a.attisdropped
             ORDER BY c.relname COLLATE \"C\", a.attnum",
        ),
        (
            true,
            "SELECT 'view ' || relname || coalesce(' ' || reloptions::text, '')
             FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind = 'v'",
        ),
        (
            true,
            "SELECT 'constraint ' || conrelid::regclass || ' ' || conname || ' '
                 || pg_get_constraintdef(oid)
             FROM pg_constraint WHERE connamespace = 'public'::regnamespace
             -- PostgreSQL 18 also lists NOT NULL as constraints; the columns
             -- section already pins them, so the file is the same on 16 and 18.
             AND contype <> 'n'",
        ),
        (
            true,
            "SELECT 'index ' || indexdef FROM pg_indexes WHERE schemaname = 'public'",
        ),
        (
            true,
            "SELECT 'trigger ' || pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal",
        ),
        (
            true,
            "SELECT 'function ' || pg_get_functiondef(oid) FROM pg_proc
             WHERE pronamespace = 'public'::regnamespace",
        ),
    ] {
        let mut lines = session.column(sql);
        if sorted {
            lines.sort();
        }
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

#[test]
fn schema_matches_the_golden_file() {
    let db = TestDatabase::new();
    drop(open(&db));
    let actual = schema_text(&db.session());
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

#[test]
fn a_newer_database_is_refused_and_left_unchanged() {
    let cases = [
        (
            format!(
                "UPDATE meta SET value = '{}' WHERE key = 'schema_version'",
                SCHEMA_VERSION + 1
            ),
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
        let db = TestDatabase::new();
        let mut store = open(&db);
        let t = thread_id(1);
        let created = ThreadStream::new(t).decide(&create_thread());
        commit(
            &mut store,
            ThreadStream::new(t),
            batch(CommandId::from_u128(1), 1, created),
        );
        drop(store);
        let session = db.session();
        session.execute(&sql);
        let before = schema_text(&session);
        let rows = session.scalar("SELECT count(*) FROM events");

        match Store::open(db.target(), Durability::Full) {
            Err(OpenError::NewerDatabase {
                part: p, found: f, ..
            }) => assert_eq!((p, f), (part, found)),
            Err(e) => panic!("{part:?}: wrong error {e}"),
            Ok(_) => panic!("{part:?}: a newer database opened"),
        }
        assert_eq!(
            schema_text(&session),
            before,
            "{part:?}: refusing changed the database"
        );
        assert_eq!(session.scalar("SELECT count(*) FROM events"), rows);
        assert_log_intact(&db);
    }
}

/// Several processes may open a database that has no tables at once, as two
/// botd started together do. Each takes the write lock from the one before,
/// and the table that is the write lock does not exist until one makes it.
#[test]
fn concurrent_opens_of_an_empty_database_all_succeed() {
    for _ in 0..4 {
        let db = TestDatabase::new();
        let start = std::sync::Arc::new(std::sync::Barrier::new(6));
        let opens: Vec<_> = (0..6)
            .map(|_| {
                let (target, start) = (db.target().clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    Store::open(&target, Durability::Full).map(drop)
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().expect("an open of an empty database");
        }
        let session = db.session();
        assert_eq!(
            session.scalar("SELECT count(*) FROM meta WHERE key = 'log_id'"),
            "1"
        );
        assert_eq!(
            session.scalar("SELECT value FROM meta WHERE key = 'schema_version'"),
            SCHEMA_VERSION.to_string()
        );
        assert_eq!(
            session.scalar("SELECT to_regclass('public.botd_write_lock') IS NOT NULL"),
            "t"
        );
    }
}

/// A database of an earlier build has no table to lock. The next open makes
/// it, whatever version the database is at, and nobody but the owner may lock
/// it.
#[test]
fn an_open_makes_the_write_lock_a_database_lacks() {
    let db = TestDatabase::new();
    drop(open(&db));
    let session = db.session();
    session.execute("DROP TABLE botd_write_lock");
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    commit(
        &mut store,
        ThreadStream::new(t),
        batch(CommandId::from_u128(1), 1, created),
    );
    assert_eq!(
        session.scalar(
            "SELECT count(*) FROM pg_class c,
                 aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) a
             WHERE c.relname = 'botd_write_lock' AND a.grantee = 0"
        ),
        "0",
        "PUBLIC holds a privilege on the write lock"
    );
}

#[test]
fn durability_sets_synchronous_commit() {
    let db = TestDatabase::new();
    for (durability, synchronous_commit) in [
        (Durability::Full, "on"),
        (Durability::Normal, "off"),
        (Durability::default(), "on"),
    ] {
        let s = Store::open(db.target(), durability)
            .unwrap()
            .settings()
            .unwrap();
        println!("{durability:?}: {s:?}");
        assert_eq!(s.synchronous_commit, synchronous_commit, "{durability:?}");
        assert_eq!(s.lock_timeout_ms, 5000);
        assert!(s.server_version_num >= 160_000);
    }
}

#[test]
fn log_id_is_stamped_at_creation_and_kept() {
    let a = TestDatabase::new();
    let b = TestDatabase::new();
    let first = open(&a).log_id();
    assert_eq!(open(&a).log_id(), first);
    assert_ne!(open(&b).log_id(), first);
}

#[test]
fn the_log_cannot_be_rewritten() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    commit(
        &mut store,
        ThreadStream::new(t),
        batch(CommandId::from_u128(1), 1, created),
    );
    let session = db.session();
    session.execute(
        "INSERT INTO peer_receipts (issuer, remote_command, local_command, request, task_id)
         SELECT 'issuer', 'remote', command_id, '{}', 'task' FROM command_receipts",
    );
    let snapshot = || {
        ["events", "command_receipts", "peer_receipts"]
            .map(|table| session.scalar(&format!("SELECT row_to_json(r)::text FROM {table} r")))
    };
    let before = snapshot();
    for (table, update, message) in [
        (
            "peer_receipts",
            "request = 'changed'",
            "peer receipts are permanent",
        ),
        ("events", "payload = '{}'", "the event log is append-only"),
        (
            "command_receipts",
            "recorded_at = 0",
            "command receipts are permanent",
        ),
    ] {
        // Reach the command trigger despite the foreign key. A refusal
        // by the peer trigger alone would not prove command protection.
        let cascade = if table == "command_receipts" {
            " CASCADE"
        } else {
            ""
        };
        for sql in [
            format!("UPDATE {table} SET {update}"),
            format!("DELETE FROM {table}"),
            format!("TRUNCATE {table}{cascade}"),
        ] {
            let err = session.try_execute(&sql).unwrap_err();
            let db_error = err.as_db_error().unwrap();
            assert_eq!(db_error.code().code(), "23001", "{sql}");
            assert_eq!(db_error.message(), message, "{sql}");
            assert_eq!(snapshot(), before, "{sql}");
        }
    }
    assert_log_intact(&db);
}

#[test]
fn peer_receipts_are_private_after_upgrading_from_version_four() {
    let db = TestDatabase::new();
    drop(open(&db));
    let session = db.session();
    session.execute(
        "DROP TABLE peer_receipts;
         UPDATE meta SET value = '4' WHERE key = 'schema_version'",
    );
    let _store = open(&db);
    let _reader = botd_store::LogReader::open(db.target()).unwrap();
    for role in [
        session.scalar("SELECT botd_ensure_session_role('session')"),
        session.scalar("SELECT botd_ensure_bot_role('bot', '{}')"),
        session.scalar("SELECT botd_role_tag() || '_log'"),
    ] {
        assert_eq!(
            session.scalar(&format!(
                "SELECT has_any_column_privilege('{role}', 'peer_receipts', 'SELECT')::text"
            )),
            "false",
            "{role} may read peer receipts"
        );
    }
}
