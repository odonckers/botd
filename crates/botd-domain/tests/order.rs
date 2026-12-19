//! Task order: a task comes after other tasks of its bot, starts or finishes
//! only once they are done, and the links never make a loop.

mod support;

use botd_domain::{
    BotCommand, BotEngineCommand, BotEvent, BotId, BotStream, FirstTurn, HandOffSpec, Hops,
    MAX_LINKS, OrderKind, PermissionMode, ProfileId, Rejection, TaskId, TaskLink, TaskPhase,
    TaskReport, ThreadId, ThreadOrigin, ThreadSpec, Timestamp, Tools,
};
use support::{PROJECT, item, message, model, turn};

const BOT: BotId = BotId::from_u128(0xb0);
const STANDING: ThreadId = ThreadId::from_u128(0xb1);

use OrderKind::{FinishAfter, StartAfter};

fn task(n: u128) -> TaskId {
    TaskId::from_u128(0x7000 + n)
}

fn spec() -> ThreadSpec {
    ThreadSpec {
        project: PROJECT,
        title: "chief".to_owned(),
        profile: ProfileId("claude".to_owned()),
        model: model("opus"),
        permission_mode: PermissionMode::Auto,
        tools: Tools::all(),
        origin: ThreadOrigin::Session,
        ..ThreadSpec::for_test()
    }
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

fn bot() -> BotStream {
    let mut bot = BotStream::new(BOT);
    run(
        &mut bot,
        &BotEngineCommand::Declare {
            name: "chief".parse().unwrap(),
            description: String::new(),
            standing: STANDING,
            spec: spec(),
        },
    )
    .unwrap();
    bot
}

fn link(n: u128, kind: OrderKind) -> TaskLink {
    TaskLink {
        task: task(n),
        kind,
    }
}

fn submit(bot: &mut BotStream, n: u128, after: &[TaskLink]) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::SubmitTask {
            task: task(n),
            title: format!("task {n}"),
            brief: format!("do {n}"),
            project: Some(PROJECT),
            after: after.to_vec(),
        },
    )
}

fn subtask(
    bot: &mut BotStream,
    n: u128,
    parent: u128,
    after: &[TaskLink],
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::CreateSubtask {
            task: task(n),
            parent: task(parent),
            title: format!("task {n}"),
            brief: format!("do {n}"),
            after: after.to_vec(),
        },
    )
}

fn order(
    bot: &mut BotStream,
    n: u128,
    after: u128,
    kind: OrderKind,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::OrderTask {
            task: task(n),
            after: task(after),
            kind,
        },
    )
}

fn unorder(bot: &mut BotStream, n: u128, after: u128) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::UnorderTask {
            task: task(n),
            after: task(after),
        },
    )
}

fn report(bot: &mut BotStream, n: u128, report: TaskReport) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::ReportTask {
            task: task(n),
            report,
        },
    )
}

fn done() -> TaskReport {
    TaskReport::Done {
        summary: "done".to_owned(),
    }
}

fn worker(bot: &mut BotStream, n: u128, thread: u8) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::StartWorker {
            task: task(n),
            thread: ThreadId::from_u128(0x9000 + u128::from(thread)),
            parent: STANDING,
            spec: ThreadSpec {
                title: "worker".to_owned(),
                ..spec()
            },
            first: FirstTurn {
                turn: turn(thread),
                item: item(thread),
                message: message("go"),
                hops: Hops::ZERO,
            },
        },
    )
}

fn waiting(bot: &BotStream, n: u128) -> Vec<TaskLink> {
    bot.bot().unwrap().waiting_on(task(n))
}

fn waits(rejection: &Result<Vec<BotEvent>, Rejection>, n: u128, on: &[u128]) {
    assert_eq!(
        *rejection,
        Err(Rejection::TaskWaiting {
            task: task(n),
            waiting_on: on.iter().map(|o| task(*o)).collect(),
        })
    );
}

fn loops(rejection: &Result<Vec<BotEvent>, Rejection>, n: u128, after: u128) {
    assert_eq!(
        *rejection,
        Err(Rejection::OrderLoop {
            task: task(n),
            after: task(after),
        })
    );
}

