//! Rebuilt read models equal incrementally built ones, value for value.
//!
//! Each case commits a random script of client and engine commands over one
//! project and three threads, with small id pools so ids collide and most
//! paths are reached. Some commands owe effects, some carry out a pending
//! effect, and some retry an earlier command id. The generator follows the
//! one in `botd-domain/tests/properties.rs`, widened to several streams.

mod support;

use std::collections::BTreeMap;

use botd_domain::{
    ApprovalAction, ClosedStatus, CommandId, EngineCommand, ItemId, ItemOutcome, ItemResult,
    PermissionMode, ProjectCommand, ProjectStream, ProviderContent, Question, QuestionAnswer,
    RequestAnswer, RequestDetails, RequestId, RequestOption, StreamId, ThreadCommand, ThreadStream,
    Timestamp, TurnCheckpoint, TurnId, TurnOutcome, Usage,
};
use botd_store::{Batch, Decision, Outcome, Store};
use proptest::prelude::*;
use support::{
    PROJECT, TestDatabase, assert_log_intact, assert_rebuild_equal, create_project, create_thread,
    dump_read_models, effect, message, model, open, thread_id,
};

const THREADS: u8 = 3;
const TURNS: u8 = 3;
const ITEMS: u8 = 6;
const REQUESTS: u8 = 2;

fn turn(n: u8) -> TurnId {
    TurnId::from_u128(0x100 + u128::from(n))
}

fn item(n: u8) -> ItemId {
    ItemId::from_u128(0x200 + u128::from(n))
}

fn request(n: u8) -> RequestId {
    RequestId::from_u128(0x300 + u128::from(n))
}

fn option(id: &str) -> RequestOption {
    RequestOption {
        id: id.to_owned(),
        label: id.to_owned(),
        description: None,
    }
}

fn approval() -> RequestDetails {
    RequestDetails::Approval {
        action: ApprovalAction::Command,
        summary: "run cargo test".to_owned(),
        options: vec![option("allow"), option("deny")],
    }
}

fn question() -> RequestDetails {
    RequestDetails::Question {
        questions: vec![Question {
            id: "q".to_owned(),
            prompt: "Which branch?".to_owned(),
            options: vec![option("main")],
            multi_select: false,
            free_text: true,
        }],
    }
}

fn answer_main() -> RequestAnswer {
    RequestAnswer::Answers {
        answers: BTreeMap::from([(
            "q".to_owned(),
            QuestionAnswer {
                selected: vec!["main".to_owned()],
                text: None,
            },
        )]),
    }
}

#[derive(Clone, Debug)]
enum Cmd {
    Client(ThreadCommand),
    Engine(EngineCommand),
}

#[derive(Clone, Debug)]
enum Step {
    Project(ProjectCommand),
    Thread {
        thread: u8,
        cmd: Box<Cmd>,
        owes_effect: bool,
    },
    /// Carries out the pending effect at this index (mod the count) on its thread.
    CarryOutEffect(usize),
    /// Retries the command of the step at this index (mod the steps so far).
    Retry(usize),
}

fn arb_turn() -> impl Strategy<Value = TurnId> {
    (0..TURNS).prop_map(turn)
}

fn arb_content() -> impl Strategy<Value = ProviderContent> {
    prop_oneof![
        Just(ProviderContent::AssistantMessage {
            text: "a".to_owned()
        }),
        Just(ProviderContent::Reasoning {
            text: "r".to_owned()
        }),
        Just(ProviderContent::Command {
            command: "ls".to_owned(),
        }),
        Just(ProviderContent::Tool {
            name: "grep".to_owned(),
            input: serde_json::json!({"pattern": "fn", "paths": ["a", "b"]}),
        }),
    ]
}

fn arb_closed() -> impl Strategy<Value = ClosedStatus> {
    prop_oneof![
        Just(ClosedStatus::Completed),
        Just(ClosedStatus::Failed),
        Just(ClosedStatus::Interrupted),
    ]
}

