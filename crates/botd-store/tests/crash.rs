//! Crash atomicity: a child process is killed with SIGKILL at random points
//! while it commits single batches and groups of batches, migrates or
//! rebuilds, and the database it leaves is checked.
//!
//! The child is this test binary run again with `BOTD_STORE_CRASH_CHILD` set,
//! filtered to the `child` test, which does nothing without that variable.

#![cfg(unix)]

mod support;

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use botd_domain::{
    CommandId, ProjectCommand, ProjectStream, StreamId, ThreadEvent, ThreadId, ThreadStream,
    Timestamp,
};
use botd_store::{Batch, CommitError, Decision, Durability, READ_MODEL_VERSION, Store, Target};
use support::{
    PROJECT, Session, TestDatabase, assert_log_intact, assert_rebuild_equal, batch, count,
    dump_read_models, effect, next_turn_step, open, thread_id,
};

const CHILD_MODE: &str = "BOTD_STORE_CRASH_CHILD";
const CHILD_URL: &str = "BOTD_STORE_CRASH_URL";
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

/// Starts the child in `mode` on the database at `url`, waits until it reports it is about
/// to start the work, kills it with SIGKILL `after` that, and returns
/// whether it was still running when killed.
fn run_and_kill(mode: &str, url: &str, after: Duration) -> bool {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_MODE, mode)
        .env(CHILD_URL, url)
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
    let target = Target::from_url(&std::env::var(CHILD_URL).unwrap()).unwrap();
    match mode.to_str().unwrap() {
        "commit" => commit_forever(&target),
        "migrate" => migrate_forever(&target),
        "rebuild" => {
            ready();
            Store::open(&target, Durability::Full).unwrap();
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
fn commit_forever(target: &Target) -> ! {
    let mut store = Store::open(target, Durability::Full).unwrap();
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

/// Creates fresh databases one after another, named after the one it is
/// given, until killed.
fn migrate_forever(target: &Target) -> ! {
    let mut admin = target.connect().unwrap();
    ready();
    let mut n = 0_u64;
    loop {
        let name = format!("{}_{n:06}", target.database());
        admin
            .batch_execute(&format!("CREATE DATABASE \"{name}\""))
            .unwrap();
        drop(Store::open(&target.with_database(&name), Durability::Full).unwrap());
        n += 1;
    }
}

/// Every batch the child committed owes an effect, which is pending or has
/// been carried out: a receipt and its effect are never split.
fn assert_effects_kept(database: &TestDatabase) {
    let db = database.session();
    let receipts: Vec<u128> = db
        .column("SELECT command_id FROM command_receipts WHERE rejection IS NULL")
        .into_iter()
        .map(|id| id.parse::<CommandId>().unwrap().as_uuid().as_u128())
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
                "SELECT (SELECT count(*) FROM pending_effects WHERE command_id = '{owed}')
                      + (SELECT count(*) FROM command_receipts WHERE command_id = '{owed}')"
            ),
        );
        assert_eq!(kept, 1, "the effect batch {id:x} owes is lost");
    }
}

