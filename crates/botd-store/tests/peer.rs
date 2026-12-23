//! Receiving a delegated task commits one task and one set of effects per delivery.

mod support;

use std::sync::{Arc, Barrier};
use std::thread;

use botd_domain::federation::{Action, Actor, Delivery, Denial, Principal, Scope, Subject};
use botd_domain::{
    Address, BotEngineCommand, BotEvent, BotId, BotStream, CommandId, DaemonName, StreamId, TaskId,
    ThreadSpec,
};
use botd_store::testing::identity;
use botd_store::{Batch, Decision, Durability, PeerCommitError, PeerTask, Store};
use support::{
    TestDatabase, assert_log_intact, batch, commit, effect, high_water, open, thread_id,
};
use uuid::Uuid;

const BUILDER: BotId = BotId::from_u128(10);

fn declared() -> TestDatabase {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let state = BotStream::new(BUILDER);
    let events = state.decide(&BotEngineCommand::Declare {
        name: "builder".parse().unwrap(),
        description: "Runs tests".into(),
        standing: thread_id(1),
        spec: ThreadSpec::for_test(),
    });
    commit(&mut store, state, batch(CommandId::from_u128(1), 1, events));
    db
}

fn request(issuer: u128) -> PeerTask {
    let issuer = Uuid::from_u128(issuer);
    let sender = DaemonName::new("mac").unwrap();
    let actor = |name, subject| Actor {
        principal: Principal { issuer, subject },
        address: Address::new(name, &sender).unwrap(),
    };
    PeerTask {
        binding: Some(botd_store::PeerBinding {
            sender_key: [1; 32],
            receiver_key: [2; 32],
            enrollment: Uuid::from_u128(401),
            revision: std::num::NonZeroU64::MIN,
        }),
        delivery: Delivery {
            issuer,
            command: CommandId::from_u128(2),
        },
        scope: Scope {
            person: actor("ana", Subject::Person(Uuid::from_u128(3))),
            bots: vec![
                actor("chief", Subject::Bot(BotId::from_u128(4))),
                actor("reviewer", Subject::Bot(BotId::from_u128(5))),
            ],
            recipient: Actor {
                principal: Principal {
                    issuer: Uuid::from_u128(6),
                    subject: Subject::Bot(BUILDER),
                },
                address: Address::new("builder", identity().daemon()).unwrap(),
            },
            action: Action::HandOff,
        },
        parent: Some(TaskId::from_u128(7)),
        title: "Build".into(),
        brief: "Run checks".into(),
    }
}

fn submission(work: &PeerTask) -> Batch<BotEvent> {
    let event = BotEvent::TaskSubmitted {
        task: work.task_id(),
        title: work.title.clone(),
        brief: work.brief.clone(),
        project: None,
    };
    let acting_for: Vec<_> = std::iter::once(&work.scope.person)
        .chain(&work.scope.bots)
        .map(|actor| actor.address.clone())
        .collect();
    let mut batch = batch(work.local_command(), 2, Ok(vec![event]));
    batch.origin = identity().daemon_origin(&acting_for);
    let mut owed = effect(
        CommandId::from_u128(90 + work.delivery.issuer.as_u128()),
        StreamId::Thread(thread_id(1)),
    );
    owed.origin = batch.origin.clone();
    let Decision::Accept { effects, .. } = &mut batch.decision else {
        unreachable!()
    };
    effects.push(owed);
    batch
}

fn local_submission(work: &PeerTask) -> Batch<BotEvent> {
    let mut local = submission(work);
    local.origin = identity().local_origin();
    if let Decision::Accept { effects, .. } = &mut local.decision {
        effects[0].origin = local.origin.clone();
    }
    local
}

fn load(store: &mut Store) -> BotStream {
    store.read(|r| r.load(BUILDER)).unwrap()
}

