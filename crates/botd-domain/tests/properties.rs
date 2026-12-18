//! Property tests of the thread stream's `decide` and `apply`.
//!
//! Each case drives one thread with a random mix of client and engine
//! commands over small id pools, so ids collide and most paths are reached.

mod support;

use std::collections::BTreeMap;

use botd_domain::{
    ApplyOutcome, ClosedStatus, CommandId, EVENT_SCHEMA_VERSION, EngineCommand, Event,
    HarnessContent, Hops, ItemContent, ItemOutcome, ItemResult, NativeThreadRef, PermissionMode,
    Priming, ProfileId, ReadModel, RecordedEvent, RequestResolution, Sequence, StreamVersion,
    Thread, ThreadCommand, ThreadEvent, ThreadStream, Timestamp, TurnCheckpoint, TurnId,
    TurnOutcome, TurnPhase, Usage,
};
use proptest::prelude::*;
use serde_json::json;
use support::{
    Cmd, PROJECT, THREAD, answer_main, apply, approval, at, choose, create, decide, item, message,
    model, question, request, send, turn,
};

const TURNS: u8 = 3;
const ITEMS: u8 = 6;
const REQUESTS: u8 = 2;

fn arb_turn() -> impl Strategy<Value = TurnId> {
    (0..TURNS).prop_map(turn)
}

fn arb_content() -> impl Strategy<Value = HarnessContent> {
    prop_oneof![
        Just(HarnessContent::AssistantMessage {
            text: "a".to_owned()
        }),
        Just(HarnessContent::AssistantMessage {
            text: "b".to_owned()
        }),
        Just(HarnessContent::Reasoning {
            text: "r".to_owned()
        }),
        Just(HarnessContent::Command {
            command: "ls".to_owned(),
        }),
        Just(HarnessContent::Command {
            command: "ls -a".to_owned(),
        }),
        Just(HarnessContent::Tool {
            name: "grep".to_owned(),
            input: json!({"pattern": "x"}),
        }),
    ]
}

/// In progress, or ended in any way, fit for the item or not.
fn arb_record_outcome() -> impl Strategy<Value = Option<ItemOutcome>> {
    prop_oneof![
        1 => Just(None),
        2 => arb_item_outcome().prop_map(Some),
    ]
}

fn arb_item_outcome() -> impl Strategy<Value = ItemOutcome> {
    (arb_closed(), arb_result()).prop_map(|(status, result)| ItemOutcome { status, result })
}

fn arb_closed() -> impl Strategy<Value = ClosedStatus> {
    prop_oneof![
        Just(ClosedStatus::Completed),
        Just(ClosedStatus::Failed),
        Just(ClosedStatus::Interrupted),
    ]
}

/// Results of every kind, so some fit the item they close and some do not.
fn arb_result() -> impl Strategy<Value = Option<ItemResult>> {
    prop_oneof![
        Just(None),
        Just(Some(ItemResult::Command {
            output: "x".to_owned(),
            exit_code: Some(0)
        })),
        Just(Some(ItemResult::Command {
            output: "y".to_owned(),
            exit_code: None
        })),
        Just(Some(ItemResult::Tool {
            output: json!(1),
            is_error: false
        })),
        Just(Some(ItemResult::Tool {
            output: json!("denied"),
            is_error: true
        })),
    ]
}

fn arb_outcome() -> impl Strategy<Value = TurnOutcome> {
    prop_oneof![
        Just(TurnOutcome::Completed),
        Just(TurnOutcome::Interrupted),
        Just(TurnOutcome::Failed {
            message: "boom".to_owned()
        }),
    ]
}

fn arb_checkpoint() -> impl Strategy<Value = TurnCheckpoint> {
    prop_oneof![
        Just(TurnCheckpoint::Captured {
            commit: "c0ffee".to_owned()
        }),
        Just(TurnCheckpoint::Failed {
            reason: "timeout".to_owned()
        }),
        Just(TurnCheckpoint::NotCaptured),
    ]
}