fn arb_result() -> impl Strategy<Value = Option<ItemResult>> {
    prop_oneof![
        Just(None),
        Just(Some(ItemResult::Command {
            output: "x".to_owned(),
            exit_code: Some(0)
        })),
        Just(Some(ItemResult::Command {
            output: String::new(),
            exit_code: None
        })),
        Just(Some(ItemResult::Tool {
            output: serde_json::json!({"matches": 3}),
            is_error: false
        })),
        Just(Some(ItemResult::Tool {
            output: serde_json::json!("no index"),
            is_error: true
        })),
    ]
}

fn arb_item_outcome() -> impl Strategy<Value = ItemOutcome> {
    (arb_closed(), arb_result()).prop_map(|(status, result)| ItemOutcome { status, result })
}

/// In progress, or ended in any way, fit for the item or not.
fn arb_record_outcome() -> impl Strategy<Value = Option<ItemOutcome>> {
    prop_oneof![1 => Just(None), 2 => arb_item_outcome().prop_map(Some)]
}

fn arb_client() -> impl Strategy<Value = ThreadCommand> {
    prop_oneof![
        2 => Just(create_thread()),
        1 => prop_oneof![Just("a"), Just("b")]
            .prop_map(|t| ThreadCommand::Rename { title: t.to_owned() }),
        1 => any::<bool>().prop_map(|archived| ThreadCommand::SetArchived { archived }),
        1 => prop_oneof![Just(PermissionMode::Auto), Just(PermissionMode::FullAccess)]
            .prop_map(|mode| ThreadCommand::SetPermissionMode { mode }),
        1 => prop_oneof![Just("opus"), Just("sonnet")]
            .prop_map(|m| ThreadCommand::SetModel { model: model(m) }),
        4 => (0..TURNS, 0..ITEMS).prop_map(|(t, i)| ThreadCommand::SendMessage {
            turn: turn(t),
            item: item(i),
            message: message(&format!("message {i}")),
        }),
        2 => arb_turn().prop_map(|turn| ThreadCommand::Interrupt { turn }),
        1 => arb_turn().prop_map(|turn| ThreadCommand::CancelQueuedTurn { turn }),
        3 => (0..REQUESTS, prop_oneof![
                Just(RequestAnswer::Choose { option: "allow".to_owned() }),
                Just(RequestAnswer::Choose { option: "nope".to_owned() }),
                Just(answer_main()),
            ])
            .prop_map(|(r, answer)| ThreadCommand::AnswerRequest { request: request(r), answer }),
    ]
}

fn arb_engine() -> impl Strategy<Value = EngineCommand> {
    prop_oneof![
        4 => arb_turn().prop_map(|turn| EngineCommand::StartTurn { turn }),
        4 => arb_turn().prop_map(|turn| EngineCommand::ConfirmTurnStarted { turn }),
        5 => (arb_turn(), 0..ITEMS, arb_content(), arb_record_outcome()).prop_map(
            |(turn, i, content, outcome)| EngineCommand::RecordItem {
                turn,
                item: item(i),
                content,
                outcome,
            }
        ),
        4 => (arb_turn(), 0..ITEMS, arb_item_outcome()).prop_map(
            |(turn, i, outcome)| EngineCommand::CloseItem {
                turn,
                item: item(i),
                outcome,
            }
        ),
        5 => (arb_turn(), 0..REQUESTS, prop_oneof![Just(approval()), Just(question())]).prop_map(
            |(turn, r, details)| EngineCommand::OpenRequest {
                turn,
                request: request(r),
                details,
            }
        ),
        1 => (0..REQUESTS).prop_map(|r| EngineCommand::WithdrawRequest { request: request(r) }),
        1 => (arb_turn(), 0..3_u64).prop_map(|(turn, n)| EngineCommand::RecordUsage {
            turn,
            usage: Usage {
                input_tokens: n,
                cache_read_tokens: n / 2,
                cache_write_tokens: 0,
                output_tokens: n,
            },
        }),
        2 => (arb_turn(), prop_oneof![
                Just(TurnOutcome::Completed),
                Just(TurnOutcome::Interrupted),
                Just(TurnOutcome::Failed { message: "boom".to_owned() }),
            ])
            .prop_map(|(turn, outcome)| EngineCommand::ReportTurnEnded { turn, outcome }),
        3 => (arb_turn(), prop_oneof![
                Just(TurnCheckpoint::Captured { commit: "c0ffee".to_owned() }),
                Just(TurnCheckpoint::NotCaptured),
            ])
            .prop_map(|(turn, checkpoint)| EngineCommand::SettleTurn { turn, checkpoint }),
        1 => arb_turn().prop_map(|turn| EngineCommand::RecoverTurn { turn }),
    ]
}

fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        1 => prop_oneof![
            Just(create_project()),
            Just(ProjectCommand::Rename { title: "renamed".to_owned() }),
            Just(ProjectCommand::Remove),
        ].prop_map(Step::Project),
        16 => (0..THREADS, prop_oneof![
                2 => arb_client().prop_map(Cmd::Client),
                3 => arb_engine().prop_map(Cmd::Engine),
            ], prop::bool::weighted(0.2))
            .prop_map(|(thread, cmd, owes_effect)| Step::Thread { thread, cmd: Box::new(cmd), owes_effect }),
        1 => any::<usize>().prop_map(Step::CarryOutEffect),
        1 => any::<usize>().prop_map(Step::Retry),
    ]
}

fn arb_script() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(arb_step(), 0..250).prop_map(|steps| {
        let creates = (0..THREADS).map(|thread| Step::Thread {
            thread,
            cmd: Box::new(Cmd::Client(create_thread())),
            owes_effect: false,
        });
        std::iter::once(Step::Project(create_project()))
            .chain(creates)
            .chain(steps)
            .collect()
    })
}

fn decision<E>(
    decided: Result<Vec<E>, botd_domain::Rejection>,
    effects: Vec<botd_store::NewEffect>,
) -> Decision<E> {
    match decided {
        Ok(events) => Decision::Accept { events, effects },
        Err(rejection) => Decision::Reject(rejection),
    }
}

/// Carries out the pending effect at index `k` (mod the count), as the
/// engine would: a command with the effect's id on its target thread.
fn carry_out_effect(store: &mut Store, threads: &mut [ThreadStream], k: usize, at: Timestamp) {
    let pending = store.read(|r| r.pending_effects(None, 1000)).unwrap();
    if pending.is_empty() {
        return;
    }
    let e = &pending[k % pending.len()];
    let StreamId::Thread(target) = e.target else {
        unreachable!()
    };
    let t = threads.iter().position(|s| s.id() == target).unwrap();
    let batch = Batch {
        command: e.command,
        recorded_at: at,
        origin: botd_store::testing::origin(),
        steps: vec![],
        decision: Decision::Accept {
            events: vec![],
            effects: vec![],
        },
    };
    let state = std::mem::replace(&mut threads[t], ThreadStream::new(target));
    threads[t] = store.commit(state, batch).expect("carry out effect").state;
    let still = store.read(|r| r.pending_effects(None, 1000)).unwrap();
    assert!(
        still.iter().all(|p| p.command != e.command),
        "carried-out effect still pending"
    );
}