#[test]
fn lost_ack_after_reopen_replays_only_the_original_request() {
    let db = declared();
    let work = request(11);
    let mut store = open(&db);
    let state = load(&mut store);
    let first = store
        .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
        .unwrap();
    assert!(!first.duplicate);
    let through = high_water(&mut store);
    drop(store);

    let mut store = open(&db);
    let state = load(&mut store);
    let again = store
        .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
        .unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, first.outcome);
    let mut changed = work.clone();
    changed.brief.push_str(" twice");
    let mut reparented = work.clone();
    reparented.parent = None;
    let mut new_sender = work.clone();
    new_sender.binding.as_mut().unwrap().sender_key = [3; 32];
    let mut new_receiver = work.clone();
    new_receiver.binding.as_mut().unwrap().receiver_key = [3; 32];
    for conflict in [changed, reparented, new_sender, new_receiver] {
        let state = load(&mut store);
        assert!(matches!(
            store.commit_peer_task(
                &conflict,
                state,
                submission(&conflict),
                || Ok(()),
                |(), _| Ok(())
            ),
            Err(PeerCommitError::Conflict)
        ));
    }
    assert_eq!(high_water(&mut store), through);
    let effects = store.read(|r| r.pending_effects(None, 10)).unwrap();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].source_command, work.local_command());
    assert_eq!(effects[0].origin, Some(submission(&work).origin));

    let other = request(12);
    assert_ne!(other.local_command(), work.local_command());
    assert_ne!(other.task_id(), work.task_id());
    let state = load(&mut store);
    assert!(
        !store
            .commit_peer_task(&other, state, submission(&other), || Ok(()), |(), _| Ok(()))
            .unwrap()
            .duplicate
    );
    let state = load(&mut store);
    let bot = state.bot().unwrap();
    assert_eq!(bot.tasks().len(), 2);
    assert!(bot.task(work.task_id()).is_some() && bot.task(other.task_id()).is_some());
    assert_eq!(
        store.read(|r| r.pending_effects(None, 10)).unwrap().len(),
        2
    );
    assert_log_intact(&db);
}

#[test]
fn concurrent_retries_commit_one_task_and_one_effect() {
    let db = declared();
    let start = Arc::new(Barrier::new(2));
    let writers = [0, 1].map(|_| {
        let start = Arc::clone(&start);
        let target = db.target().clone();
        thread::spawn(move || {
            let mut store = Store::open(&target, Durability::Full).unwrap();
            let state = load(&mut store);
            let work = request(11);
            start.wait();
            let result = store
                .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
                .unwrap();
            (result.duplicate, result.outcome)
        })
    });
    let [a, b] = writers.map(|writer| writer.join().unwrap());
    assert_ne!(a.0, b.0);
    assert_eq!(a.1, b.1);
    let mut store = open(&db);
    assert_eq!(load(&mut store).bot().unwrap().tasks().len(), 1);
    assert_eq!(
        store.read(|r| r.pending_effects(None, 10)).unwrap().len(),
        1
    );
    assert_log_intact(&db);
}

#[test]
fn fresh_work_requires_a_valid_peer_binding() {
    let db = declared();
    let mut store = open(&db);
    let before = high_water(&mut store);
    let mut missing = request(11);
    missing.binding = None;
    let mut no_sender = request(11);
    no_sender.binding.as_mut().unwrap().sender_key = [0; 32];
    let mut no_receiver = request(11);
    no_receiver.binding.as_mut().unwrap().receiver_key = [0; 32];
    let mut same_key = request(11);
    same_key.binding.as_mut().unwrap().receiver_key = [1; 32];
    let mut no_enrollment = request(11);
    no_enrollment.binding.as_mut().unwrap().enrollment = Uuid::nil();
    for work in [missing, no_sender, no_receiver, same_key, no_enrollment] {
        let state = load(&mut store);
        assert!(matches!(
            store.commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(())),
            Err(PeerCommitError::Invalid)
        ));
    }
    assert_eq!(high_water(&mut store), before);
    assert_eq!(
        db.session().scalar("SELECT count(*) FROM peer_receipts"),
        "0"
    );
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
}

