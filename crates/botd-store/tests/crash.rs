//! Crash atomicity: a child process is killed with SIGKILL at random points
//! while it commits single batches and groups of batches, migrates or
//! rebuilds, and the database it leaves is checked on disk.
//!
//! The child is this test binary run again with `BOTD_STORE_CRASH_CHILD` set,
//! filtered to the `child` test, which does nothing without that variable.

#![cfg(unix)]

mod support;

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use botd_domain::{
    CommandId, ProjectCommand, ProjectStream, StreamId, ThreadEvent, ThreadId, ThreadStream,
    Timestamp,
};
use botd_store::{
    Batch, CommitError, Decision, Durability, READ_MODEL_VERSION, SCHEMA_VERSION, Store,
};
use rusqlite::Connection;
use support::{
    PROJECT, assert_log_intact, assert_rebuild_equal, batch, count, dump_read_models, effect,
    next_turn_step, open, thread_id,
};

const CHILD_MODE: &str = "BOTD_STORE_CRASH_CHILD";
const CHILD_PATH: &str = "BOTD_STORE_CRASH_PATH";
const READY: &str = "crash-child-ready";
const THREADS: u8 = 3;
/// Marks the command ids of the child's batches; the effect a batch owes has
/// the same id with `EFFECT` set.
const BATCH: u128 = 0xB << 120;
const EFFECT: u128 = 0xE << 112;
/// How many kills of a rebuild must land inside its transaction.
const INSIDE: u32 = 5;
/// The most kills a rebuild test tries before it gives up.
const MAX_KILLS: u32 = 200;

fn random_below(n: u64) -> u64 {
    RandomState::new().hash_one(Instant::now()) % n.max(1)
}

/// Starts the child in `mode` on `path`, waits until it reports it is about
/// to start the work, kills it with SIGKILL `after` that, and returns
/// whether it was still running when killed.
fn run_and_kill(mode: &str, path: &Path, after: Duration) -> bool {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_MODE, mode)
        .env(CHILD_PATH, path)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains(READY) {
        line.clear();
        assert_ne!(
            stdout.read_line(&mut line).unwrap(),
            0,
            "child exited before it was ready"
        );
    }
    std::thread::sleep(after);
    let running = child.try_wait().unwrap().is_none();
    child.kill().unwrap(); // SIGKILL
    let status = child.wait().unwrap();
    assert!(
        running || status.success(),
        "child failed on its own: {status}"
    );
    running
}

#[test]
fn child() {
    let Some(mode) = std::env::var_os(CHILD_MODE) else {
        return;
    };
    let path = PathBuf::from(std::env::var_os(CHILD_PATH).unwrap());
    match mode.to_str().unwrap() {
        "commit" => commit_forever(&path),
        "migrate" => migrate_forever(&path),
        "rebuild" => {
            ready();
            Store::open(&path, Durability::Full).unwrap();
        }
        other => panic!("unknown child mode {other}"),
    }
}

fn ready() {
    let mut out = std::io::stdout();
    writeln!(out, "{READY}").unwrap();
    out.flush().unwrap();
}

