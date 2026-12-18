//! The read-model queries phase 4 needs: threads by activity, a project's
//! threads, threads with an unsettled turn, all paged and indexed.

mod support;

use botd_domain::{
    BotId, CommandId, EngineCommand, ItemId, PermissionMode, ProfileId, ProjectId, ProjectStream,
    ThreadCommand, ThreadId, ThreadStream, Timestamp, TurnId,
};
use botd_store::{Store, ThreadView};
use support::{TestDatabase, batch, commit, create_project, message, model, open, thread_id};

const P1: ProjectId = ProjectId::from_u128(0x91);
const P2: ProjectId = ProjectId::from_u128(0x92);

/// Creates thread `n` in `project` at time `at`, and queues and starts a
/// turn on it when `start` is set.
fn thread(store: &mut Store, n: u8, project: ProjectId, at: i64, start: bool) {
    thread_as(store, n, project, at, start, None);
}

/// [`thread`] for a session that bot `opener` opened.
fn thread_as(
    store: &mut Store,
    n: u8,
    project: ProjectId,
    at: i64,
    start: bool,
    opener: Option<BotId>,
) {
    let t = thread_id(n);
    let id = |k: u128| CommandId::from_u128(u128::from(n) << 8 | k);
    let create = ThreadStream::new(t).decide(&ThreadCommand::Create {
        spec: botd_domain::ThreadSpec {
            project,
            title: format!("thread {n}"),
            profile: ProfileId("claude".to_owned()),
            model: model("opus"),
            permission_mode: PermissionMode::Auto,
            tools: botd_domain::Tools::all(),
            origin: botd_domain::ThreadOrigin::Session,
            opened_by: opener,
            ..botd_domain::ThreadSpec::for_test()
        },
    });
    let (state, _) = commit(store, ThreadStream::new(t), batch(id(1), at, create));
    if start {
        let turn = TurnId::from_u128(u128::from(n));
        let send = state.decide(&ThreadCommand::SendMessage {
            turn,
            item: ItemId::from_u128(u128::from(n)),
            message: message("go"),
        });
        let (state, _) = commit(store, state, batch(id(2), at, send));
        let started = state.decide_engine(&EngineCommand::StartTurn { turn });
        commit(store, state, batch(id(3), at, started));
    }
}

fn ids(views: &[ThreadView]) -> Vec<ThreadId> {
    views.iter().map(|v| v.id).collect()
}

const fn cursor(view: &ThreadView) -> (Timestamp, ThreadId) {
    (view.last_activity_at, view.id)
}

#[test]
fn threads_page_by_activity_and_by_project() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    thread(&mut store, 1, P1, 10, false);
    thread(&mut store, 2, P2, 30, true);
    thread(&mut store, 3, P1, 20, true);
    // Same activity time as thread 3: the id breaks the tie.
    thread(&mut store, 4, P1, 20, false);

    let (first, rest) = store
        .read(|r| {
            let first = r.threads_by_activity(None, 2)?;
            let rest = r.threads_by_activity(Some(cursor(&first[1])), 10)?;
            Ok((first, rest))
        })
        .unwrap();
    assert_eq!(ids(&first), [thread_id(2), thread_id(4)]);
    assert_eq!(ids(&rest), [thread_id(3), thread_id(1)]);

    let (p1, p1_rest, p2) = store
        .read(|r| {
            let p1 = r.project_threads(P1, None, 2)?;
            let p1_rest = r.project_threads(P1, Some(cursor(&p1[1])), 2)?;
            Ok((p1, p1_rest, r.project_threads(P2, None, 10)?))
        })
        .unwrap();
    assert_eq!(ids(&p1), [thread_id(4), thread_id(3)]);
    assert_eq!(ids(&p1_rest), [thread_id(1)]);
    assert_eq!(ids(&p2), [thread_id(2)]);
    assert_eq!(
        store
            .read(|r| r.project_threads(ProjectId::from_u128(0x99), None, 10))
            .unwrap(),
        []
    );
}

#[test]
fn threads_with_an_unsettled_turn_are_listed_for_recovery() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    for n in 1..=5 {
        thread(&mut store, n, P1, 1, n % 2 == 1);
    }
    let (first, rest) = store
        .read(|r| {
            let first = r.threads_with_active_turn(None, 2)?;
            let rest = r.threads_with_active_turn(Some(first[1].id), 10)?;
            Ok((first, rest))
        })
        .unwrap();
    assert_eq!(ids(&first), [thread_id(1), thread_id(3)]);
    assert_eq!(ids(&rest), [thread_id(5)]);
    assert!(first.iter().all(|v| v.active_turn.is_some()));

    let t = thread_id(3);
    let state = store.read(|r| r.load::<ThreadStream>(t)).unwrap();
    let recovered = state.decide_engine(&EngineCommand::RecoverTurn {
        turn: TurnId::from_u128(3),
    });
    commit(
        &mut store,
        state,
        batch(CommandId::from_u128(0xFF), 2, recovered),
    );
    let left = store
        .read(|r| r.threads_with_active_turn(None, 10))
        .unwrap();
    assert_eq!(ids(&left), [thread_id(1), thread_id(5)]);
}