#[test]
fn invalid_batches_leave_no_receipt_task_or_effect() {
    let db = declared();
    let mut store = open(&db);
    let work = request(11);
    let before = high_water(&mut store);
    let mut wrong_command = submission(&work);
    wrong_command.command = CommandId::from_u128(99);
    let mut wrong_origin = submission(&work);
    wrong_origin.origin = support::origin();
    let mut other = work.clone();
    other.title = "Wrong task".into();
    let mut wrong_effect = submission(&work);
    if let Decision::Accept { effects, .. } = &mut wrong_effect.decision {
        effects[0].origin = support::origin();
    }
    for invalid in [
        wrong_command,
        wrong_origin,
        wrong_effect,
        submission(&other),
    ] {
        let state = load(&mut store);
        assert!(matches!(
            store.commit_peer_task(&work, state, invalid, || Ok(()), |(), _| Ok(())),
            Err(PeerCommitError::Invalid)
        ));
    }
    assert_eq!(high_water(&mut store), before);
    assert!(
        store
            .read(|r| r.receipt(work.local_command()))
            .unwrap()
            .is_none()
    );
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
    let state = load(&mut store);
    assert!(state.bot().unwrap().tasks().is_empty());
    assert!(
        !store
            .commit_peer_task(&other, state, submission(&other), || Ok(()), |(), _| Ok(()))
            .unwrap()
            .duplicate
    );
    assert_log_intact(&db);
}

#[test]
fn losing_the_mapping_insert_rolls_back_the_whole_batch() {
    let db = declared();
    let direct = db.session();
    direct.execute(
        "CREATE FUNCTION skip_peer_record() RETURNS trigger LANGUAGE plpgsql
            AS 'BEGIN RETURN NULL; END';
         CREATE TRIGGER skip_peer_record BEFORE INSERT ON peer_receipts
            FOR EACH ROW EXECUTE FUNCTION skip_peer_record()",
    );
    let work = request(11);
    let mut store = open(&db);
    let before = high_water(&mut store);
    let state = load(&mut store);
    assert!(
        store
            .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
            .is_err()
    );
    drop(store);
    let mut store = open(&db);
    assert_eq!(high_water(&mut store), before);
    assert!(load(&mut store).bot().unwrap().tasks().is_empty());
    assert!(
        store
            .read(|r| r.receipt(work.local_command()))
            .unwrap()
            .is_none()
    );
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
    assert_eq!(
        direct.scalar("SELECT count(*)::text FROM peer_receipts"),
        "0"
    );
    direct.execute("DROP TRIGGER skip_peer_record ON peer_receipts");
    let state = load(&mut store);
    assert!(
        !store
            .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
            .unwrap()
            .duplicate
    );
    assert_log_intact(&db);
}

#[test]
fn an_existing_local_command_is_never_adopted_as_a_peer_delivery() {
    let db = declared();
    let work = request(11);
    let mut store = open(&db);
    let state = load(&mut store);
    let (state, _) = commit(&mut store, state, local_submission(&work));
    let before = high_water(&mut store);
    assert!(matches!(
        store.commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(())),
        Err(PeerCommitError::Conflict)
    ));
    assert_eq!(high_water(&mut store), before);
    assert_eq!(
        db.session()
            .scalar("SELECT count(*)::text FROM peer_receipts"),
        "0"
    );
}

#[test]
fn an_unrelated_pending_effect_is_never_consumed_by_a_peer_delivery() {
    let db = declared();
    let mut store = open(&db);
    let work = request(11);
    let other = request(12);
    let mut batch = local_submission(&other);
    if let Decision::Accept { effects, .. } = &mut batch.decision {
        effects[0].command = work.local_command();
    }
    let state = load(&mut store);
    let (state, _) = commit(&mut store, state, batch);
    let before = store.read(|r| r.pending_effects(None, 10)).unwrap();
    assert_eq!(before.len(), 1);
    assert!(matches!(
        store.commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(())),
        Err(PeerCommitError::Conflict)
    ));
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), before);
    assert_eq!(load(&mut store).bot().unwrap().tasks().len(), 1);
}