#[test]
fn a_task_that_starts_after_another_gets_no_worker_until_that_one_is_done() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[link(1, StartAfter)]).unwrap();
    assert_eq!(waiting(&bot, 2), vec![link(1, StartAfter)]);
    waits(&worker(&mut bot, 2, 1), 2, &[1]);
    waits(&report(&mut bot, 2, done()), 2, &[1]);

    report(&mut bot, 1, done()).unwrap();
    assert_eq!(waiting(&bot, 2), Vec::<TaskLink>::new());
    worker(&mut bot, 2, 1).unwrap();
    report(&mut bot, 2, done()).unwrap();
}

#[test]
fn a_task_that_finishes_after_another_is_worked_on_beside_it_and_lands_second() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[]).unwrap();
    order(&mut bot, 2, 1, FinishAfter).unwrap();
    worker(&mut bot, 1, 1).unwrap();
    worker(&mut bot, 2, 2).unwrap();
    waits(&report(&mut bot, 2, done()), 2, &[1]);
    // A status line and a failure still go through.
    report(
        &mut bot,
        2,
        TaskReport::Status {
            line: "ready, waits on 1".to_owned(),
        },
    )
    .unwrap();

    report(&mut bot, 1, done()).unwrap();
    report(&mut bot, 2, done()).unwrap();
}

#[test]
fn a_start_gate_covers_every_task_below_and_a_finish_gate_does_not() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[link(1, StartAfter)]).unwrap();
    subtask(&mut bot, 3, 2, &[]).unwrap();
    subtask(&mut bot, 4, 3, &[]).unwrap();
    assert_eq!(waiting(&bot, 4), vec![link(1, StartAfter)]);
    waits(&worker(&mut bot, 4, 1), 4, &[1]);

    submit(&mut bot, 5, &[link(1, FinishAfter)]).unwrap();
    subtask(&mut bot, 6, 5, &[]).unwrap();
    assert_eq!(waiting(&bot, 6), Vec::<TaskLink>::new());
    worker(&mut bot, 6, 2).unwrap();
    report(&mut bot, 6, done()).unwrap();
    waits(&report(&mut bot, 5, done()), 5, &[1]);
}

#[test]
fn a_waiting_task_hands_off_no_part_of_itself_until_it_may_start() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[link(1, StartAfter)]).unwrap();
    let hand = run(
        &mut bot,
        &BotEngineCommand::HandOffTask {
            handed: task(9),
            spec: HandOffSpec {
                to: BotId::from_u128(0xc0),
                task: Some(task(2)),
                title: "part".to_owned(),
                brief: "do part".to_owned(),
                chain: vec![],
                hops: Hops::ZERO,
            },
        },
    );
    waits(&hand, 2, &[1]);
}

#[test]
fn links_never_join_a_task_to_itself_or_up_or_down_its_tree() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    subtask(&mut bot, 2, 1, &[]).unwrap();
    loops(&order(&mut bot, 1, 1, StartAfter), 1, 1);
    loops(&order(&mut bot, 2, 1, FinishAfter), 2, 1);
    loops(&order(&mut bot, 1, 2, FinishAfter), 1, 2);
    loops(&subtask(&mut bot, 3, 2, &[link(1, StartAfter)]), 3, 1);
    loops(&submit(&mut bot, 4, &[link(4, StartAfter)]), 4, 4);
}

#[test]
fn links_never_close_a_loop() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[link(1, FinishAfter)]).unwrap();
    submit(&mut bot, 3, &[link(2, StartAfter)]).unwrap();
    loops(&order(&mut bot, 1, 3, FinishAfter), 1, 3);
    loops(&order(&mut bot, 1, 2, StartAfter), 1, 2);

    // Through the tree: a subtask of a task that waits to start cannot be
    // what that task waits on, at one remove.
    submit(&mut bot, 4, &[]).unwrap();
    subtask(&mut bot, 5, 4, &[]).unwrap();
    submit(&mut bot, 6, &[]).unwrap();
    order(&mut bot, 4, 6, StartAfter).unwrap();
    loops(&order(&mut bot, 6, 5, FinishAfter), 6, 5);
}