fn arb_client() -> impl Strategy<Value = ThreadCommand> {
    prop_oneof![
        1 => Just(create()),
        1 => prop_oneof![Just("a"), Just("b")]
            .prop_map(|t| ThreadCommand::Rename { title: t.to_owned() }),
        1 => any::<bool>().prop_map(|archived| ThreadCommand::SetArchived { archived }),
        1 => prop_oneof![Just(PermissionMode::Auto), Just(PermissionMode::FullAccess)]
            .prop_map(|mode| ThreadCommand::SetPermissionMode { mode }),
        1 => prop_oneof![Just("opus"), Just("sonnet")]
            .prop_map(|m| ThreadCommand::SetModel { model: model(m) }),
        4 => (0..TURNS, 0..ITEMS).prop_map(|(t, i)| send(t, i)),
        2 => arb_turn().prop_map(|turn| ThreadCommand::Interrupt { turn }),
        2 => arb_turn().prop_map(|turn| ThreadCommand::CancelQueuedTurn { turn }),
        3 => (0..REQUESTS, prop_oneof![
                Just(choose("allow")),
                Just(choose("deny")),
                Just(choose("nope")),
                Just(answer_main()),
            ])
            .prop_map(|(r, answer)| ThreadCommand::AnswerRequest { request: request(r), answer }),
    ]
}

fn arb_engine() -> impl Strategy<Value = EngineCommand> {
    prop_oneof![
        4 => arb_turn().prop_map(|turn| EngineCommand::StartTurn { turn }),
        4 => arb_turn().prop_map(|turn| EngineCommand::ConfirmTurnStarted { turn }),
        4 => (arb_turn(), 0..ITEMS, arb_content(), arb_record_outcome()).prop_map(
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
        6 => (arb_turn(), 0..REQUESTS, prop_oneof![Just(approval()), Just(question())]).prop_map(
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
        2 => (arb_turn(), arb_outcome())
            .prop_map(|(turn, outcome)| EngineCommand::ReportTurnEnded { turn, outcome }),
        3 => (arb_turn(), arb_checkpoint())
            .prop_map(|(turn, checkpoint)| EngineCommand::SettleTurn { turn, checkpoint }),
        1 => arb_turn().prop_map(|turn| EngineCommand::RecoverTurn { turn }),
        1 => arb_turn().prop_map(|turn| EngineCommand::ReportPromptDropped { turn }),
        1 => arb_turn().prop_map(|turn| EngineCommand::RecordPriming {
            turn,
            priming: Priming {
                decision_id: "d".to_owned(),
                refs: vec![],
            },
        }),
        1 => Just(EngineCommand::ArchiveReplaced),
        1 => (0..2_u8, 0..2_u8).prop_map(|(p, n)| EngineCommand::BindNativeThread {
            profile: ProfileId(format!("profile-{p}")),
            native: NativeThreadRef(format!("native-{n}")),
        }),
    ]
}

fn arb_cmd() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        2 => arb_client().prop_map(Cmd::Client),
        3 => arb_engine().prop_map(Cmd::Engine),
    ]
}

/// Any thread event over small id pools, fit or not, for driving `apply`
/// without `decide`.
fn arb_event() -> impl Strategy<Value = ThreadEvent> {
    let i = || (0..ITEMS).prop_map(item);
    let r = || (0..REQUESTS).prop_map(request);
    let resolution = prop_oneof![
        Just(RequestResolution::Withdrawn),
        Just(RequestResolution::Expired),
    ];
    prop_oneof![
        (arb_turn(), i()).prop_map(|(turn, item)| ThreadEvent::TurnQueued {
            turn,
            item,
            message: message("m"),
            carries: None,
            hops: Hops::ZERO,
        }),
        arb_turn().prop_map(|turn| ThreadEvent::TurnStarting {
            turn,
            profile: ProfileId("claude".to_owned()),
            model: model("opus"),
            permission_mode: PermissionMode::Auto,
        }),
        arb_turn().prop_map(|turn| ThreadEvent::TurnCancelled { turn }),
        arb_turn().prop_map(|turn| ThreadEvent::TurnPrimed {
            turn,
            priming: Priming {
                decision_id: "d".to_owned(),
                refs: vec!["0193a1b2".to_owned()],
            },
        }),
        arb_turn().prop_map(|turn| ThreadEvent::TurnRunning { turn }),
        arb_turn().prop_map(|turn| ThreadEvent::InterruptRequested { turn }),
        (arb_turn(), i(), arb_content(), arb_record_outcome()).prop_map(
            |(turn, item, content, outcome)| ThreadEvent::ItemRecorded {
                turn,
                item,
                content,
                outcome,
            }
        ),
        (arb_turn(), i(), arb_item_outcome()).prop_map(|(turn, item, outcome)| {
            ThreadEvent::ItemClosed {
                turn,
                item,
                outcome,
            }
        }),
        (arb_turn(), r()).prop_map(|(turn, request)| ThreadEvent::RequestOpened {
            turn,
            request,
            details: approval(),
        }),
        (arb_turn(), r(), resolution).prop_map(|(turn, request, resolution)| {
            ThreadEvent::RequestResolved {
                turn,
                request,
                resolution,
            }
        }),
        arb_turn().prop_map(|turn| ThreadEvent::UsageRecorded {
            turn,
            usage: Usage::default(),
        }),
        (arb_turn(), arb_outcome())
            .prop_map(|(turn, outcome)| ThreadEvent::TurnFinishing { turn, outcome }),
        (arb_turn(), arb_checkpoint())
            .prop_map(|(turn, checkpoint)| ThreadEvent::TurnSettled { turn, checkpoint }),
    ]
}

