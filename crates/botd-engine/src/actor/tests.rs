//! The actor's decisions that no harness can show from outside: what an
//! effect still owes, which refusals a receipt keeps, and a thread whose
//! batch the store refuses every time.

use botd_store::testing::{identity, origin};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    ModelId, ModelSelection, PermissionMode, ProfileId, ProjectId, RequestAnswer, RequestDetails,
    StreamId, StreamVersion, UserMessage,
};
use botd_harness::fake::{FakeDriver, FakeProgram};
use botd_harness::{HarnessDriver, ProcessLedger, ServerInstanceId};
use botd_store::testing::TestDatabase;
use botd_store::{Batch, Decision, Durability, Store};

use super::*;
use crate::bots::MemoryFault;
use crate::runner::{Interrupt, Job};
use crate::{Engine, EngineConfig, NoCheckpoints};
use botd_domain::Feature;
use botd_harness::TurnInput;

const THREAD: ThreadId = ThreadId::from_u128(0x7);
const OTHER: ThreadId = ThreadId::from_u128(0x8);
const TURN: TurnId = TurnId::from_u128(0x100);

fn create() -> ThreadCommand {
    ThreadCommand::Create {
        spec: botd_domain::ThreadSpec {
            project: ProjectId::from_u128(0x1),
            title: "test".to_owned(),
            profile: ProfileId("fake".to_owned()),
            model: ModelSelection {
                model: ModelId("m".to_owned()),
                options: BTreeMap::default(),
            },
            permission_mode: PermissionMode::ApprovalRequired,
            tools: botd_domain::Tools::all(),
            origin: botd_domain::ThreadOrigin::Session,
            ..botd_domain::ThreadSpec::for_test()
        },
    }
}

fn send() -> ThreadCommand {
    ThreadCommand::SendMessage {
        turn: TURN,
        item: botd_domain::ItemId::from_u128(0x200),
        message: UserMessage {
            text: "go".to_owned(),
            attachments: vec![],
        },
    }
}

/// Folds what `command` decides into `state`.
fn client(state: &mut ThreadStream, command: &ThreadCommand) {
    for event in state.decide(command).unwrap() {
        state.apply(&event, now()).unwrap();
    }
}

fn engine_fact(state: &mut ThreadStream, command: &EngineCommand) {
    for event in state.decide_engine(command).unwrap() {
        state.apply(&event, now()).unwrap();
    }
}

/// A thread whose running turn asked for approval and the user answered.
fn answered() -> (ThreadStream, Effect) {
    let mut state = ThreadStream::new(THREAD);
    client(&mut state, &create());
    client(&mut state, &send());
    engine_fact(&mut state, &EngineCommand::StartTurn { turn: TURN });
    engine_fact(
        &mut state,
        &EngineCommand::ConfirmTurnStarted { turn: TURN },
    );
    let request = botd_domain::RequestId::from_u128(0x300);
    engine_fact(
        &mut state,
        &EngineCommand::OpenRequest {
            turn: TURN,
            request,
            details: RequestDetails::Approval {
                action: botd_domain::ApprovalAction::Command,
                summary: "rm".to_owned(),
                options: vec![botd_domain::RequestOption {
                    id: "allow".to_owned(),
                    label: "allow".to_owned(),
                    description: None,
                }],
            },
        },
    );
    let answer = ThreadCommand::AnswerRequest {
        request,
        answer: RequestAnswer::Choose {
            option: "allow".to_owned(),
        },
    };
    let events = state.decide(&answer).unwrap();
    let (id, by) = (identity(), origin());
    let acting = effects::Acting {
        identity: &id,
        origin: &by,
    };
    let effect = effects::owed(
        THREAD,
        botd_domain::ThreadRole::Session,
        &state,
        &events,
        &acting,
    )
    .remove(0);
    for event in events {
        state.apply(&event, now()).unwrap();
    }
    (state, effect)
}

#[test]
fn an_answer_is_handed_out_only_while_its_turn_runs() {
    let (mut state, effect) = answered();
    let drivers = BTreeMap::new();
    assert!(matches!(
        handout(THREAD, &state, &drivers, effect.clone()),
        Some(Handout::Job(Job::Answer { turn: TURN, .. }))
    ));

    // A restart settles the turn: the harness that asked is gone.
    engine_fact(&mut state, &EngineCommand::RecoverTurn { turn: TURN });
    assert!(handout(THREAD, &state, &drivers, effect).is_none());
}