#[test]
fn a_task_that_failed_or_was_cancelled_cannot_be_waited_on() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[]).unwrap();
    let events = bot
        .decide_client(&BotCommand::CancelTask { task: task(1) })
        .unwrap();
    for event in &events {
        bot.apply(event, Timestamp(1)).unwrap();
    }
    assert_eq!(
        order(&mut bot, 2, 1, StartAfter),
        Err(Rejection::TaskNotOpen {
            task: task(1),
            phase: TaskPhase::Cancelled,
        })
    );
}

#[test]
fn a_link_to_a_done_task_holds_at_once_and_only_records_the_order() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    report(&mut bot, 1, done()).unwrap();
    submit(&mut bot, 2, &[link(1, StartAfter)]).unwrap();
    assert_eq!(waiting(&bot, 2), Vec::<TaskLink>::new());
    let found = bot.bot().unwrap().task(task(2)).unwrap();
    assert_eq!(found.after().collect::<Vec<_>>(), vec![link(1, StartAfter)]);
    assert_eq!(bot.bot().unwrap().before(task(1)), vec![task(2)]);
}

#[test]
fn ordering_settles_once() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[]).unwrap();
    assert_eq!(order(&mut bot, 2, 1, StartAfter).unwrap().len(), 1);
    assert_eq!(order(&mut bot, 2, 1, StartAfter).unwrap(), vec![]);
    assert_eq!(
        order(&mut bot, 2, 1, FinishAfter).unwrap(),
        vec![BotEvent::TaskOrdered {
            task: task(2),
            after: task(1),
            kind: FinishAfter,
        }]
    );
    assert_eq!(waiting(&bot, 2), vec![link(1, FinishAfter)]);
    assert_eq!(unorder(&mut bot, 2, 1).unwrap().len(), 1);
    assert_eq!(unorder(&mut bot, 2, 1).unwrap(), vec![]);
    assert_eq!(waiting(&bot, 2), Vec::<TaskLink>::new());
}

#[test]
fn the_client_command_adds_and_removes_a_link() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[]).unwrap();
    let add = BotCommand::OrderTask {
        task: task(2),
        after: task(1),
        kind: FinishAfter,
        remove: false,
    };
    for event in &bot.decide_client(&add).unwrap() {
        bot.apply(event, Timestamp(1)).unwrap();
    }
    assert_eq!(waiting(&bot, 2), vec![link(1, FinishAfter)]);
    let remove = BotCommand::OrderTask {
        task: task(2),
        after: task(1),
        kind: StartAfter,
        remove: true,
    };
    for event in &bot.decide_client(&remove).unwrap() {
        bot.apply(event, Timestamp(1)).unwrap();
    }
    assert_eq!(waiting(&bot, 2), Vec::<TaskLink>::new());
}

#[test]
fn a_task_comes_after_at_most_so_many_tasks() {
    let mut bot = bot();
    let many: Vec<TaskLink> = (1..=MAX_LINKS as u128)
        .map(|n| {
            submit(&mut bot, n, &[]).unwrap();
            link(n, StartAfter)
        })
        .collect();
    submit(&mut bot, 100, &many).unwrap();
    submit(&mut bot, 101, &[]).unwrap();
    assert_eq!(
        order(&mut bot, 100, 101, StartAfter),
        Err(Rejection::TooManyLinks {
            task: task(100),
            limit: MAX_LINKS,
        })
    );
}

#[test]
fn a_finished_task_cannot_be_ordered() {
    let mut bot = bot();
    submit(&mut bot, 1, &[]).unwrap();
    submit(&mut bot, 2, &[]).unwrap();
    report(&mut bot, 2, done()).unwrap();
    assert_eq!(
        order(&mut bot, 2, 1, StartAfter),
        Err(Rejection::TaskNotOpen {
            task: task(2),
            phase: TaskPhase::Done,
        })
    );
}
