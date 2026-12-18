//! Dumping a database and loading the dump into an empty one: the log, the
//! read models and the scoped reads of the activity log all come back, a
//! restore never goes over data, and a failed one leaves nothing.

mod support;

use botd_domain::{
    ActivityAnswer, ActivityFilter, ActivityOrder, ActivityQuery, CommandId, ThreadStream,
};
use botd_store::testing::postgres_bin_dir;
use botd_store::{
    BackupError, Durability, Find, LogError, LogReader, Store, Target, Tools, Viewer, ensure_empty,
    ensure_store,
};
use support::{TestDatabase, assert_log_intact, assert_rebuild_equal, batch, count, create_thread};
use support::{dump_read_models, open, thread_id};

/// The tables that row-level security guards.
const SCOPED: &str = "SELECT relname FROM pg_class
    WHERE relrowsecurity AND relnamespace = 'public'::regnamespace ORDER BY 1";

/// The programs for the server `target` names.
fn tools(target: &Target) -> Tools {
    Tools::find(Find::ForServer {
        bin_dir: None,
        server: target,
    })
    .expect("tests need pg_dump and pg_restore beside PostgreSQL")
}

/// A database with a thread in the log, and steps for two bots.
fn populated() -> TestDatabase {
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
    let session = db.session();
    for (n, bot) in [(1, "alpha"), (2, "beta"), (3, "alpha")] {
        session.execute(&format!(
            "INSERT INTO steps (id, at, bot, kind, phase, origin, summary)
             VALUES ('018f0000-0000-7000-8000-{n:012x}', '2026-06-01 10:00:0{n}+00', '{bot}',
                     'prompt.sent', 'point', '\"daemon\"', 'a step of {bot}')"
        ));
    }
    db
}

/// What a bot's role reads, as the summaries of the rows.
fn read_as(db: &TestDatabase, bot: &str) -> Vec<String> {
    let viewer = Viewer::Bot {
        bot: bot.to_owned(),
        oversees: Vec::new(),
    };
    let mut reader = LogReader::open(db.target()).expect("open the reader");
    let query = ActivityQuery::Filter(Box::new(ActivityFilter {
        kind: vec!["prompt.sent".parse().unwrap()],
        order: ActivityOrder::Asc,
        ..ActivityFilter::default()
    }));
    match reader.query(&viewer, &query).expect("query") {
        ActivityAnswer::Rows { rows, .. } => rows.into_iter().map(|row| row.summary).collect(),
        other => panic!("not rows: {other:?}"),
    }
}

#[test]
fn a_dump_restores_the_log_the_read_models_and_the_scoped_reads() {
    let from = populated();
    let read_models = dump_read_models(&from);
    let scoped = from.session().column(SCOPED);
    assert!(scoped.contains(&"steps".to_owned()), "{scoped:?}");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    tools(from.target()).dump(from.target(), &file).unwrap();
    assert!(std::fs::metadata(&file).unwrap().len() > 0);
    // The roles that scope reads belong to the server, not the database.
    // Dropping the first database drops the ones it made, so the restored
    // one must make them again.
    drop(from);

    let into = TestDatabase::new();
    tools(into.target())
        .restore(ensure_empty(into.target()).unwrap(), &file)
        .unwrap();
    assert_log_intact(&into);
    assert_eq!(dump_read_models(&into), read_models);
    assert_rebuild_equal(&into);
    assert_eq!(
        read_as(&into, "alpha"),
        ["a step of alpha", "a step of alpha"]
    );
    assert_eq!(read_as(&into, "beta"), ["a step of beta"]);
    let session = into.session();
    assert_eq!(
        session.column(SCOPED),
        scoped,
        "row-level security is on again"
    );
}

#[test]
fn a_database_that_holds_tables_is_not_restored_into() {
    let db = populated();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    tools(db.target()).dump(db.target(), &file).unwrap();
    let session = db.session();
    session.execute("INSERT INTO meta (key, value) VALUES ('marker', 'kept')");

    let refused = ensure_empty(db.target()).unwrap_err();
    assert!(matches!(refused, BackupError::NotEmpty(_)), "{refused}");
    assert_eq!(
        session.scalar("SELECT value FROM meta WHERE key = 'marker'"),
        "kept"
    );
}

#[test]
fn a_restore_that_fails_leaves_the_database_empty() {
    let from = populated();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    tools(from.target()).dump(from.target(), &file).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, &bytes[..bytes.len() * 2 / 3]).unwrap();

    let into = TestDatabase::new();
    let error = tools(into.target())
        .restore(ensure_empty(into.target()).unwrap(), &file)
        .unwrap_err();
    assert!(matches!(error, BackupError::Failed(_)), "{error}");
    assert_eq!(
        count(
            &into.session(),
            "SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace"
        ),
        0,
        "a half-loaded database"
    );
}

