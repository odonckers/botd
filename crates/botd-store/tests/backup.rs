//! Dumping a database and loading the dump into an empty one: the log, the
//! read models and the scoped reads of the activity log all come back, a
//! restore never goes over data, and a failed one leaves nothing.

mod support;

use botd_domain::{
    ActivityAnswer, ActivityFilter, ActivityOrder, ActivityQuery, CommandId, ThreadStream,
};
use botd_store::{BackupError, LogReader, Tools, Viewer};
use support::{TestDatabase, assert_log_intact, assert_rebuild_equal, batch, count, create_thread};
use support::{dump_read_models, open, thread_id};

/// The tables that row-level security guards.
const SCOPED: &str = "SELECT relname FROM pg_class
    WHERE relrowsecurity AND relnamespace = 'public'::regnamespace ORDER BY 1";

fn tools() -> Tools {
    Tools::find(None, None).expect("tests need pg_dump and pg_restore beside PostgreSQL")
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
    tools().dump(from.target(), &file).unwrap();
    assert!(std::fs::metadata(&file).unwrap().len() > 0);
    // The roles that scope reads belong to the server, not the database.
    // Dropping the first database drops the ones it made, so the restored
    // one must make them again.
    drop(from);

    let into = TestDatabase::new();
    tools().restore(into.target(), &file).unwrap();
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
    tools().dump(db.target(), &file).unwrap();
    let session = db.session();
    session.execute("INSERT INTO meta (key, value) VALUES ('marker', 'kept')");

    let refused = tools().restore(db.target(), &file).unwrap_err();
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
    tools().dump(from.target(), &file).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, &bytes[..bytes.len() * 2 / 3]).unwrap();

    let into = TestDatabase::new();
    let error = tools().restore(into.target(), &file).unwrap_err();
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
            tools().dump(db.target(), &file).unwrap();
            let into = TestDatabase::new();
            tools().restore(into.target(), &file).unwrap();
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
    let error = Tools::find(Some(empty.path()), None).unwrap_err();
    assert!(matches!(error, BackupError::NotInstalled(_)), "{error}");
    assert!(
        error
            .to_string()
            .contains(&empty.path().display().to_string()),
        "{error}"
    );
}