/// Each read walks an index in order: no full scan of the table and no sort.
#[test]
fn the_thread_reads_use_their_indexes() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    thread(&mut store, 1, P1, 1, true);
    drop(store);
    let session = db.session();
    // A table of one row is cheaper to scan; the question is which index
    // the query can walk.
    session.execute("ANALYZE; SET enable_seqscan = off; SET enable_bitmapscan = off");
    for (sql, index) in [
        (
            "SELECT * FROM rm_threads WHERE (last_activity_at, thread_id) < (5, 'x')
             ORDER BY last_activity_at DESC, thread_id DESC LIMIT 10",
            "rm_threads_activity",
        ),
        (
            "SELECT * FROM rm_threads WHERE project_id = 'p'
               AND (last_activity_at, thread_id) < (5, 'x')
             ORDER BY last_activity_at DESC, thread_id DESC LIMIT 10",
            "rm_threads_project",
        ),
        (
            "SELECT * FROM rm_threads WHERE active_turn IS NOT NULL AND thread_id > 'a'
             ORDER BY thread_id LIMIT 10",
            "rm_threads_active",
        ),
        (
            "SELECT result FROM rm_item_results WHERE thread_id = 't' AND item_id = 'i'",
            "rm_item_results_pkey",
        ),
    ] {
        let plan = session.column(&format!("EXPLAIN {sql}")).join("\n");
        assert!(plan.contains(index), "{sql}\n{plan}");
        assert!(!plan.contains("Sort"), "{sql}\n{plan}");
    }
}

#[test]
fn a_bot_and_its_standing_thread_are_listed_and_survive_a_rebuild() {
    use botd_domain::{BotEngineCommand, BotId, BotStream, ThreadRole, ThreadSpec};
    let db = TestDatabase::new();
    let mut store = open(&db);
    let bot = BotId::from_u128(0xb0);
    let standing = thread_id(9);
    let at = |n: u128| CommandId::from_u128(0xb000 + n);

    let spec = ThreadSpec {
        project: P1,
        title: "chief".to_owned(),
        profile: ProfileId("claude".to_owned()),
        model: model("opus"),
        permission_mode: PermissionMode::Auto,
        tools: botd_domain::Tools::all(),
        origin: botd_domain::ThreadOrigin::Session,
        ..ThreadSpec::for_test()
    };
    let declare = BotStream::new(bot).decide(&BotEngineCommand::Declare {
        name: "chief".parse().unwrap(),
        description: "The first bot.".to_owned(),
        standing,
        spec: spec.clone(),
    });
    let (_, _) = commit(&mut store, BotStream::new(bot), batch(at(1), 5, declare));
    let created = ThreadStream::new(standing).decide_engine(&EngineCommand::CreateForBot {
        spec,
        role: ThreadRole::Standing { bot },
        first: None,
    });
    commit(
        &mut store,
        ThreadStream::new(standing),
        batch(at(2), 6, created),
    );
    thread(&mut store, 1, P1, 8, false);

    let (bots, threads) = store
        .read(|r| Ok((r.bots()?, r.threads_by_activity(None, 10)?)))
        .unwrap();
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].name, "chief");
    assert_eq!(bots[0].standing.as_ref().map(|(t, _)| *t), Some(standing));
    assert_eq!(bots[0].description, "The first bot.");
    let owned: Vec<_> = threads
        .iter()
        .filter_map(|t| t.bot.map(|b| (t.id, b)))
        .collect();
    assert_eq!(owned, [(standing, bot)]);

    support::assert_rebuild_equal(&db);
}

#[test]
fn plain_sessions_are_listed_with_their_project_root_and_the_bot_that_opened_them() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let created = ProjectStream::new(P1).decide(&create_project());
    commit(
        &mut store,
        ProjectStream::new(P1),
        batch(CommandId::from_u128(0x7001), 1, created),
    );
    let bot = BotId::from_u128(0xb1);
    thread_as(&mut store, 1, P1, 10, true, Some(bot));
    thread_as(&mut store, 2, P1, 20, true, None);
    thread_as(&mut store, 3, P1, 30, true, Some(bot));
    // A session of no project the store knows is not listed.
    thread_as(&mut store, 4, P2, 40, true, None);

    let (listed, paged, open) = store
        .read(|r| {
            let listed = r.plain_sessions(None, 10)?;
            let paged = r.plain_sessions(Some((listed[0].last_activity_at, listed[0].id)), 1)?;
            Ok((listed, paged, r.open_sessions_of(bot)?))
        })
        .unwrap();
    let order: Vec<ThreadId> = listed.iter().map(|s| s.id).collect();
    assert_eq!(order, [thread_id(3), thread_id(2), thread_id(1)]);
    assert_eq!(listed[0].opened_by, Some(bot));
    assert_eq!(listed[1].opened_by, None);
    assert_eq!(listed[0].root, "/src/botd");
    assert_eq!(paged.len(), 1);
    assert_eq!(paged[0].id, thread_id(2));
    // Two threads of the bot have a turn running.
    assert_eq!(open, 2);
}