fn arb_script() -> impl Strategy<Value = Vec<Cmd>> {
    prop::collection::vec(arb_cmd(), 0..200)
        .prop_map(|cmds| std::iter::once(Cmd::Client(create())).chain(cmds).collect())
}

/// The edges of `state.engine::thread_run`, copied from `.ael/core/core.k`.
const SPEC_EDGES: &[(TurnPhase, TurnPhase)] = &[
    (TurnPhase::Queued, TurnPhase::Starting),
    (TurnPhase::Queued, TurnPhase::Cancelled),
    (TurnPhase::Starting, TurnPhase::Running),
    (TurnPhase::Running, TurnPhase::WaitingOnUser),
    (TurnPhase::WaitingOnUser, TurnPhase::Running),
    (TurnPhase::Running, TurnPhase::Finishing),
    (TurnPhase::WaitingOnUser, TurnPhase::Finishing),
    (TurnPhase::Starting, TurnPhase::Finishing),
    (TurnPhase::Finishing, TurnPhase::Completed),
    (TurnPhase::Finishing, TurnPhase::Interrupted),
    (TurnPhase::Finishing, TurnPhase::Failed),
];

fn phases(stream: &ThreadStream) -> BTreeMap<TurnId, TurnPhase> {
    stream
        .thread()
        .map(|t| {
            t.turns()
                .iter()
                .map(|turn| (turn.id(), turn.phase()))
                .collect()
        })
        .unwrap_or_default()
}

/// Every phase change an event causes is a spec edge, and a new turn starts queued.
fn assert_spec_edges(before: &BTreeMap<TurnId, TurnPhase>, after: &BTreeMap<TurnId, TurnPhase>) {
    for (id, now) in after {
        match before.get(id) {
            None => assert_eq!(*now, TurnPhase::Queued, "turn {id} appeared as {now:?}"),
            Some(was) if was == now => {}
            Some(was) => assert!(
                SPEC_EDGES.contains(&(*was, *now)),
                "turn {id} moved {was:?} -> {now:?}, which is not a spec edge"
            ),
        }
    }
    assert!(
        before.keys().all(|id| after.contains_key(id)),
        "a turn vanished"
    );
}

/// What must hold after every committed batch.
fn assert_invariants(thread: &Thread) {
    let turns = thread.turns();
    let in_flight = turns.iter().filter(|t| t.phase().is_in_flight()).count();
    assert!(in_flight <= 1, "{in_flight} turns in flight");

    for (n, t) in turns.iter().enumerate() {
        assert_eq!(t.ordinal() as usize, n + 1, "ordinals are 1..n");
        let prompt = thread.item(t.prompt()).expect("prompt item exists");
        assert!(matches!(prompt.content(), ItemContent::UserMessage(_)));

        let open_requests = thread
            .requests()
            .iter()
            .any(|r| r.turn() == t.id() && r.is_open());
        assert_eq!(
            t.phase() == TurnPhase::WaitingOnUser,
            open_requests,
            "turn {} is {:?}; open requests: {open_requests}",
            t.id(),
            t.phase()
        );
        if t.phase().is_settled() {
            assert!(
                thread
                    .items()
                    .iter()
                    .all(|i| i.turn() != t.id() || !i.status().is_open()),
                "settled turn {} has an open item",
                t.id()
            );
            assert!(t.checkpoint().is_some() && t.outcome().is_some());
        }
        if t.phase() == TurnPhase::Cancelled {
            assert!(
                t.settings().is_none() && t.outcome().is_none() && t.checkpoint().is_none(),
                "cancelled turn {} started",
                t.id()
            );
            assert!(
                thread
                    .items()
                    .iter()
                    .all(|i| i.turn() != t.id() || i.id() == t.prompt()),
                "cancelled turn {} has harness items",
                t.id()
            );
        }
    }

    let first_queued = turns.iter().position(|t| t.phase() == TurnPhase::Queued);
    if let Some(q) = first_queued {
        assert!(
            turns[q..]
                .iter()
                .all(|t| matches!(t.phase(), TurnPhase::Queued | TurnPhase::Cancelled)),
            "turns start in queue order"
        );
    }
    // A cancelled turn never blocks the queue: the next turn to start is the
    // oldest one still queued.
    assert_eq!(
        thread.next_queued_turn().map(botd_domain::Turn::id),
        first_queued.map(|q| turns[q].id()),
        "next queued turn"
    );

    for i in thread.items() {
        assert!(thread.turn(i.turn()).is_some(), "item of a missing turn");
    }
    for r in thread.requests() {
        assert!(thread.turn(r.turn()).is_some(), "request of a missing turn");
    }
}