#[test]
fn a_dump_is_one_snapshot_while_commits_land() {
    let db = populated();
    let writer = db.session();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut n = 100;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                // Two rows in one transaction: a snapshot holds both or neither.
                writer.execute(&format!(
                    "BEGIN;
                     INSERT INTO meta (key, value) VALUES ('pair-{n}-a', '');
                     INSERT INTO meta (key, value) VALUES ('pair-{n}-b', '');
                     COMMIT"
                ));
                n += 1;
            }
        });
        for _ in 0..5 {
            let _ = std::fs::remove_file(&file);
            let into = TestDatabase::new();
            tools(db.target()).dump(db.target(), &file).unwrap();
            tools(into.target())
                .restore(ensure_empty(into.target()).unwrap(), &file)
                .unwrap();
            let halves = count(
                &into.session(),
                "SELECT count(*) FROM (
                   SELECT left(key, length(key) - 2) AS pair FROM meta WHERE key LIKE 'pair-%'
                   GROUP BY 1 HAVING count(*) <> 2) odd",
            );
            assert_eq!(halves, 0, "a dump caught half of a transaction");
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

#[test]
fn a_directory_without_the_programs_is_named() {
    let empty = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    let error = Tools::find(Find::ForServer {
        bin_dir: Some(empty.path()),
        server: db.target(),
    })
    .unwrap_err();
    assert!(matches!(error, BackupError::NotInstalled(_)), "{error}");
    assert!(
        error
            .to_string()
            .contains(&empty.path().display().to_string()),
        "{error}"
    );
}

/// Every function a reader role must not call, and every way to take an
/// advisory lock, as an agent's question that names one.
const FORBIDDEN: [&str; 9] = [
    "select botd_make_reader('b', 'x')",
    "select botd_ensure_bot_role('x', '{}')",
    "select botd_ensure_session_role('x')",
    "select botd_ensure_log_roles('x')",
    "select botd_role_tag()",
    "select botd_prune_steps(now())",
    "select pg_advisory_lock(1)",
    "select pg_advisory_xact_lock(1)",
    "select pg_try_advisory_lock_shared(1)",
];

/// An agent's login, which any function granted to `PUBLIC` is open to.
fn agent_is_refused(db: &TestDatabase) {
    let mut reader = LogReader::open(db.target()).expect("open the reader");
    let viewer = Viewer::Session(thread_id(9));
    for statement in FORBIDDEN {
        let refused = reader.query(
            &viewer,
            &ActivityQuery::Sql {
                statement: statement.to_owned(),
                limit: None,
            },
        );
        assert!(
            matches!(&refused, Err(LogError::Invalid(why)) if why.contains("permission denied")),
            "{statement}: {refused:?}"
        );
    }
}

const LOGIN_PASSWORD: &str = "SELECT value FROM meta WHERE key = 'log_login_password'";

#[test]
fn a_restore_keeps_botds_functions_and_advisory_locks_from_an_agent() {
    let from = populated();
    agent_is_refused(&from);
    let old_password = from.session().scalar(LOGIN_PASSWORD);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    tools(from.target()).dump(from.target(), &file).unwrap();
    drop(from);

    // `--no-acl` drops the revokes, so the restore puts them back, before
    // anything opens the store.
    let into = TestDatabase::new();
    tools(into.target())
        .restore(ensure_empty(into.target()).unwrap(), &file)
        .unwrap();
    let public = into.session().scalar(
        "SELECT count(*) FROM pg_proc WHERE pronamespace = 'public'::regnamespace
           AND proname IN ('botd_prune_steps', 'botd_role_tag', 'botd_ensure_log_roles',
                           'botd_make_reader', 'botd_ensure_session_role', 'botd_ensure_bot_role')
           AND has_function_privilege('public', oid, 'EXECUTE')",
    );
    assert_eq!(public, "0", "functions PUBLIC may still call");
    assert!(
        into.session().column(LOGIN_PASSWORD).is_empty(),
        "the dump's login password was loaded and kept"
    );
    agent_is_refused(&into);
    let new_password = into.session().scalar(LOGIN_PASSWORD);
    assert_ne!(
        new_password, old_password,
        "the login kept the dump's password"
    );
    assert_eq!(
        read_as(&into, "alpha"),
        ["a step of alpha", "a step of alpha"]
    );
}

#[test]
fn a_dump_loaded_by_hand_has_its_privileges_taken_away_at_the_next_open() {
    let from = populated();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("database.dump");
    tools(from.target()).dump(from.target(), &file).unwrap();
    drop(from);

    let into = TestDatabase::new();
    let Some(bin) = postgres_bin_dir() else {
        panic!("tests need PostgreSQL's programs");
    };
    let status = std::process::Command::new(bin.join("pg_restore"))
        .args(["--no-owner", "--no-acl", "--single-transaction", "--dbname"])
        .arg(into.url())
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success());
    let open = |sql: &str| into.session().scalar(sql);
    let callable =
        "SELECT has_function_privilege('public', 'botd_make_reader(text, text)', 'EXECUTE')";
    assert_eq!(open(callable), "t", "the dump should have lost the revoke");

    drop(Store::open(into.target(), Durability::Full).unwrap());
    assert_eq!(open(callable), "f");
    agent_is_refused(&into);
}

#[test]
fn only_a_database_with_a_store_is_dumped() {
    let empty = TestDatabase::new();
    let error = ensure_store(empty.target()).unwrap_err();
    assert!(matches!(error, BackupError::NoStore(_)), "{error}");
    ensure_store(populated().target()).unwrap();
}