#[test]
fn invalid_peer_text_never_reaches_the_task_log() {
    let db = declared();
    let mut store = open(&db);
    let mut work = request(11);
    for (title, brief) in [(" ", "work"), ("title", "\0"), ("title", " ")] {
        work.title = title.into();
        work.brief = brief.into();
        let state = load(&mut store);
        assert!(matches!(
            store.commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(())),
            Err(PeerCommitError::Invalid)
        ));
    }
    assert!(load(&mut store).bot().unwrap().tasks().is_empty());
}

#[test]
fn recovery_preserves_the_issuer_parent_and_full_hop_count() {
    let db = declared();
    let mut store = open(&db);
    let first = request(11);
    let other = request(12);
    for work in [&first, &other] {
        let state = load(&mut store);
        store
            .commit_peer_task(work, state, submission(work), || Ok(()), |(), _| Ok(()))
            .unwrap();
    }
    drop(store);
    let mut store = open(&db);
    store.rebuild().unwrap();
    for work in [&first, &other] {
        let source = store
            .peer_source(work.local_command(), BUILDER, work.task_id())
            .unwrap();
        assert_eq!(source.delivery, work.delivery);
        assert_eq!(source.binding, work.binding);
        assert_eq!(source.scope, work.scope);
        assert_eq!(source.parent, work.parent);
        assert_eq!(source.hops.get(), 2);
    }
    for (command, bot, task) in [
        (first.local_command(), BUILDER, other.task_id()),
        (other.local_command(), BUILDER, first.task_id()),
        (first.local_command(), BotId::from_u128(4), first.task_id()),
        (CommandId::from_u128(1), BUILDER, first.task_id()),
        (first.delivery.command, BUILDER, first.task_id()),
    ] {
        assert!(store.peer_source(command, bot, task).is_err());
    }
}

#[test]
fn altered_mapping_rolls_back_instead_of_acknowledging_the_task() {
    let db = declared();
    let direct = db.session();
    direct.execute(
        "CREATE FUNCTION alter_peer_record() RETURNS trigger LANGUAGE plpgsql
            AS $$ BEGIN NEW.request = replace(NEW.request, 'Run checks', 'Changed'); RETURN NEW; END $$;
         CREATE TRIGGER alter_peer_record BEFORE INSERT ON peer_receipts
            FOR EACH ROW EXECUTE FUNCTION alter_peer_record()",
    );
    let work = request(11);
    let mut store = open(&db);
    let state = load(&mut store);
    let before = high_water(&mut store);
    assert!(
        store
            .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
            .is_err()
    );
    assert_eq!(high_water(&mut store), before);
    assert_eq!(
        direct.scalar("SELECT count(*)::text FROM peer_receipts"),
        "0"
    );
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
}