/// Commits a script through the store, deciding each command against the
/// state the previous commit returned, and checks every commit's outcome.
fn run(store: &mut Store, script: &[Step]) {
    let mut project = ProjectStream::new(PROJECT);
    let mut threads: Vec<ThreadStream> = (0..THREADS)
        .map(|t| ThreadStream::new(thread_id(t)))
        .collect();
    // The first outcome of each step's command and the stream it went to.
    let mut outcomes: Vec<Option<(Outcome, Option<usize>)>> = Vec::new();
    for (n, step) in script.iter().enumerate() {
        let id = CommandId::from_u128(0x1_0000 + n as u128);
        let at = Timestamp(i64::try_from(n).unwrap() * 1000);
        match step {
            Step::Project(cmd) => {
                let batch = Batch {
                    command: id,
                    recorded_at: at,
                    origin: botd_store::testing::origin(),
                    steps: vec![],
                    decision: decision(project.decide(cmd), vec![]),
                };
                let c = store.commit(project, batch).expect("commit");
                project = c.state;
                outcomes.push(Some((c.outcome, None)));
            }
            Step::Thread {
                thread,
                cmd,
                owes_effect,
            } => {
                let t = usize::from(*thread);
                let decided = match &**cmd {
                    Cmd::Client(c) => threads[t].decide(c),
                    Cmd::Engine(c) => threads[t].decide_engine(c),
                };
                let effects = if *owes_effect && decided.is_ok() {
                    let target = StreamId::Thread(thread_id((thread + 1) % THREADS));
                    vec![effect(CommandId::from_u128(0x2_0000 + n as u128), target)]
                } else {
                    vec![]
                };
                let batch = Batch {
                    command: id,
                    recorded_at: at,
                    origin: botd_store::testing::origin(),
                    steps: vec![],
                    decision: decision(decided, effects),
                };
                let state =
                    std::mem::replace(&mut threads[t], ThreadStream::new(thread_id(*thread)));
                let c = store.commit(state, batch).expect("commit");
                assert!(!c.duplicate);
                threads[t] = c.state;
                outcomes.push(Some((c.outcome, Some(t))));
            }
            Step::CarryOutEffect(k) => {
                outcomes.push(None);
                carry_out_effect(store, &mut threads, *k, at);
            }
            Step::Retry(k) => {
                outcomes.push(None);
                let Some(earlier) = (n > 0).then(|| k % n) else {
                    continue;
                };
                let Some((first, target)) = outcomes[earlier].clone() else {
                    continue;
                };
                let retried = CommandId::from_u128(0x1_0000 + earlier as u128);
                let before = support::high_water(store);
                // A retry goes to the stream the command went to.
                let (duplicate, outcome) = match target {
                    None => {
                        let c = store
                            .commit(project, support::batch(retried, at.0, Ok(vec![])))
                            .expect("retry");
                        project = c.state;
                        (c.duplicate, c.outcome)
                    }
                    Some(t) => {
                        let state =
                            std::mem::replace(&mut threads[t], ThreadStream::new(thread_id(0)));
                        let c = store
                            .commit(state, support::batch(retried, at.0, Ok(vec![])))
                            .expect("retry");
                        threads[t] = c.state;
                        (c.duplicate, c.outcome)
                    }
                };
                assert!(duplicate);
                assert_eq!(outcome, first);
                assert_eq!(support::high_water(store), before);
            }
        }
    }
    for state in &threads {
        assert_eq!(
            &store.read(|r| r.load::<ThreadStream>(state.id())).unwrap(),
            state,
            "reload differs"
        );
    }
}

/// `default` cases, or `PROPTEST_CASES` when set. `with_cases` alone would
/// ignore the variable, because it overrides what the default config read.
fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(64)))]

    #[test]
    fn rebuilt_read_models_equal_incremental_ones(script in arb_script()) {
        let db = TestDatabase::new();
        let mut store = Store::open(db.target(), botd_store::Durability::Normal).unwrap();
        run(&mut store, &script);
        drop(store);
        assert_log_intact(&db);
        let incremental = dump_read_models(&db);
        prop_assert!(incremental["rm_threads"].len() == usize::from(THREADS));
        assert_rebuild_equal(&db);
    }
}

#[test]
fn opening_with_stale_read_models_rebuilds_them() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let script: Vec<Step> = std::iter::once(Step::Project(create_project()))
        .chain((0..THREADS).map(|thread| Step::Thread {
            thread,
            cmd: Box::new(Cmd::Client(create_thread())),
            owes_effect: true,
        }))
        .collect();
    run(&mut store, &script);
    drop(store);
    let expected = dump_read_models(&db);

    db.session().execute(
        "DELETE FROM rm_threads; UPDATE meta SET value = '0' WHERE key = 'read_model_version';",
    );
    drop(open(&db));
    assert_eq!(dump_read_models(&db), expected);
}