#[test]
fn ids_derived_on_two_threads_from_one_turn_differ() {
    assert_ne!(
        effects::derived("start", THREAD, TURN.as_uuid()),
        effects::derived("start", OTHER, TURN.as_uuid())
    );
}

struct Harness {
    _dir: tempfile::TempDir,
    _db: TestDatabase,
    engine: Engine,
}

impl Harness {
    async fn start(dir: tempfile::TempDir) -> (Self, crate::Boot) {
        Self::start_with(dir, |_| vec![]).await
    }

    /// An engine with the drivers `drivers` makes from the process ledger.
    async fn start_with(
        dir: tempfile::TempDir,
        drivers: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn HarnessDriver>>,
    ) -> (Self, crate::Boot) {
        Self::start_on(dir, TestDatabase::new(), drivers).await
    }

    /// Like `start_with`, over a database some test filled first.
    async fn start_on(
        dir: tempfile::TempDir,
        db: TestDatabase,
        drivers: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn HarnessDriver>>,
    ) -> (Self, crate::Boot) {
        let ledger =
            ProcessLedger::open(&dir.path().join("processes"), ServerInstanceId::random()).unwrap();
        let drivers = drivers(&ledger);
        let (engine, boot) = Engine::start(EngineConfig {
            database: db.target().clone(),
            legacy_database: None,
            durability: Durability::Normal,
            ledger,
            drivers,
            checkpoints: Arc::new(NoCheckpoints),
            workdir: dir.path().to_owned(),
            asks: dir.path().join("asks"),
            interrupt_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(10),
            session_idle_timeout: Duration::from_secs(600),
            max_sessions: std::collections::BTreeMap::new(),
            bots: Some(crate::BotsConfig::default()),
            memory: Err("no memory in these tests".to_owned()),
            activity: crate::ActivityConfig::new(dir.path().join("attachments")),
            tool_endpoint: None,
            identity: identity(),
        })
        .await
        .unwrap();
        (
            Self {
                _dir: dir,
                _db: db,
                engine,
            },
            boot,
        )
    }

    /// An actor for `id` with nothing started, and its report mailbox.
    async fn actor(&self, id: ThreadId) -> (Actor, mpsc::Receiver<Report>) {
        let shared = Arc::clone(&self.engine.shared);
        let state = shared
            .store
            .run(move |s| s.read(|r| r.load::<ThreadStream>(id)))
            .await
            .unwrap()
            .unwrap();
        let (reports_tx, reports) = mpsc::channel(REPORT_MAILBOX);
        let actor = Actor {
            observation: None,
            id,
            state,
            me: mpsc::unbounded_channel().0,
            runner: Runner::spawn(id, Arc::clone(&shared), reports_tx),
            shared,
            todo: VecDeque::new(),
            running: BTreeSet::new(),
            settling: Vec::new(),
            redelivery: super::Redelivery::default(),
            chain: Vec::new(),
            author: None,
        };
        (actor, reports)
    }
}

/// Every later attempt at a derived step uses the same id, so a refusal
/// stored under it would answer them all.
#[tokio::test]
async fn a_refusal_under_a_derived_id_is_not_kept_and_a_clients_is() {
    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let (mut actor, mut reports) = harness.actor(THREAD).await;
    let refuse = |_: &ThreadStream| Err(Rejection::EmptyMessage);
    let create = create();
    let accept = |s: &ThreadStream| s.decide(&create);

    let derived = Id::Derived(effects::derived("test", THREAD, TURN.as_uuid()));
    let first = actor
        .commit(derived, Who::Given(&origin()), refuse)
        .await
        .unwrap();
    assert_eq!(first, Outcome::Rejected(Rejection::EmptyMessage));
    let again = actor
        .commit(derived, Who::Given(&origin()), accept)
        .await
        .unwrap();
    assert!(matches!(again, Outcome::Accepted { .. }), "{again:?}");

    let sent = send();
    let id = Id::Client(CommandId::from_u128(0xC1), &sent);
    actor
        .commit(id, Who::Given(&origin()), refuse)
        .await
        .unwrap();
    let again = actor
        .commit(id, Who::Given(&origin()), accept)
        .await
        .unwrap();
    assert_eq!(again, Outcome::Rejected(Rejection::EmptyMessage));
    actor.wind_down(&mut reports).await;
    harness.engine.shutdown().await;
}

