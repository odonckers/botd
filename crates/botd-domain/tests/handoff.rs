//! A task handed from one bot to another is two facts, one on each bot's
//! stream: the delegator keeps its own task open until the outcome returns,
//! and the receiver knows where its task came from.

mod support;

use botd_domain::{
    BotEngineCommand, BotEvent, BotId, BotStream, HandOffSpec, HandedFrom, Hops, PermissionMode,
    ProfileId, Rejection, TaskId, TaskPhase, TaskReport, ThreadId, ThreadOrigin, ThreadSpec,
    Timestamp, Tools,
};
use support::{PROJECT, model};

const ALICE: BotId = BotId::from_u128(0xa1);
const BOB: BotId = BotId::from_u128(0xb0);
const CAROL: BotId = BotId::from_u128(0xc0);

fn task(n: u128) -> TaskId {
    TaskId::from_u128(0x7000 + n)
}

fn run(stream: &mut BotStream, command: &BotEngineCommand) -> Result<Vec<BotEvent>, Rejection> {
    let events = stream.decide(command)?;
    for event in &events {
        stream
            .apply(event, Timestamp(1))
            .expect("a decided event fits");
    }
    Ok(events)
}

/// A bot with a standing thread.
fn bot(id: BotId, name: &str) -> BotStream {
    let standing = ThreadId::from_u128(id.as_uuid().as_u128() + 1);
    let mut stream = BotStream::new(id);
    run(
        &mut stream,
        &BotEngineCommand::Declare {
            name: name.parse().unwrap(),
            description: String::new(),
            standing,
            spec: ThreadSpec {
                project: PROJECT,
                title: name.to_owned(),
                profile: ProfileId("claude".to_owned()),
                model: model("opus"),
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ..ThreadSpec::for_test()
            },
        },
    )
    .unwrap();
    stream
}

/// A task of the bot's own that is working.
fn working(stream: &mut BotStream, n: u128) {
    run(
        stream,
        &BotEngineCommand::SubmitTask {
            after: Vec::new(),
            task: task(n),
            title: format!("task {n}"),
            brief: format!("do {n}"),
            project: Some(PROJECT),
        },
    )
    .unwrap();
    run(stream, &BotEngineCommand::StartTask { task: task(n) }).unwrap();
}

fn hand_off(
    stream: &mut BotStream,
    handed: u128,
    under: Option<u128>,
    brief: &str,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        stream,
        &BotEngineCommand::HandOffTask {
            handed: task(handed),
            spec: HandOffSpec {
                to: BOB,
                task: under.map(task),
                title: "port the lexer".to_owned(),
                brief: brief.to_owned(),
                hops: Hops::new(1),
                chain: vec![ALICE],
            },
        },
    )
}

fn done(stream: &mut BotStream, n: u128) -> Result<Vec<BotEvent>, Rejection> {
    run(
        stream,
        &BotEngineCommand::ReportTask {
            task: task(n),
            report: TaskReport::Done {
                summary: "done".to_owned(),
            },
        },
    )
}

fn receive(stream: &mut BotStream, n: u128, brief: &str) -> Result<Vec<BotEvent>, Rejection> {
    run(
        stream,
        &BotEngineCommand::ReceiveTask {
            task: task(n),
            handed_from: HandedFrom {
                bot: ALICE,
                chain: vec![CAROL],
            },
            title: "port the lexer".to_owned(),
            brief: brief.to_owned(),
            hops: Hops::new(1),
        },
    )
}