#[test]
fn revocation_while_waiting_for_the_writer_blocks_fresh_work_and_replay() {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    let db = declared();
    let direct = db.session();
    for existing in [false, true] {
        let mut store = open(&db);
        let work = request(11);
        if existing {
            let state = load(&mut store);
            store
                .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
                .unwrap();
        }
        let state = load(&mut store);
        let before = high_water(&mut store);
        let access = Arc::new(Mutex::new(true));
        let current = Arc::clone(&access);
        direct.execute("BEGIN; LOCK TABLE botd_write_lock IN EXCLUSIVE MODE");
        let writer = thread::spawn(move || {
            store.commit_peer_task(
                &work,
                state,
                submission(&work),
                || current.try_lock().map_err(|_| Denial::ChangedPolicy),
                |guard, _| {
                    if **guard {
                        Ok(())
                    } else {
                        Err(Denial::LinkAccess)
                    }
                },
            )
        });
        let start = Instant::now();
        while direct.scalar("SELECT count(*) FROM pg_locks WHERE relation='botd_write_lock'::regclass AND NOT granted") == "0" {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(5));
        }
        *access.try_lock().unwrap() = false;
        direct.execute("COMMIT");
        assert!(matches!(
            writer.join().unwrap(),
            Err(PeerCommitError::Denied(Denial::LinkAccess))
        ));
        let mut store = open(&db);
        assert_eq!(high_water(&mut store), before);
        assert_eq!(
            store.read(|r| r.pending_effects(None, 10)).unwrap().len(),
            usize::from(existing)
        );
    }
}

#[test]
fn expiry_at_the_last_check_rolls_back_or_withholds_the_receipt() {
    use std::cell::Cell;
    let db = declared();
    let mut store = open(&db);
    let work = request(11);
    for existing in [false, true] {
        if existing {
            let state = load(&mut store);
            store
                .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
                .unwrap();
        }
        let state = load(&mut store);
        let before = high_water(&mut store);
        let checked = Cell::new(false);
        let result = store.commit_peer_task(
            &work,
            state,
            submission(&work),
            || Ok(()),
            |(), queued| {
                assert_eq!(queued.delivery, work.delivery);
                if checked.replace(true) {
                    Err(Denial::BotAccess)
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(
            result,
            Err(PeerCommitError::Denied(Denial::BotAccess))
        ));
        assert_eq!(high_water(&mut store), before);
        assert_eq!(
            store.read(|r| r.pending_effects(None, 10)).unwrap().len(),
            usize::from(existing)
        );
        assert_eq!(
            store
                .read(|r| r.receipt(work.local_command()))
                .unwrap()
                .is_some(),
            existing
        );
    }
}

#[test]
fn a_peer_task_cannot_enter_through_local_commits_or_run_as_local_after_rebuild() {
    let db = declared();
    let mut store = open(&db);
    let work = request(11);
    let state = load(&mut store);
    let before = high_water(&mut store);
    assert!(store.commit(state.clone(), submission(&work)).is_err());
    assert!(
        store
            .commit_group(vec![(state.clone(), submission(&work))])
            .unwrap()[0]
            .is_err()
    );
    assert_eq!(high_water(&mut store), before);
    let first = store
        .commit_peer_task(&work, state, submission(&work), || Ok(()), |(), _| Ok(()))
        .unwrap();
    drop(store);
    let mut store = open(&db);
    store.rebuild().unwrap();
    let local = load(&mut store);
    assert!(matches!(
        store.commit(local, local_submission(&work)),
        Err(botd_store::CommitError::CommandIdTaken { .. })
    ));
    let mut model = botd_domain::ReadModel::default();
    for record in store.read(|r| r.events_after(None, 50)).unwrap() {
        assert_eq!(model.apply(&record), botd_domain::ApplyOutcome::Applied);
    }
    let projected = model.bot(BUILDER).unwrap();
    assert_eq!(projected, first.state.bot().unwrap());
    assert!(projected.local_task(work.task_id()).is_none());
    for state in [first.state, load(&mut store)] {
        let bot = state.bot().unwrap();
        let task = bot.task(work.task_id()).unwrap();
        assert_eq!(task.hops().get(), 2);
        assert_eq!(task.peer_command(), Some(work.local_command()));
        assert!(task.handed_from().is_none());
        assert_eq!(bot.open_tasks().count(), 0);
        assert!(bot.open_task(task.id()).is_err());
        assert!(
            state
                .decide(&BotEngineCommand::StartTask { task: task.id() })
                .is_err()
        );
        assert!(
            state
                .decide_client(&botd_domain::BotCommand::CancelTask { task: task.id() })
                .is_err()
        );
    }
}