/// Every turn, item and request a batch added or changed is reported as
/// changed after the version the batch was decided against, and nothing else.
fn assert_changes_reported(before: &Thread, after: &Thread, version: StreamVersion) {
    fn differs<T: PartialEq>(old: &[T], new: &[T]) -> Vec<usize> {
        (0..new.len())
            .filter(|&n| old.get(n) != Some(&new[n]))
            .collect()
    }
    let turns: Vec<usize> = after
        .turns_changed_after(version)
        .map(|t| t.ordinal() as usize - 1)
        .collect();
    assert_eq!(
        turns,
        differs(before.turns(), after.turns()),
        "changed turns"
    );
    let items: Vec<usize> = after.items_changed_after(version).map(|(n, _)| n).collect();
    assert_eq!(
        items,
        differs(before.items(), after.items()),
        "changed items"
    );
    let requests: Vec<usize> = after
        .requests_changed_after(version)
        .map(|(n, _)| n)
        .collect();
    assert_eq!(
        requests,
        differs(before.requests(), after.requests()),
        "changed requests"
    );
}

/// Runs a script, checking that every decided event fits the state it was
/// decided against, per-event edges, per-batch invariants, and that an
/// accepted command dispatched again right away decides to nothing. Returns
/// every committed batch.
fn run(script: &[Cmd]) -> (ThreadStream, Vec<Vec<ThreadEvent>>) {
    let mut stream = ThreadStream::new(THREAD);
    let mut batches = Vec::new();
    for cmd in script {
        let Ok(events) = decide(&stream, cmd) else {
            continue;
        };
        let (version, previous) = (stream.version(), stream.thread().cloned());
        for event in &events {
            let before = phases(&stream);
            apply(&mut stream, event);
            assert_spec_edges(&before, &phases(&stream));
        }
        let thread = stream.thread().expect("created first");
        assert_invariants(thread);
        if let Some(previous) = &previous {
            assert_changes_reported(previous, thread, version);
        }
        assert_eq!(
            decide(&stream, cmd),
            Ok(vec![]),
            "{cmd:?} again after it was applied"
        );
        if !events.is_empty() {
            batches.push(events);
        }
    }
    (stream, batches)
}

fn replay<'a>(events: impl IntoIterator<Item = &'a ThreadEvent>) -> ThreadStream {
    let mut stream = ThreadStream::new(THREAD);
    for event in events {
        apply(&mut stream, event);
    }
    stream
}