/// Commits forever, as an engine would: each round moves one thread a step
/// through a turn (the batch owing an effect on the next thread), moves
/// every thread a step in one group, renames the project, or carries out
/// the oldest pending effect. Every id is derived from the stream version,
/// so a restarted child picks up where the log ends.
fn commit_forever(path: &Path) -> ! {
    let mut store = Store::open(path, Durability::Full).unwrap();
    let mut threads: BTreeMap<_, ThreadStream> = (0..THREADS)
        .map(|t| {
            let id = thread_id(t);
            (id, store.read(|r| r.load(id)).unwrap())
        })
        .collect();
    let mut project: ProjectStream = store.read(|r| r.load(PROJECT)).unwrap();
    ready();
    for round in 0_u64.. {
        let at = Timestamp(i64::try_from(round).unwrap());
        match round % 5 {
            3 => {
                let decided = project.decide(&if project.project().is_some() {
                    ProjectCommand::Rename {
                        title: format!("v{}", project.version().0),
                    }
                } else {
                    support::create_project()
                });
                let id = BATCH | (0xF << 64) | u128::from(project.version().0);
                project = store
                    .commit(project, batch(CommandId::from_u128(id), at.0, decided))
                    .unwrap()
                    .state;
            }
            4 => {
                let pending = store.read(|r| r.pending_effects(None, 1)).unwrap();
                let Some(e) = pending.first() else { continue };
                let StreamId::Thread(target) = e.target else {
                    unreachable!()
                };
                let state = threads.remove(&target).unwrap();
                let carried = batch(e.command, at.0, Ok(vec![]));
                threads.insert(target, store.commit(state, carried).unwrap().state);
            }
            2 => commit_grouped(&mut store, &mut threads, at),
            n => {
                let t = u8::try_from((round / 5 * 3 + n) % u64::from(THREADS)).unwrap();
                let id = thread_id(t);
                let state = threads.remove(&id).unwrap();
                let b = thread_batch(t, &state, at);
                threads.insert(id, store.commit(state, b).unwrap().state);
            }
        }
    }
    unreachable!()
}

/// The next step of thread `t`, owing an effect on the next thread.
fn thread_batch(t: u8, state: &ThreadStream, at: Timestamp) -> Batch<ThreadEvent> {
    let command = BATCH | (u128::from(t) << 64) | u128::from(state.version().0);
    let decided = next_turn_step(state, command);
    let mut b = batch(CommandId::from_u128(command), at.0, decided);
    if let Decision::Accept { effects, .. } = &mut b.decision {
        let target = StreamId::Thread(thread_id((t + 1) % THREADS));
        effects.push(effect(CommandId::from_u128(command | EFFECT), target));
    }
    b
}

/// Commits one step of every thread as one group, with two batches among
/// them that must fail alone: one decided against a stale state, refused
/// before it writes, and one owing an effect whose id is taken, refused
/// after it wrote its events, receipt and read-model rows. The second is
/// decided against the same state as thread 0's real step, which commits
/// only if the refused batch was rolled back.
fn commit_grouped(
    store: &mut Store,
    threads: &mut BTreeMap<ThreadId, ThreadStream>,
    at: Timestamp,
) {
    let mut group = Vec::new();
    let round = u128::try_from(at.0).unwrap();
    let with_refused = threads[&thread_id(0)].version().0 > 0;
    if with_refused {
        let fresh = ThreadStream::new(thread_id(0));
        let decided = fresh.decide(&support::create_thread());
        let id = CommandId::from_u128(BATCH | (0xA << 64) | round);
        group.push((fresh, batch(id, at.0, decided)));

        let state = threads[&thread_id(0)].clone();
        let id = BATCH | (0xC << 64) | round;
        let mut taken = batch(CommandId::from_u128(id), at.0, next_turn_step(&state, id));
        let Decision::Accept { effects, .. } = &mut taken.decision else {
            unreachable!("a turn step is always accepted")
        };
        // Thread 0's first batch has a receipt by now.
        let taken_id = CommandId::from_u128(BATCH);
        effects.push(effect(taken_id, StreamId::Thread(thread_id(1))));
        group.push((state, taken));
    }
    for t in 0..THREADS {
        let state = threads.remove(&thread_id(t)).unwrap();
        let b = thread_batch(t, &state, at);
        group.push((state, b));
    }
    let mut results = store.commit_group(group).unwrap().into_iter();
    if with_refused {
        let stale = results.next().unwrap();
        assert!(
            matches!(stale, Err(CommitError::VersionConflict { .. })),
            "{stale:?}"
        );
        let taken = results.next().unwrap();
        assert!(
            matches!(taken, Err(CommitError::EffectIdTaken(_))),
            "{taken:?}"
        );
    }
    for (t, result) in (0..THREADS).zip(results) {
        threads.insert(thread_id(t), result.unwrap().state);
    }
}