/// A batch the store refuses every time, here because another thread
/// holds the derived id the thread's next turn starts under, as only a
/// forged id can. The thread stops after one restart and says so; boot
/// reports it and the other threads run.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_the_store_refuses_every_time_stops_and_the_rest_boot() {
    let dir = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    // The store's client cannot run inside the test's runtime.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut store = Store::open(db.target(), Durability::Normal).unwrap();
            let mut commit = |thread: ThreadId, command: CommandId, decided: &ThreadCommand| {
                let state = store.read(|r| r.load::<ThreadStream>(thread)).unwrap();
                let events = state.decide(decided).unwrap();
                store
                    .commit(
                        state,
                        Batch {
                            command,
                            recorded_at: now(),
                            origin: origin(),
                            steps: vec![],
                            decision: Decision::Accept {
                                events,
                                effects: vec![],
                            },
                        },
                    )
                    .unwrap();
            };
            commit(THREAD, CommandId::from_u128(0xC1), &create());
            commit(THREAD, CommandId::from_u128(0xC2), &send());
            let forged = effects::derived("start", THREAD, TURN.as_uuid());
            commit(OTHER, forged, &create());
        });
    });

    let (harness, boot) = Harness::start_on(dir, db, |_| vec![]).await;
    let [unrecovered] = &boot.unrecovered[..] else {
        panic!("{boot:?}");
    };
    assert_eq!(unrecovered.thread, THREAD);
    assert!(
        matches!(unrecovered.error, EngineError::Refused(_)),
        "{boot:?}"
    );

    let rename = |title: &str| ThreadCommand::Rename {
        title: title.to_owned(),
    };
    let until = Instant::now() + Duration::from_secs(20);
    let stopped = loop {
        let answer = harness
            .engine
            .dispatch(THREAD, CommandId::from_u128(0xD1), origin(), rename("a"))
            .await;
        match answer {
            Err(EngineError::ThreadStopped(reason)) => break reason,
            Err(EngineError::Unavailable) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => panic!("{other:?}"),
        }
    };
    assert!(stopped.contains(&OTHER.to_string()), "{stopped}");
    // It stays stopped: no restart loop.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(matches!(
        harness
            .engine
            .dispatch(THREAD, CommandId::from_u128(0xD2), origin(), rename("b"))
            .await,
        Err(EngineError::ThreadStopped(_))
    ));
    let other = harness
        .engine
        .dispatch(OTHER, CommandId::from_u128(0xD3), origin(), rename("c"))
        .await
        .unwrap();
    assert!(matches!(other, Outcome::Accepted { .. }), "{other:?}");
    let stream = harness
        .engine
        .read(|r| r.stream_events(StreamId::Thread(THREAD), StreamVersion(0), 100))
        .await
        .unwrap();
    assert_eq!(stream.len(), 2, "the stopped thread wrote nothing");
    harness.engine.shutdown().await;
}

/// The runner names the turn a session still ran when it ended. A turn it
/// does not name, such as one the actor has started and the runner has
/// not yet bound to a session, is left alone.
#[tokio::test]
async fn a_session_end_ends_only_the_turn_it_names() {
    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let (mut actor, mut reports) = harness.actor(THREAD).await;
    for command in [create(), send()] {
        let outcome = actor
            .commit(Id::fresh(), Who::Given(&origin()), |s| s.decide(&command))
            .await
            .unwrap();
        assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    }
    let start = EngineCommand::StartTurn { turn: TURN };
    actor
        .commit(Id::fresh(), Who::Given(&origin()), |s| {
            s.decide_engine(&start)
        })
        .await
        .unwrap();
    let phase = |actor: &Actor| actor.state.thread().unwrap().turn(TURN).unwrap().phase();

    actor
        .on_report(Report::Ended { left_open: None })
        .await
        .unwrap();
    assert_eq!(phase(&actor), TurnPhase::Starting);

    actor
        .on_report(Report::Ended {
            left_open: Some(TURN),
        })
        .await
        .unwrap();
    let turn = actor.state.thread().unwrap().turn(TURN).unwrap();
    assert_eq!(turn.phase(), TurnPhase::Finishing);
    assert_eq!(
        turn.outcome(),
        Some(&botd_domain::TurnOutcome::Failed {
            message: "the harness session ended".to_owned()
        })
    );
    actor.wind_down(&mut reports).await;
    harness.engine.shutdown().await;
}