/// Every command shape that names `t`, for probing a settled turn.
fn commands_naming(t: TurnId) -> Vec<Cmd> {
    let mut cmds = vec![
        Cmd::Client(ThreadCommand::Interrupt { turn: t }),
        Cmd::Client(ThreadCommand::CancelQueuedTurn { turn: t }),
        Cmd::Engine(EngineCommand::StartTurn { turn: t }),
        Cmd::Engine(EngineCommand::ConfirmTurnStarted { turn: t }),
        Cmd::Engine(EngineCommand::RecordPriming {
            turn: t,
            priming: Priming {
                decision_id: "d".to_owned(),
                refs: vec![],
            },
        }),
        Cmd::Engine(EngineCommand::RecordUsage {
            turn: t,
            usage: Usage {
                input_tokens: 99,
                output_tokens: 99,
                ..Usage::default()
            },
        }),
        Cmd::Engine(EngineCommand::RecoverTurn { turn: t }),
        Cmd::Engine(EngineCommand::ReportPromptDropped { turn: t }),
    ];
    for i in 0..ITEMS {
        cmds.push(Cmd::Engine(EngineCommand::RecordItem {
            turn: t,
            item: item(i),
            content: HarnessContent::AssistantMessage {
                text: "late".to_owned(),
            },
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        }));
        cmds.push(Cmd::Engine(EngineCommand::CloseItem {
            turn: t,
            item: item(i),
            outcome: ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            },
        }));
    }
    for r in 0..REQUESTS {
        cmds.push(Cmd::Engine(EngineCommand::OpenRequest {
            turn: t,
            request: request(r),
            details: approval(),
        }));
    }
    for outcome in [TurnOutcome::Completed, TurnOutcome::Interrupted] {
        cmds.push(Cmd::Engine(EngineCommand::ReportTurnEnded {
            turn: t,
            outcome,
        }));
    }
    cmds.push(Cmd::Engine(EngineCommand::SettleTurn {
        turn: t,
        checkpoint: TurnCheckpoint::NotCaptured,
    }));
    cmds
}