/// Creates fresh databases one after another until killed.
fn migrate_forever(dir: &Path) -> ! {
    ready();
    let mut n = 0_u64;
    loop {
        drop(Store::open(&dir.join(format!("{n:06}.db")), Durability::Full).unwrap());
        n += 1;
    }
}

/// Every batch the child committed owes an effect, which is pending or has
/// been carried out: a receipt and its effect are never split.
fn assert_effects_kept(path: &Path) {
    let db = Connection::open(path).unwrap();
    let mut stmt = db
        .prepare("SELECT command_id FROM command_receipts WHERE rejection IS NULL")
        .unwrap();
    let receipts: Vec<u128> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|id| {
            id.unwrap()
                .parse::<CommandId>()
                .unwrap()
                .as_uuid()
                .as_u128()
        })
        .collect();
    for id in receipts {
        let is_thread_batch = id & BATCH == BATCH && id & EFFECT == 0 && (id >> 64) & 0xF != 0xF;
        if !is_thread_batch {
            continue;
        }
        let owed = CommandId::from_u128(id | EFFECT).to_string();
        let kept = count(
            &db,
            &format!(
                "SELECT (SELECT COUNT(*) FROM pending_effects WHERE command_id = '{owed}')
                      + (SELECT COUNT(*) FROM command_receipts WHERE command_id = '{owed}')"
            ),
        );
        assert_eq!(kept, 1, "the effect batch {id:x} owes is lost");
    }
}

#[test]
fn killing_during_commits_never_leaves_a_partial_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    let iterations = 40;
    let mut grew = 0;
    let mut last = 0;
    for _ in 0..iterations {
        run_and_kill("commit", &path, Duration::from_millis(random_below(150)));
        assert_log_intact(&path);
        assert_effects_kept(&path);
        assert_rebuild_equal(&path);
        let db = Connection::open(&path).unwrap();
        let events = count(&db, "SELECT COUNT(*) FROM events");
        if events > last {
            grew += 1;
        }
        last = events;
    }
    let db = Connection::open(&path).unwrap();
    let receipts = count(&db, "SELECT COUNT(*) FROM command_receipts");
    let pending = count(&db, "SELECT COUNT(*) FROM pending_effects");
    println!(
        "{iterations} kills, {grew} while the log was growing: {last} events, {receipts} receipts, {pending} pending effects"
    );
    assert!(
        grew > iterations / 2,
        "the child barely committed; the test proves little"
    );
}

#[test]
fn killing_during_migration_leaves_no_partial_schema() {
    let dir = tempfile::tempdir().unwrap();
    let golden = {
        let p = dir.path().join("reference.db");
        drop(open(&p));
        schema_names(&p)
    };
    // (before the migration committed, between migration and rebuild, done)
    let mut seen = (0, 0, 0);
    for kill in 0..20 {
        let run = dir.path().join(format!("run{kill}"));
        std::fs::create_dir(&run).unwrap();
        run_and_kill("migrate", &run, Duration::from_millis(random_below(80)));
        let files: Vec<_> = std::fs::read_dir(&run)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "db"))
            .collect();
        for file in &files {
            let db = Connection::open(file).unwrap();
            let version: u32 = db
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            let tables = count(&db, "SELECT COUNT(*) FROM sqlite_schema");
            match version {
                0 => {
                    assert_eq!(
                        tables,
                        0,
                        "{}: tables without a schema version",
                        file.display()
                    );
                    seen.0 += 1;
                }
                v if v == SCHEMA_VERSION => {
                    assert_eq!(
                        count(&db, "SELECT COUNT(*) FROM meta WHERE key = 'log_id'"),
                        1
                    );
                    let rm: String = db
                        .query_row(
                            "SELECT value FROM meta WHERE key = 'read_model_version'",
                            [],
                            |r| r.get(0),
                        )
                        .unwrap();
                    if rm == READ_MODEL_VERSION.to_string() {
                        assert_eq!(schema_names(file), golden, "{}", file.display());
                        seen.2 += 1;
                    } else {
                        seen.1 += 1;
                    }
                }
                v => panic!("{}: user_version {v}", file.display()),
            }
            drop(db);
            drop(open(file));
            assert_eq!(
                schema_names(file),
                golden,
                "{}: reopened schema differs",
                file.display()
            );
        }
    }
    println!(
        "20 kills while creating databases: {} killed before the migration committed, {} between migration and rebuild, {} complete; all reopened to the golden schema",
        seen.0, seen.1, seen.2
    );
    assert!(seen.0 + seen.1 > 0, "no kill landed inside an open");
}