/// Every id the engine derives is a version 5 UUID and its fresh ids are
/// not. A client id where it derives its ids is refused before anything is
/// decided, and a command that owes an effect under its own id is the
/// client's error, not the engine's: the actor goes on.
#[tokio::test]
async fn a_client_id_where_the_engine_derives_its_ids_is_the_clients_error() {
    let (state, effect) = answered();
    assert!(effects::is_derived(effect.id));
    assert!(effects::is_derived(effects::derived(
        "start",
        THREAD,
        TURN.as_uuid()
    )));
    assert!(!effects::is_derived(Id::fresh().command()));

    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let rename = ThreadCommand::Rename {
        title: "x".to_owned(),
    };
    let refused = harness
        .engine
        .dispatch(THREAD, effect.id, origin(), rename)
        .await;
    assert!(
        matches!(refused, Err(EngineError::ReservedCommandId(id)) if id == effect.id),
        "{refused:?}"
    );

    let (mut actor, mut reports) = harness.actor(THREAD).await;
    let request = state.thread().unwrap().requests()[0].id();
    for command in [create(), send()] {
        actor
            .commit(Id::fresh(), Who::Given(&origin()), |s| s.decide(&command))
            .await
            .unwrap();
    }
    for command in [
        EngineCommand::StartTurn { turn: TURN },
        EngineCommand::ConfirmTurnStarted { turn: TURN },
        EngineCommand::OpenRequest {
            turn: TURN,
            request,
            details: state.thread().unwrap().requests()[0].details().clone(),
        },
    ] {
        actor
            .commit(Id::fresh(), Who::Given(&origin()), |s| {
                s.decide_engine(&command)
            })
            .await
            .unwrap();
    }
    let before = actor.state.version();
    let (reply, answer) = oneshot::channel();
    let handled = actor
        .handle(Msg::Client {
            id: effect.id,
            origin: origin(),
            command: ThreadCommand::AnswerRequest {
                request,
                answer: RequestAnswer::Choose {
                    option: "allow".to_owned(),
                },
            },
            reply,
        })
        .await;
    assert!(handled.is_ok(), "{handled:?}");
    let answer = answer.await.unwrap();
    assert!(
        matches!(answer, Err(EngineError::ReservedCommandId(id)) if id == effect.id),
        "{answer:?}"
    );
    assert_eq!(actor.state.version(), before, "something was written");
    actor.wind_down(&mut reports).await;
    harness.engine.shutdown().await;
}

/// While a thread's actor waits to start again, its commands are answered
/// Unavailable and start no actor: client traffic cannot cut the pause
/// short.
#[tokio::test]
async fn a_thread_waiting_to_restart_answers_unavailable() {
    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let shared = &harness.engine.shared;
    shared.actors().slots.insert(THREAD, crate::Slot::Paused);
    let answer = harness
        .engine
        .dispatch(THREAD, CommandId::from_u128(0xE1), origin(), create())
        .await;
    assert!(
        matches!(answer, Err(EngineError::Unavailable)),
        "{answer:?}"
    );
    assert!(matches!(
        shared.actors().slots.get(&THREAD),
        Some(crate::Slot::Paused)
    ));

    // Once the pause is over, the same command goes through.
    shared.actors().slots.remove(&THREAD);
    let answer = harness
        .engine
        .dispatch(THREAD, CommandId::from_u128(0xE1), origin(), create())
        .await;
    assert!(answer.is_ok(), "{answer:?}");
    harness.engine.shutdown().await;
}

/// Runs this test binary as the fake harness when it was started as one.
#[test]
fn fake_harness() {
    if botd_harness::fake::is_child() {
        botd_harness::fake::run_child();
    }
}