#[test]
fn a_task_is_handed_off_once_and_the_same_hand_off_again_changes_nothing() {
    let mut alice = bot(ALICE, "alice");
    let events = hand_off(&mut alice, 9, None, "Port it.").unwrap();
    assert!(matches!(
        events.as_slice(),
        [BotEvent::TaskHandedOff { .. }]
    ));
    assert_eq!(alice.bot().unwrap().open_handed().count(), 1);
    assert_eq!(hand_off(&mut alice, 9, None, "Port it."), Ok(vec![]));
    assert_eq!(
        hand_off(&mut alice, 9, None, "Port something else."),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn a_hand_off_under_a_task_needs_the_task_to_be_open() {
    let mut alice = bot(ALICE, "alice");
    assert_eq!(
        hand_off(&mut alice, 9, Some(1), "Port it."),
        Err(Rejection::NoSuchTask { task: task(1) })
    );
}

#[test]
fn a_task_waits_for_what_it_handed_off_before_it_is_done() {
    let mut alice = bot(ALICE, "alice");
    working(&mut alice, 1);
    hand_off(&mut alice, 9, Some(1), "Port it.").unwrap();
    assert_eq!(
        done(&mut alice, 1),
        Err(Rejection::HandedOffOpen {
            task: task(1),
            open: vec![task(9)]
        })
    );

    let events = run(
        &mut alice,
        &BotEngineCommand::EndHandedOff {
            handed: task(9),
            outcome: "done: ported".to_owned(),
        },
    )
    .unwrap();
    assert!(matches!(
        events.as_slice(),
        [BotEvent::HandedOffEnded { .. }]
    ));
    // The outcome is read once, and the task may end now.
    let again = BotEngineCommand::EndHandedOff {
        handed: task(9),
        outcome: "done: ported".to_owned(),
    };
    assert_eq!(run(&mut alice, &again), Ok(vec![]));
    done(&mut alice, 1).unwrap();
    assert_eq!(
        alice.bot().unwrap().task(task(1)).unwrap().phase(),
        TaskPhase::Done
    );
}

#[test]
fn an_outcome_for_a_task_that_was_never_handed_off_is_refused() {
    let mut alice = bot(ALICE, "alice");
    let end = BotEngineCommand::EndHandedOff {
        handed: task(9),
        outcome: "done".to_owned(),
    };
    assert_eq!(
        run(&mut alice, &end),
        Err(Rejection::NoSuchTask { task: task(9) })
    );
}

#[test]
fn a_received_task_knows_where_it_came_from_and_is_received_once() {
    let mut bob = bot(BOB, "bob");
    let events = receive(&mut bob, 5, "Port it.").unwrap();
    assert!(matches!(events.as_slice(), [BotEvent::TaskReceived { .. }]));
    let found = bob.bot().unwrap().task(task(5)).unwrap();
    assert_eq!(found.phase(), TaskPhase::Queued);
    assert_eq!(found.handed_from().map(|o| o.bot), Some(ALICE));
    assert_eq!(found.hops(), Hops::new(1));
    assert_eq!(receive(&mut bob, 5, "Port it."), Ok(vec![]));
    assert_eq!(
        receive(&mut bob, 5, "Port something else."),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn a_bot_never_hands_back_to_a_bot_its_open_task_came_through() {
    let mut bob = bot(BOB, "bob");
    assert_eq!(bob.bot().unwrap().chain_of_open_tasks(), []);
    receive(&mut bob, 5, "Port it.").unwrap();
    run(&mut bob, &BotEngineCommand::StartTask { task: task(5) }).unwrap();
    let chain = bob.bot().unwrap().chain_of_open_tasks();
    assert_eq!(chain, [ALICE, CAROL]);
    // Once the task ends, bob is free to hand to them again.
    done(&mut bob, 5).unwrap();
    assert_eq!(bob.bot().unwrap().chain_of_open_tasks(), []);
}

#[test]
fn a_bot_that_was_removed_takes_no_task_and_hands_none_on() {
    let mut bob = bot(BOB, "bob");
    run(&mut bob, &BotEngineCommand::Remove).unwrap();
    assert_eq!(receive(&mut bob, 7, "Port it."), Err(Rejection::Removed));
    assert_eq!(
        hand_off(&mut bob, 8, None, "Port it."),
        Err(Rejection::Removed)
    );
    // Nothing of either is on its stream, so nothing waits for an outcome.
    assert!(bob.bot().unwrap().task(task(7)).is_none());
    assert!(bob.bot().unwrap().handed().is_empty());
}