/// The parts of a thread that belong to one turn.
fn turn_view(thread: &Thread, t: TurnId) -> String {
    format!(
        "{:?} {:?} {:?}",
        thread.turn(t),
        thread
            .items()
            .iter()
            .filter(|i| i.turn() == t)
            .collect::<Vec<_>>(),
        thread
            .requests()
            .iter()
            .filter(|r| r.turn() == t)
            .collect::<Vec<_>>(),
    )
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
    #![proptest_config(ProptestConfig::with_cases(cases(512)))]

    /// `apply` over anything `decide` produces never panics, moves turns only
    /// along spec edges and keeps the invariants; a repeated command decides
    /// to nothing.
    #[test]
    fn decided_events_keep_the_lifecycle_and_invariants(script in arb_script()) {
        run(&script);
    }

    /// Replaying the same events, directly or after a store round trip, yields the same state.
    #[test]
    fn replay_is_deterministic(script in arb_script()) {
        let (stream, batches) = run(&script);
        let events: Vec<&ThreadEvent> = batches.iter().flatten().collect();
        prop_assert_eq!(&replay(events.iter().copied()), &stream);

        let decoded: Vec<ThreadEvent> = events
            .iter()
            .map(|e| {
                let event = Event::Thread { thread: THREAD, event: (*e).clone() };
                let payload = event.encode().unwrap();
                match Event::decode(event.stream(), EVENT_SCHEMA_VERSION, payload).unwrap() {
                    Event::Thread { event, .. } => event,
                    Event::Project { .. } | Event::Bot { .. } => unreachable!(),
                }
            })
            .collect();
        prop_assert_eq!(&replay(&decoded), &stream);
    }

    /// A rebuild folds every decided event without ignoring any, ends equal to
    /// the writer's state, and changes nothing when an overlapping range comes again.
    #[test]
    fn the_read_model_matches_the_writer(script in arb_script()) {
        let (stream, batches) = run(&script);
        let recorded: Vec<RecordedEvent> = batches
            .iter()
            .enumerate()
            .flat_map(|(b, batch)| batch.iter().map(move |e| (b, e)))
            .enumerate()
            .map(|(n, (b, e))| RecordedEvent {
                sequence: Sequence(n as u64 + 1),
                version: StreamVersion(n as u64 + 1),
                command: CommandId::from_u128(b as u128),
                recorded_at: at(StreamVersion(n as u64 + 1)),
                origin: None,
                event: Event::Thread { thread: THREAD, event: e.clone() },
            })
            .collect();
        let mut model = ReadModel::default();
        for r in &recorded {
            prop_assert_eq!(model.apply(r), ApplyOutcome::Applied);
        }
        let half = recorded.len() / 2;
        for r in &recorded[half..] {
            prop_assert_eq!(model.apply(r), ApplyOutcome::AlreadyApplied);
        }
        prop_assert_eq!(model.thread(THREAD), stream.thread());
    }

    /// Every started turn reaches exactly one terminal phase once the engine
    /// recovers or drives it, a cancelled turn stays cancelled while the
    /// turns behind it start, and nothing changes a terminal turn afterwards.
    #[test]
    fn every_turn_settles_once_and_stays_settled(script in arb_script()) {
        let (mut stream, _) = run(&script);
        let settle_all = |stream: &mut ThreadStream| {
            loop {
                let thread = stream.thread().unwrap();
                let next = if let Some(t) = thread.in_flight_turn() {
                    vec![Cmd::Engine(EngineCommand::RecoverTurn { turn: t.id() })]
                } else if let Some(t) = thread.next_queued_turn() {
                    let id = t.id();
                    vec![
                        Cmd::Engine(EngineCommand::StartTurn { turn: id }),
                        Cmd::Engine(EngineCommand::ConfirmTurnStarted { turn: id }),
                        Cmd::Engine(EngineCommand::ReportTurnEnded { turn: id, outcome: TurnOutcome::Completed }),
                        Cmd::Engine(EngineCommand::SettleTurn { turn: id, checkpoint: TurnCheckpoint::NotCaptured }),
                    ]
                } else {
                    break;
                };
                for cmd in &next {
                    for event in decide(stream, cmd).unwrap() {
                        let before = phases(stream);
                        apply(stream, &event);
                        assert_spec_edges(&before, &phases(stream));
                    }
                }
            }
        };
        settle_all(&mut stream);

        let thread = stream.thread().unwrap().clone();
        for t in thread.turns() {
            prop_assert!(t.phase().is_terminal(), "turn {} is {:?}", t.id(), t.phase());
            for cmd in commands_naming(t.id()) {
                if let Ok(events) = decide(&stream, &cmd) {
                    let mut probe = stream.clone();
                    for e in &events {
                        apply(&mut probe, e);
                    }
                    prop_assert_eq!(
                        turn_view(probe.thread().unwrap(), t.id()),
                        turn_view(&thread, t.id()),
                        "{:?} changed settled turn {}", cmd, t.id()
                    );
                }
            }
        }
    }

    /// Any sequence of events, fit or not, keeps the indexes and open lists
    /// consistent; an ignored event changes nothing; and a turn waits on
    /// the user exactly while it has an open request.
    #[test]
    fn arbitrary_events_keep_the_state_consistent(
        events in prop::collection::vec(arb_event(), 0..150)
    ) {
        let mut stream = ThreadStream::new(THREAD);
        let created = ThreadEvent::ThreadCreated {
            spec: botd_domain::ThreadSpec {
                project: PROJECT,
                title: "t".to_owned(),
                profile: ProfileId("claude".to_owned()),
                model: model("opus"),
                permission_mode: PermissionMode::Auto,
                tools: botd_domain::Tools::all(),
                origin: botd_domain::ThreadOrigin::Session,
                ..botd_domain::ThreadSpec::for_test()
            },
            role: botd_domain::ThreadRole::Session,
        };
        stream.apply(&created, Timestamp(0)).unwrap();
        for event in &events {
            let before = stream.thread().unwrap().clone();
            let applied = stream.apply(event, Timestamp(1));
            stream.assert_consistent();
            let thread = stream.thread().unwrap();
            if let Err(ignored) = applied {
                prop_assert_eq!(&before, thread, "ignored {:?} ({}) changed the state", event, ignored);
            }
            for t in thread.turns() {
                if t.phase() == TurnPhase::WaitingOnUser || t.phase() == TurnPhase::Running {
                    let open = thread.requests().iter().any(|r| r.turn() == t.id() && r.is_open());
                    prop_assert_eq!(t.phase() == TurnPhase::WaitingOnUser, open);
                }
            }
        }
    }

    /// `apply` is total: events out of order or missing never panic it.
    #[test]
    fn apply_never_panics_on_reordered_events(script in arb_script(), seed in any::<u64>()) {
        let (_, batches) = run(&script);
        let mut events: Vec<ThreadEvent> = batches.into_iter().flatten().collect();
        let mut state = seed | 1;
        for i in (1..events.len()).rev() {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let j = usize::try_from(state >> 33).unwrap() % (i + 1);
            events.swap(i, j);
        }
        let keep = usize::try_from(seed % 7).unwrap();
        let mut stream = ThreadStream::new(THREAD);
        for (n, event) in events.iter().enumerate() {
            if n % 7 != keep {
                let _ = stream.apply(event, Timestamp(0));
                stream.assert_consistent();
            }
        }
    }
}