/// Reads the runner's reports, recording each binding, until it said how
/// `effect` went and the harness ended the effect's turn, in either order.
async fn until_ended(reports: &mut mpsc::Receiver<Report>, effect: Effect) {
    let Subject::Turn(turn) = effect.subject else {
        panic!("{effect:?}");
    };
    let (mut done, mut ended) = (false, false);
    let read = async {
        while !(done && ended) {
            match reports.recv().await.unwrap() {
                Report::Bound { recorded, .. } => {
                    let _ = recorded.send(());
                }
                Report::Done { effect: d, .. } if d == effect => done = true,
                Report::Event(HarnessEvent::TurnEnded { turn: t, .. }) if t == turn => {
                    ended = true;
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), read)
        .await
        .expect("the turn never ended");
}

/// A turn for another profile does not run on the session the
/// last turn left open: that session is closed and the profile opens its
/// own.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_on_another_instance_gets_a_session_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let log = |name: &str| dir.path().join(format!("{name}.log"));
    let (a, b) = (log("a"), log("b"));
    let (harness, _) = Harness::start_with(tempfile::tempdir().unwrap(), |ledger| {
        let program = FakeProgram {
            program: std::env::current_exe().unwrap(),
            args: [
                "actor::tests::fake_harness",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
        [("a", &a), ("b", &b)]
            .into_iter()
            .map(|(name, log)| {
                Arc::new(FakeDriver::new(
                    ProfileId(name.to_owned()),
                    program.clone(),
                    "started\nsay hi\n",
                    Some(log.clone()),
                    Arc::clone(ledger),
                )) as Arc<dyn HarnessDriver>
            })
            .collect()
    })
    .await;
    let (reports_tx, mut reports) = mpsc::channel(REPORT_MAILBOX);
    let runner = Runner::spawn(THREAD, Arc::clone(&harness.engine.shared), reports_tx);
    let start = |n: u128, profile: &str| {
        let turn = TurnId::from_u128(0x100 + n);
        let effect = Effect {
            id: effects::derived("test", THREAD, turn.as_uuid()),
            target: THREAD,
            kind: Kind::StartTurn,
            subject: Subject::Turn(turn),
            origin: origin(),
        };
        let job = Job::StartTurn {
            role: botd_domain::ThreadRole::Session,
            effect: effect.clone(),
            profile: ProfileId(profile.to_owned()),
            input: TurnInput {
                thread: THREAD,
                turn,
                message: UserMessage {
                    text: format!("turn {n}"),
                    attachments: vec![],
                },
                model: ModelSelection {
                    model: ModelId("m".to_owned()),
                    options: BTreeMap::default(),
                },
                permission_mode: PermissionMode::ApprovalRequired,
            },
            native: None,
        };
        (effect, job)
    };

    let (first, job) = start(1, "a");
    runner.job(job);
    // The harness ends the turn, which leaves the session free.
    until_ended(&mut reports, first).await;
    let (second, job) = start(2, "b");
    runner.job(job);
    until_ended(&mut reports, second).await;

    let lines = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
    assert!(lines(&b).contains("start_turn turn 2"), "{}", lines(&b));
    assert!(!lines(&a).contains("start_turn turn 2"), "{}", lines(&a));
    reports.close();
    while reports.try_recv().is_ok() {}
    runner.stop().await;
    harness.engine.shutdown().await;
}

/// A harness with no interrupt has its session closed to stop a turn. A
/// turn the harness had already reported ended keeps that end: the report
/// is passed on, not lost to the close.
#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_does_not_drop_an_end_the_harness_already_reported() {
    let (harness, _) = Harness::start_with(tempfile::tempdir().unwrap(), |ledger| {
        let program = FakeProgram {
            program: std::env::current_exe().unwrap(),
            args: [
                "actor::tests::fake_harness",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
        let mut capabilities = FakeDriver::capabilities();
        capabilities.features.remove(&Feature::Interrupt);
        let driver = FakeDriver::new(
            ProfileId("a".to_owned()),
            program,
            "started\nsleep 300\nsay one\nsay two\nsay three\n",
            None,
            Arc::clone(ledger),
        )
        .declaring(capabilities);
        vec![Arc::new(driver) as Arc<dyn HarnessDriver>]
    })
    .await;
    // Room for one report, so the runner waits on this test to read.
    let (reports_tx, mut reports) = mpsc::channel(1);
    let runner = Runner::spawn(THREAD, Arc::clone(&harness.engine.shared), reports_tx);
    let effect = |kind| Effect {
        id: effects::derived("test", THREAD, TURN.as_uuid()),
        target: THREAD,
        kind,
        subject: Subject::Turn(TURN),
        origin: origin(),
    };
    runner.job(Job::StartTurn {
        role: botd_domain::ThreadRole::Session,
        effect: effect(Kind::StartTurn),
        profile: ProfileId("a".to_owned()),
        input: TurnInput {
            thread: THREAD,
            turn: TURN,
            message: UserMessage {
                text: "go".to_owned(),
                attachments: vec![],
            },
            model: ModelSelection {
                model: ModelId("m".to_owned()),
                options: BTreeMap::default(),
            },
            permission_mode: PermissionMode::ApprovalRequired,
        },
        native: None,
    });
    loop {
        match next_report(&mut reports).await {
            Report::Bound { recorded, .. } => {
                let _ = recorded.send(());
            }
            Report::Done { .. } => break,
            Report::Event(HarnessEvent::TurnEnded { .. }) => {
                panic!("the turn ended before its start was reported")
            }
            _ => {}
        }
    }
    // Unread, the rest of the turn piles up behind the one report there is
    // room for, its end included.
    tokio::time::sleep(Duration::from_secs(1)).await;
    runner.interrupt(Interrupt {
        effect: effect(Kind::Interrupt),
        turn: TURN,
    });

    let mut ended = None;
    loop {
        match next_report(&mut reports).await {
            Report::Event(HarnessEvent::TurnEnded { outcome, .. }) => ended = Some(outcome),
            Report::Ended { left_open } => {
                assert_eq!(left_open, None, "the close ended a turn already ended");
            }
            Report::Done { done, .. } => {
                assert!(matches!(done, Done::Interrupted), "{done:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(ended, Some(TurnOutcome::Completed));
    reports.close();
    while reports.try_recv().is_ok() {}
    runner.stop().await;
    harness.engine.shutdown().await;
}

async fn next_report(reports: &mut mpsc::Receiver<Report>) -> Report {
    tokio::time::timeout(Duration::from_secs(20), reports.recv())
        .await
        .expect("the runner reported nothing")
        .expect("the runner is gone")
}

#[test]
fn a_memory_server_that_will_not_change_its_answer_ends_the_effect() {
    use botd_domain::MemoryRefusal;
    use botd_memory::Error;
    let refused = |code| {
        Remembered::of::<()>(&Err(Error::Refused {
            code,
            message: "no".to_owned(),
        }))
    };
    assert!(matches!(Remembered::of(&Ok(())), Remembered::Stored));
    assert!(matches!(
        refused(MemoryRefusal::BadRequest),
        Remembered::Dropped(why) if why == "no"
    ));
    assert!(matches!(
        Remembered::of::<()>(&Err(Error::Unsupported {
            call: "remember".to_owned()
        })),
        Remembered::Dropped(_)
    ));
    // A credential a person can still add, and a server that is away, may
    // answer differently later.
    assert!(matches!(
        refused(MemoryRefusal::Unauthorized),
        Remembered::Retry(MemoryFault::Credentials(_))
    ));
    assert!(matches!(
        refused(MemoryRefusal::Forbidden),
        Remembered::Retry(MemoryFault::Credentials(_))
    ));
    assert!(matches!(
        Remembered::of::<()>(&Err(Error::Unavailable("down".to_owned()))),
        Remembered::Retry(MemoryFault::Unreachable)
    ));
}

/// The item that says the memory server failed the bot is one fact while the
/// fault stands, however many turns run without memory, and it goes when the
/// server answers at all, a refusal that ends the turn's remembering included.
#[tokio::test]
async fn the_memory_item_is_one_fact_and_goes_when_the_server_answers() {
    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let (mut actor, mut reports) = harness.actor(THREAD).await;
    let create = create();
    let first = Id::Derived(effects::derived("test", THREAD, TURN.as_uuid()));
    actor
        .commit(first, Who::Given(&origin()), |s| s.decide(&create))
        .await
        .unwrap();
    let open = |actor: &Actor| -> Vec<String> {
        actor
            .state
            .thread()
            .unwrap()
            .open_decisions()
            .map(|d| d.question().to_owned())
            .collect()
    };

    actor
        .memory_missing(&MemoryFault::Unreachable)
        .await
        .unwrap();
    let [question] = &open(&actor)[..] else {
        panic!("one item: {:?}", open(&actor));
    };
    assert!(question.contains("could not be reached"), "{question}");
    // A turn that follows, whatever the fault, writes nothing more.
    let version = actor.state.version();
    actor
        .memory_missing(&MemoryFault::Credentials("no".to_owned()))
        .await
        .unwrap();
    actor
        .memory_missing(&MemoryFault::Unreachable)
        .await
        .unwrap();
    assert_eq!(actor.state.version(), version);

    // The server answered, and refused the turn for good: it is there.
    let effect = Effect::new(THREAD, Kind::Remember, Subject::Turn(TURN), origin());
    actor
        .remembered(effect, Remembered::Dropped("no".to_owned()))
        .await
        .unwrap();
    assert_eq!(open(&actor), Vec::<String>::new());

    // A second outage is an item of its own, in the words of its fault.
    actor
        .memory_missing(&MemoryFault::Credentials("bad token".to_owned()))
        .await
        .unwrap();
    let [again] = &open(&actor)[..] else {
        panic!("one item: {:?}", open(&actor));
    };
    assert!(
        again.contains("refused this bot's credentials") && again.contains("bad token"),
        "{again}"
    );
    actor.wind_down(&mut reports).await;
    harness.engine.shutdown().await;
}

/// The declaration of a bot commits with the effect that owes its standing
/// thread, so a crash between the two leaves the effect for the next start.
#[tokio::test(flavor = "multi_thread")]
async fn a_standing_thread_a_crash_left_uncreated_is_created_at_the_next_start() {
    use botd_domain::{
        BotEngineCommand, BotName, BotStream, ThreadOrigin, ThreadRole, ThreadSpec, Tools,
    };

    let bot = botd_domain::BotId::from_u128(0xB0);
    let standing = ThreadId::from_u128(0x77);
    let dir = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut store = Store::open(db.target(), Durability::Normal).unwrap();
            let state = store.read(|r| r.load::<BotStream>(bot)).unwrap();
            let events = state
                .decide(&BotEngineCommand::Declare {
                    name: BotName::new("chief").unwrap(),
                    description: String::new(),
                    standing,
                    spec: ThreadSpec {
                        project: ProjectId::from_u128(0x1),
                        title: "chief".to_owned(),
                        profile: ProfileId("fake".to_owned()),
                        model: ModelSelection {
                            model: ModelId("fake-model".to_owned()),
                            options: BTreeMap::default(),
                        },
                        permission_mode: PermissionMode::Auto,
                        tools: Tools::all(),
                        origin: ThreadOrigin::default(),
                        ..ThreadSpec::for_test()
                    },
                })
                .unwrap();
            let (id, by) = (identity(), origin());
            let owed = effects::bot_owed(
                &state,
                &events,
                &effects::Acting {
                    identity: &id,
                    origin: &by,
                },
            );
            assert_eq!(owed.len(), 1, "the new thread is the one effect owed");
            store
                .commit(
                    state,
                    Batch {
                        command: CommandId::from_u128(0xC1),
                        recorded_at: now(),
                        origin: origin(),
                        steps: vec![],
                        decision: Decision::Accept {
                            events,
                            effects: effects::rows(&owed),
                        },
                    },
                )
                .unwrap();
        });
    });

    // The thread does not exist yet. The next start creates it.
    let (harness, restart) = Harness::start_on(dir, db, |_| vec![]).await;
    assert!(restart.unrecovered.is_empty(), "{restart:?}");
    assert_eq!(restart.effects, 1);
    let state: ThreadStream = harness
        .engine
        .read(move |r| r.load(standing))
        .await
        .unwrap();
    assert_eq!(
        state.thread().map(botd_domain::Thread::role),
        Some(ThreadRole::Standing { bot })
    );
    let pending = harness
        .engine
        .read(|r| r.pending_effects(None, 10))
        .await
        .unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    harness.engine.shutdown().await;
}

#[test]
fn a_commit_refused_for_the_callers_mistake_answers_and_leaves_the_actor_going() {
    let id = CommandId::from_u128(0xC0);
    let ask = |failure: CommitFailure| {
        let (reply, mut rx) = oneshot::channel();
        let went_on = answer(id, Err(failure), reply).is_ok();
        (went_on, rx.try_recv().expect("an answer"))
    };
    let (went_on, said) = ask(CommitFailure::Refused(CommitError::CommandIdTaken {
        command: id,
        stream: StreamId::Thread(OTHER),
    }));
    assert!(went_on);
    assert!(
        matches!(said, Err(EngineError::CommandIdTaken { .. })),
        "{said:?}"
    );

    let (went_on, said) = ask(CommitFailure::Refused(CommitError::EffectIdTaken(id)));
    assert!(went_on);
    assert!(
        matches!(said, Err(EngineError::ReservedCommandId(_))),
        "{said:?}"
    );

    // Another command's effect id is not the caller's mistake, and neither is
    // a store that failed: both stop the actor, and both say so.
    let (went_on, said) = ask(CommitFailure::Refused(CommitError::EffectIdTaken(
        CommandId::from_u128(0xC1),
    )));
    assert!(!went_on);
    assert!(matches!(said, Err(EngineError::Refused(_))), "{said:?}");
    let (went_on, said) = ask(CommitFailure::Storage);
    assert!(!went_on);
    assert!(matches!(said, Err(EngineError::Unavailable)), "{said:?}");
}

#[tokio::test]
async fn observations_are_transient_and_bound_to_a_confirmed_live_turn() {
    use botd_domain::{ObservationGap, ToolKind, TurnObservation};
    let (harness, _) = Harness::start(tempfile::tempdir().unwrap()).await;
    let (mut actor, mut reports) = harness.actor(THREAD).await;
    let evidence = |thread, turn, kinds: Vec<ToolKind>| HarnessEvent::CapabilitiesObserved {
        thread,
        turn,
        observation: TurnObservation {
            offered: Ok(kinds.into_iter().collect()),
            enforcement: Err(ObservationGap::Unobserved),
            provider: Err(ObservationGap::Unobserved),
        },
    };
    let live = evidence(THREAD, TURN, vec![ToolKind::Read]);
    assert_eq!(live.engine_commands(), Vec::<EngineCommand>::new());
    client(&mut actor.state, &create());
    client(&mut actor.state, &send());
    engine_fact(&mut actor.state, &EngineCommand::StartTurn { turn: TURN });
    actor.ingest(live.clone()).await.unwrap();
    assert!(actor.observation.is_none());
    engine_fact(
        &mut actor.state,
        &EngineCommand::ConfirmTurnStarted { turn: TURN },
    );
    actor.ingest(evidence(OTHER, TURN, vec![])).await.unwrap();
    actor
        .ingest(evidence(THREAD, TurnId::from_u128(2), vec![]))
        .await
        .unwrap();
    assert!(actor.observation.is_none());
    actor.ingest(live.clone()).await.unwrap();
    assert!(actor.observation.is_some());
    actor.ingest(evidence(THREAD, TURN, vec![])).await.unwrap();
    assert_eq!(
        actor.observation.as_ref().unwrap().1.offered,
        Ok(BTreeSet::new())
    );
    actor
        .on_report(Report::Ended { left_open: None })
        .await
        .unwrap();
    assert!(actor.observation.is_none());
    client(&mut actor.state, &ThreadCommand::Interrupt { turn: TURN });
    actor.ingest(live).await.unwrap();
    assert!(actor.observation.is_none());
    actor.wind_down(&mut reports).await;
    harness.engine.shutdown().await;
}

#[test]
fn scoped_memory_denial_ends_the_write_without_changing_transport_recovery() {
    use botd_domain::MemoryRefusal;
    use botd_memory::Error;

    for code in [MemoryRefusal::Unauthorized, MemoryRefusal::Forbidden] {
        let answer = Err::<(), _>(Error::Refused {
            code,
            message: "private server detail".to_owned(),
        });
        assert!(matches!(
            Remembered::for_write(&answer, true),
            Remembered::Dropped(reason) if reason == "scoped memory write denied"
        ));
        assert!(matches!(
            Remembered::for_write(&answer, false),
            Remembered::Retry(MemoryFault::Credentials(_))
        ));
    }
    assert!(matches!(
        Remembered::for_write::<()>(&Err(Error::Unavailable("offline".to_owned())), true),
        Remembered::Retry(MemoryFault::Unreachable)
    ));
}