#[test]
fn killing_during_commits_never_leaves_a_partial_batch() {
    let db = TestDatabase::new();
    let url = db.url();
    let iterations = 40;
    let mut grew = 0;
    let mut last = 0;
    for _ in 0..iterations {
        run_and_kill("commit", &url, Duration::from_millis(random_below(150)));
        assert_log_intact(&db);
        assert_effects_kept(&db);
        assert_rebuild_equal(&db);
        let events = count(&db.session(), "SELECT count(*) FROM events");
        if events > last {
            grew += 1;
        }
        last = events;
    }
    let session = db.session();
    let receipts = count(&session, "SELECT count(*) FROM command_receipts");
    let pending = count(&session, "SELECT count(*) FROM pending_effects");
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
    let reference = TestDatabase::new();
    drop(open(&reference));
    let golden = schema_names(&reference.session());
    // (before the migration committed, between migration and rebuild, done)
    let mut seen = (0, 0, 0);
    for _ in 0..20 {
        let parent = TestDatabase::new();
        run_and_kill(
            "migrate",
            &parent.url(),
            Duration::from_millis(random_below(80)),
        );
        let session = parent.session();
        // The server does not notice that the child is gone until its current
        // command ends, and a CREATE DATABASE then still completes. Wait for
        // the child's connections to end, or a database appears after the
        // listing, and after the parent is dropped.
        wait_for_children_to_disconnect(&session, parent.target().database());
        let children = session.column(&format!(
            "SELECT datname FROM pg_database WHERE datname LIKE '{}\\_%' ORDER BY 1",
            parent.target().database()
        ));
        for name in &children {
            let target = parent.target().with_database(name);
            let db = Session::open(&target);
            let tables = count(
                &db,
                "SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace",
            );
            if db.scalar("SELECT to_regclass('public.meta') IS NULL") == "t" {
                assert_eq!(tables, 0, "{name}: tables without a schema version");
                seen.0 += 1;
            } else {
                assert_eq!(
                    count(&db, "SELECT count(*) FROM meta WHERE key = 'log_id'"),
                    1
                );
                let rm = db.scalar("SELECT value FROM meta WHERE key = 'read_model_version'");
                if rm == READ_MODEL_VERSION.to_string() {
                    assert_eq!(schema_names(&db), golden, "{name}");
                    seen.2 += 1;
                } else {
                    seen.1 += 1;
                }
            }
            drop(db);
            drop(Store::open(&target, Durability::Full).unwrap());
            assert_eq!(
                schema_names(&Session::open(&target)),
                golden,
                "{name}: reopened schema differs"
            );
        }
        for name in &children {
            session.execute(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"));
        }
    }
    println!(
        "20 kills while creating databases: {} killed before the migration committed, {} between migration and rebuild, {} complete; all reopened to the golden schema",
        seen.0, seen.1, seen.2
    );
    assert!(seen.0 + seen.1 > 0, "no kill landed inside an open");
}

/// Waits until no connection but `session`'s is open to `parent` or to a
/// database named after it.
fn wait_for_children_to_disconnect(session: &Session, parent: &str) {
    let open = format!(
        "SELECT pid FROM pg_stat_activity WHERE pid <> pg_backend_pid() \
         AND backend_type = 'client backend' \
         AND (datname = '{parent}' OR datname LIKE '{parent}\\_%')"
    );
    let until = Instant::now() + Duration::from_secs(30);
    while !session.column(&open).is_empty() {
        assert!(
            Instant::now() < until,
            "the killed child's connections never ended"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Every table, column and index of the database, as text.
fn schema_names(session: &Session) -> Vec<String> {
    session.column(
        "SELECT 'table ' || c.relname || ' ' || (
             SELECT string_agg(a.attname || ' ' || format_type(a.atttypid, a.atttypmod),
                               ', ' ORDER BY a.attnum)
             FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped)
         FROM pg_class c WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
         UNION ALL
         SELECT 'index ' || indexdef FROM pg_indexes WHERE schemaname = 'public'
         ORDER BY 1",
    )
}

#[test]
fn killing_during_rebuild_leaves_the_old_or_the_new_read_models() {
    let db = TestDatabase::new();
    let url = db.url();
    {
        let mut store = Store::open(db.target(), Durability::Normal).unwrap();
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
    let expected = dump_read_models(&db);
    let started = Instant::now();
    open(&db).rebuild().unwrap();
    let rebuild_time = started.elapsed();
    let stale = "UPDATE rm_threads SET title = 'stale'; DELETE FROM rm_items;
                 UPDATE meta SET value = '0' WHERE key = 'read_model_version';";
    db.session().execute(stale);
    let old = dump_read_models(&db);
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
        run_and_kill("rebuild", &url, Duration::from_millis(after));
        let version = db
            .session()
            .scalar("SELECT value FROM meta WHERE key = 'read_model_version'");
        if version == "0" {
            assert_eq!(
                dump_read_models(&db),
                old,
                "a killed rebuild left partial read models"
            );
            kept_old += 1;
        } else {
            assert_eq!(
                dump_read_models(&db),
                expected,
                "a finished rebuild is wrong"
            );
            finished += 1;
            db.session().execute(stale);
        }
    }
    println!(
        "rebuild of 4000 commits takes {rebuild_time:?}; {kills} kills: {kept_old} kept the old read models, {finished} finished"
    );
    assert_log_intact(&db);
    drop(open(&db));
    assert_eq!(dump_read_models(&db), expected);
}