fn schema_names(path: &Path) -> Vec<(String, String)> {
    let db = Connection::open(path).unwrap();
    let mut stmt = db
        .prepare("SELECT name, COALESCE(sql, '') FROM sqlite_schema ORDER BY name")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn killing_during_rebuild_leaves_the_old_or_the_new_read_models() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("botd.db");
    {
        let mut store = Store::open(&path, Durability::Normal).unwrap();
        let mut states: Vec<ThreadStream> =
            (0..40).map(|t| ThreadStream::new(thread_id(t))).collect();
        for n in 0..4_000_u128 {
            let t = usize::try_from(n % 40).unwrap();
            let state = std::mem::replace(&mut states[t], ThreadStream::new(thread_id(0)));
            let decided = next_turn_step(&state, BATCH | n);
            states[t] = store
                .commit(state, batch(CommandId::from_u128(BATCH | n), 1, decided))
                .unwrap()
                .state;
        }
    }
    let expected = dump_read_models(&path);
    let started = Instant::now();
    open(&path).rebuild().unwrap();
    let rebuild_time = started.elapsed();
    let stale = "UPDATE rm_threads SET title = 'stale'; DELETE FROM rm_items;
                 UPDATE meta SET value = '0' WHERE key = 'read_model_version';";
    Connection::open(&path)
        .unwrap()
        .execute_batch(stale)
        .unwrap();
    let old = dump_read_models(&path);
    assert_ne!(old, expected);

    // A kill must land inside the rebuild's transaction to test anything,
    // and how long that takes varies from run to run. So kill at a random
    // point within one measured rebuild, and keep going until enough kills
    // landed inside, with a cap that fails loudly. Every fourth kill waits
    // well past the end, so finished rebuilds are checked too.
    let window = u64::try_from(rebuild_time.as_millis()).unwrap().max(1);
    let (mut kills, mut kept_old, mut finished) = (0, 0, 0);
    while kept_old < INSIDE || finished == 0 {
        assert!(
            kills < MAX_KILLS,
            "after {kills} kills only {kept_old} landed inside the rebuild and {finished} after it"
        );
        kills += 1;
        let after = if kills % 4 == 0 {
            window * 4 + 200
        } else {
            random_below(window)
        };
        run_and_kill("rebuild", &path, Duration::from_millis(after));
        let db = Connection::open(&path).unwrap();
        let version: String = db
            .query_row(
                "SELECT value FROM meta WHERE key = 'read_model_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        drop(db);
        if version == "0" {
            assert_eq!(
                dump_read_models(&path),
                old,
                "a killed rebuild left partial read models"
            );
            kept_old += 1;
        } else {
            assert_eq!(
                dump_read_models(&path),
                expected,
                "a finished rebuild is wrong"
            );
            finished += 1;
            Connection::open(&path)
                .unwrap()
                .execute_batch(stale)
                .unwrap();
        }
    }
    println!(
        "rebuild of 4000 commits takes {rebuild_time:?}; {kills} kills: {kept_old} kept the old read models, {finished} finished"
    );
    assert_log_intact(&path);
    drop(open(&path));
    assert_eq!(dump_read_models(&path), expected);
}
