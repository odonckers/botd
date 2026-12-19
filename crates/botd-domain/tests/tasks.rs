//! A bot's tasks keep to their phases, and a thread's inbox hands its items
//! over one turn at a time and in order.

mod support;

use botd_domain::{
    BotCommand, BotEngineCommand, BotEvent, BotId, BotStream, EngineCommand, FirstTurn, Hops,
    InboxId, InboxSource, InboxState, LINE_LIMIT, MAX_WORKER_DEPTH, MAX_WORKERS, PermissionMode,
    ProfileId, Rejection, ReportKind, TEXT_LIMIT, TITLE_LIMIT, TaskId, TaskOutcome, TaskPhase,
    TaskReport, TextField, ThreadId, ThreadOrigin, ThreadRole, ThreadSpec, ThreadStream, Timestamp,
    Tools, TurnPhase, title_of,
};
use support::{PROJECT, engine, item, message, model, turn};

const BOT: BotId = BotId::from_u128(0xb0);
const STANDING: ThreadId = ThreadId::from_u128(0xb1);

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
    apply_all(stream, &events);
    Ok(events)
}

fn apply_all(stream: &mut BotStream, events: &[BotEvent]) {
    for event in events {
        stream
            .apply(event, Timestamp(1))
            .expect("a decided event fits");
    }
}

fn cancel(stream: &mut BotStream, n: u128) -> Result<Vec<BotEvent>, Rejection> {
    let events = stream.decide_client(&BotCommand::CancelTask { task: task(n) })?;
    apply_all(stream, &events);
    Ok(events)
}

/// A bot with its standing thread.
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

fn submit(bot: &mut BotStream, n: u128) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::SubmitTask {
            after: Vec::new(),
            task: task(n),
            title: format!("task {n}"),
            brief: format!("do {n}"),
            project: Some(PROJECT),
        },
    )
}

fn subtask(bot: &mut BotStream, n: u128, parent: u128) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::CreateSubtask {
            after: Vec::new(),
            task: task(n),
            parent: task(parent),
            title: format!("task {n}"),
            brief: format!("do {n}"),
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

fn failed() -> TaskReport {
    TaskReport::Failed {
        reason: "no".to_owned(),
    }
}

fn phase(bot: &BotStream, n: u128) -> TaskPhase {
    bot.bot().unwrap().task(task(n)).unwrap().phase()
}

#[test]
fn a_submitted_task_is_queued_until_the_bot_starts_it() {
    let mut bot = bot();
    let events = submit(&mut bot, 1).unwrap();
    assert!(matches!(
        events.as_slice(),
        [BotEvent::TaskSubmitted { .. }]
    ));
    assert_eq!(phase(&bot, 1), TaskPhase::Queued);
    assert_eq!(
        bot.bot().unwrap().task(task(1)).unwrap().project(),
        Some(PROJECT)
    );
    run(&mut bot, &BotEngineCommand::StartTask { task: task(1) }).unwrap();
    assert_eq!(phase(&bot, 1), TaskPhase::Working);
}

#[test]
fn submitting_or_starting_again_changes_nothing() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    assert_eq!(submit(&mut bot, 1).unwrap(), Vec::new());
    run(&mut bot, &BotEngineCommand::StartTask { task: task(1) }).unwrap();
    assert_eq!(
        run(&mut bot, &BotEngineCommand::StartTask { task: task(1) }).unwrap(),
        Vec::new()
    );
    // The same id with other content is another task's id.
    assert_eq!(
        run(
            &mut bot,
            &BotEngineCommand::SubmitTask {
                after: Vec::new(),
                task: task(1),
                title: "other".to_owned(),
                brief: "other".to_owned(),
                project: None,
            }
        ),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn a_task_needs_a_bot_that_can_read_it() {
    let mut unregistered = BotStream::new(BOT);
    assert_eq!(submit(&mut unregistered, 1), Err(Rejection::NotCreated));
    let mut removed = bot();
    run(&mut removed, &BotEngineCommand::Remove).unwrap();
    assert_eq!(submit(&mut removed, 1), Err(Rejection::Removed));
    let mut empty = bot();
    assert_eq!(
        run(
            &mut empty,
            &BotEngineCommand::SubmitTask {
                after: Vec::new(),
                task: task(1),
                title: "t".to_owned(),
                brief: " ".to_owned(),
                project: None,
            }
        ),
        Err(Rejection::EmptyMessage)
    );
}

#[test]
fn a_report_keeps_a_journal_and_the_latest_line_is_what_the_task_is_doing() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    for line in ["reading the code", "writing the change"] {
        report(
            &mut bot,
            1,
            TaskReport::Status {
                line: line.to_owned(),
            },
        )
        .unwrap();
    }
    let found = bot.bot().unwrap().task(task(1)).unwrap();
    assert_eq!(found.journal().len(), 2);
    assert_eq!(found.doing(), Some("writing the change"));
    report(&mut bot, 1, done()).unwrap();
    let found = bot.bot().unwrap().task(task(1)).unwrap();
    assert_eq!(found.phase(), TaskPhase::Done);
    assert_eq!(
        found.outcome(),
        Some(&TaskOutcome::Done {
            summary: "done".to_owned()
        })
    );
    assert_eq!(found.doing(), None);
}

#[test]
fn a_finished_task_takes_no_more_reports() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    report(&mut bot, 1, done()).unwrap();
    // The same report again holds.
    assert_eq!(report(&mut bot, 1, done()).unwrap(), Vec::new());
    for other in [
        TaskReport::Status {
            line: "late".to_owned(),
        },
        failed(),
    ] {
        assert_eq!(
            report(&mut bot, 1, other),
            Err(Rejection::TaskNotOpen {
                task: task(1),
                phase: TaskPhase::Done
            })
        );
    }
    assert_eq!(
        report(&mut bot, 9, done()),
        Err(Rejection::NoSuchTask { task: task(9) })
    );
}

#[test]
fn a_task_is_done_only_when_every_subtask_is() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    subtask(&mut bot, 2, 1).unwrap();
    subtask(&mut bot, 3, 2).unwrap();
    // A subtask starts working, in its parent's project.
    assert_eq!(phase(&bot, 2), TaskPhase::Working);
    assert_eq!(
        bot.bot().unwrap().task(task(3)).unwrap().project(),
        Some(PROJECT)
    );
    assert_eq!(
        report(&mut bot, 1, done()),
        Err(Rejection::OpenSubtasks {
            task: task(1),
            open: vec![task(2)]
        })
    );
    report(&mut bot, 3, done()).unwrap();
    report(&mut bot, 2, done()).unwrap();
    report(&mut bot, 1, done()).unwrap();
    assert_eq!(phase(&bot, 1), TaskPhase::Done);
}

#[test]
fn a_subtask_needs_an_open_parent() {
    let mut bot = bot();
    assert_eq!(
        subtask(&mut bot, 2, 1),
        Err(Rejection::NoSuchTask { task: task(1) })
    );
    submit(&mut bot, 1).unwrap();
    report(&mut bot, 1, done()).unwrap();
    assert_eq!(
        subtask(&mut bot, 2, 1),
        Err(Rejection::TaskNotOpen {
            task: task(1),
            phase: TaskPhase::Done
        })
    );
}

#[test]
fn failing_a_task_cancels_every_open_task_below_it() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    subtask(&mut bot, 2, 1).unwrap();
    subtask(&mut bot, 3, 2).unwrap();
    subtask(&mut bot, 4, 1).unwrap();
    report(&mut bot, 4, done()).unwrap();
    let events = report(&mut bot, 1, failed()).unwrap();
    assert_eq!(events.len(), 3, "the failure and two cancellations");
    assert_eq!(phase(&bot, 1), TaskPhase::Failed);
    assert_eq!(phase(&bot, 2), TaskPhase::Cancelled);
    assert_eq!(phase(&bot, 3), TaskPhase::Cancelled);
    // A subtask that was done stays done.
    assert_eq!(phase(&bot, 4), TaskPhase::Done);
}

#[test]
fn cancelling_a_task_cancels_its_subtasks_and_holds_when_repeated() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    subtask(&mut bot, 2, 1).unwrap();
    cancel(&mut bot, 1).unwrap();
    assert_eq!(phase(&bot, 1), TaskPhase::Cancelled);
    assert_eq!(phase(&bot, 2), TaskPhase::Cancelled);
    assert_eq!(cancel(&mut bot, 1).unwrap(), Vec::new());
    assert_eq!(
        cancel(&mut bot, 9),
        Err(Rejection::NoSuchTask { task: task(9) })
    );
    submit(&mut bot, 5).unwrap();
    report(&mut bot, 5, done()).unwrap();
    assert_eq!(
        cancel(&mut bot, 5),
        Err(Rejection::TaskNotOpen {
            task: task(5),
            phase: TaskPhase::Done
        })
    );
}

#[test]
fn removing_a_bot_fails_its_open_tasks() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    submit(&mut bot, 2).unwrap();
    report(&mut bot, 2, done()).unwrap();
    subtask(&mut bot, 3, 1).unwrap();
    run(&mut bot, &BotEngineCommand::Remove).unwrap();
    assert_eq!(phase(&bot, 1), TaskPhase::Failed);
    assert_eq!(phase(&bot, 3), TaskPhase::Cancelled);
    assert_eq!(phase(&bot, 2), TaskPhase::Done);
    assert!(bot.bot().unwrap().is_removed());
}

fn first(n: u8) -> FirstTurn {
    FirstTurn {
        turn: turn(n),
        item: item(n),
        message: message("go"),
        hops: Hops::ZERO,
    }
}

#[test]
fn a_worker_is_started_once_for_an_open_task_and_found_by_its_thread() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    let worker = ThreadId::from_u128(0xc1);
    let start = BotEngineCommand::StartWorker {
        task: task(1),
        thread: worker,
        parent: STANDING,
        spec: spec(),
        first: first(0),
    };
    run(&mut bot, &start).unwrap();
    assert_eq!(run(&mut bot, &start).unwrap(), Vec::new());
    let (found, record) = bot.bot().unwrap().worker(worker).unwrap();
    assert_eq!(found.id(), task(1));
    assert_eq!(record.parent, STANDING);
    // Another task cannot take the thread.
    submit(&mut bot, 2).unwrap();
    assert_eq!(
        run(
            &mut bot,
            &BotEngineCommand::StartWorker {
                task: task(2),
                thread: worker,
                parent: STANDING,
                spec: spec(),
                first: first(0),
            }
        ),
        Err(Rejection::AlreadyExists)
    );
    report(&mut bot, 1, done()).unwrap();
    assert!(matches!(
        run(
            &mut bot,
            &BotEngineCommand::StartWorker {
                task: task(1),
                thread: ThreadId::from_u128(0xc2),
                parent: STANDING,
                spec: spec(),
                first: first(0),
            }
        ),
        Err(Rejection::TaskNotOpen { .. })
    ));
}

fn start_worker(
    bot: &mut BotStream,
    task_n: u128,
    thread: u128,
    parent: ThreadId,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::StartWorker {
            task: task(task_n),
            thread: ThreadId::from_u128(thread),
            parent,
            spec: spec(),
            first: first(0),
        },
    )
}

fn submit_titled(
    bot: &mut BotStream,
    n: u128,
    title: &str,
    brief: &str,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::SubmitTask {
            after: Vec::new(),
            task: task(n),
            title: title.to_owned(),
            brief: brief.to_owned(),
            project: None,
        },
    )
}

fn subtask_titled(
    bot: &mut BotStream,
    n: u128,
    parent: u128,
    title: &str,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::CreateSubtask {
            after: Vec::new(),
            task: task(n),
            parent: task(parent),
            title: title.to_owned(),
            brief: "go".to_owned(),
        },
    )
}

fn too_long(field: TextField, limit: usize) -> Result<Vec<BotEvent>, Rejection> {
    Err(Rejection::TooLong { field, limit })
}

#[test]
fn text_over_its_limit_is_refused_and_text_at_it_is_not() {
    let mut bot = bot();
    let long_title = "t".repeat(TITLE_LIMIT + 1);
    submit_titled(&mut bot, 1, &"t".repeat(TITLE_LIMIT), "go").unwrap();
    assert_eq!(
        submit_titled(&mut bot, 2, &long_title, "go"),
        too_long(TextField::Title, TITLE_LIMIT)
    );
    assert_eq!(
        submit_titled(&mut bot, 2, "short", &"b".repeat(TEXT_LIMIT + 1)),
        too_long(TextField::Brief, TEXT_LIMIT)
    );
    assert_eq!(
        report(
            &mut bot,
            1,
            TaskReport::of(ReportKind::Status, "s".repeat(LINE_LIMIT + 1))
        ),
        too_long(TextField::StatusLine, LINE_LIMIT)
    );
    assert_eq!(
        report(
            &mut bot,
            1,
            TaskReport::of(ReportKind::Done, "s".repeat(TEXT_LIMIT + 1))
        ),
        too_long(TextField::Summary, TEXT_LIMIT)
    );
    assert_eq!(
        report(
            &mut bot,
            1,
            TaskReport::of(ReportKind::Failed, "s".repeat(TEXT_LIMIT + 1))
        ),
        too_long(TextField::Reason, TEXT_LIMIT)
    );
    assert_eq!(
        subtask_titled(&mut bot, 3, 1, &long_title),
        too_long(TextField::Title, TITLE_LIMIT)
    );
    report(
        &mut bot,
        1,
        TaskReport::of(ReportKind::Status, "s".repeat(LINE_LIMIT)),
    )
    .unwrap();
    // Nothing a refused command carried was recorded.
    assert_eq!(bot.bot().unwrap().tasks().len(), 1);
}

#[test]
fn the_title_derived_from_a_prompt_is_cut_to_the_limit() {
    let long = format!("{}\nsecond line", "w".repeat(TITLE_LIMIT * 2));
    let title = title_of(&long);
    assert_eq!(title.chars().count(), TITLE_LIMIT);
    assert!(title.ends_with('\u{2026}'));
    assert_eq!(title_of("\n\n  first  \nsecond"), "first");
}

#[test]
fn a_task_takes_only_so_many_workers() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    for n in 0..MAX_WORKERS {
        start_worker(&mut bot, 1, 0xc000 + n as u128, STANDING).unwrap();
    }
    assert_eq!(
        start_worker(&mut bot, 1, 0xcfff, STANDING),
        Err(Rejection::TooManyWorkers {
            task: task(1),
            limit: MAX_WORKERS
        })
    );
    // A worker that exists is not refused for being one too many.
    assert_eq!(start_worker(&mut bot, 1, 0xc000, STANDING).unwrap(), vec![]);
    // Another task has its own count.
    submit(&mut bot, 2).unwrap();
    start_worker(&mut bot, 2, 0xcfff, STANDING).unwrap();
}

#[test]
fn workers_start_workers_only_so_deep() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    let mut parent = STANDING;
    for level in 1..=MAX_WORKER_DEPTH {
        let thread = 0xd000 + level as u128;
        start_worker(&mut bot, 1, thread, parent).unwrap();
        parent = ThreadId::from_u128(thread);
    }
    assert_eq!(
        start_worker(&mut bot, 1, 0xd0ff, parent),
        Err(Rejection::WorkersTooDeep {
            limit: MAX_WORKER_DEPTH
        })
    );
}

#[test]
fn a_task_that_ended_lets_go_of_what_its_workers_started_from() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    let worker = ThreadId::from_u128(0xc1);
    start_worker(&mut bot, 1, 0xc1, STANDING).unwrap();
    assert!(bot.bot().unwrap().worker(worker).unwrap().1.first.is_some());
    report(&mut bot, 1, done()).unwrap();
    assert!(bot.bot().unwrap().worker(worker).unwrap().1.first.is_none());
    // Asking again for the worker that ended with its task still holds.
    assert_eq!(start_worker(&mut bot, 1, 0xc1, STANDING).unwrap(), vec![]);
}

#[test]
fn an_event_that_is_ignored_leaves_no_trace_on_a_finished_task() {
    let mut bot = bot();
    submit(&mut bot, 1).unwrap();
    report(&mut bot, 1, done()).unwrap();
    let before = bot.bot().unwrap().task(task(1)).unwrap().updated_at();
    let late = BotEvent::TaskReported {
        task: task(1),
        line: "late".to_owned(),
    };
    assert!(bot.apply(&late, Timestamp(99)).is_err());
    let found = bot.bot().unwrap().task(task(1)).unwrap();
    assert_eq!(found.updated_at(), before);
    assert_eq!(found.journal(), &[]);
}

// The thread's inbox.

const INBOX: fn(u128) -> InboxId = InboxId::from_u128;

fn standing_thread() -> ThreadStream {
    let mut stream = ThreadStream::new(STANDING);
    engine(
        &mut stream,
        EngineCommand::CreateForBot {
            spec: spec(),
            role: ThreadRole::Standing { bot: BOT },
            first: None,
        },
    )
    .unwrap();
    stream
}

fn queue(stream: &mut ThreadStream, n: u128, text: &str) {
    engine(
        stream,
        EngineCommand::QueueInbox {
            item: INBOX(n),
            source: InboxSource::Message { from: STANDING },
            text: text.to_owned(),
            hops: Hops::ZERO,
        },
    )
    .unwrap();
}

fn deliver(
    stream: &mut ThreadStream,
    n: u128,
    t: u8,
) -> Result<Vec<botd_domain::ThreadEvent>, Rejection> {
    engine(
        stream,
        EngineCommand::DeliverInbox {
            item: INBOX(n),
            turn: turn(t),
            prompt: item(t),
        },
    )
}

fn state_of(stream: &ThreadStream, n: u128) -> InboxState {
    let thread = stream.thread().unwrap();
    thread.inbox_state(thread.inbox_entry(INBOX(n)).unwrap())
}

#[test]
fn an_inbox_item_waits_until_a_turn_delivers_it() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    assert_eq!(state_of(&stream, 1), InboxState::Pending);
    // Queueing it again holds, and with other words is refused.
    queue(&mut stream, 1, "first");
    assert_eq!(
        engine(
            &mut stream,
            EngineCommand::QueueInbox {
                item: INBOX(1),
                source: InboxSource::Message { from: STANDING },
                text: "other".to_owned(),
                hops: Hops::ZERO,
            }
        ),
        Err(Rejection::AlreadyExists)
    );
    deliver(&mut stream, 1, 0).unwrap();
    assert_eq!(state_of(&stream, 1), InboxState::InTurn);
    let thread = stream.thread().unwrap();
    // The turn's message is the item's text, and the turn says what it carries.
    assert_eq!(thread.turn(turn(0)).unwrap().carries(), Some(INBOX(1)));
    // Delivering again holds.
    assert_eq!(deliver(&mut stream, 1, 0).unwrap(), Vec::new());
    stream.assert_consistent();
}

#[test]
fn items_are_delivered_in_order() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    queue(&mut stream, 2, "second");
    assert_eq!(
        deliver(&mut stream, 2, 0),
        Err(Rejection::NotNextInInbox { item: INBOX(2) })
    );
    deliver(&mut stream, 1, 0).unwrap();
    // The first is in a turn, so the second is not offered ahead of it.
    assert_eq!(
        deliver(&mut stream, 2, 1),
        Err(Rejection::NotNextInInbox { item: INBOX(2) })
    );
}

#[test]
fn a_delivered_item_is_one_the_harness_took() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    queue(&mut stream, 2, "second");
    deliver(&mut stream, 1, 0).unwrap();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    assert_eq!(state_of(&stream, 1), InboxState::InTurn);
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    assert_eq!(state_of(&stream, 1), InboxState::Delivered);
    // Once delivered, the next item is next.
    assert_eq!(
        stream
            .thread()
            .unwrap()
            .next_inbox()
            .map(botd_domain::InboxEntry::id),
        Some(INBOX(2))
    );
    assert_eq!(
        deliver(&mut stream, 1, 1),
        Err(Rejection::InboxItemNotPending { item: INBOX(1) })
    );
}

#[test]
fn an_item_whose_turn_never_reached_the_harness_is_pending_again() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    deliver(&mut stream, 1, 0).unwrap();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    // The session died before the harness confirmed it, and recovery
    // settled the turn.
    engine(&mut stream, EngineCommand::RecoverTurn { turn: turn(0) }).unwrap();
    let thread = stream.thread().unwrap();
    assert!(thread.turn(turn(0)).unwrap().phase().is_settled());
    assert_eq!(state_of(&stream, 1), InboxState::Pending);
    assert_eq!(thread.inbox_entry(INBOX(1)).unwrap().attempts(), 1);
    // The next attempt is another turn, and it carries the same item.
    deliver(&mut stream, 1, 1).unwrap();
    assert_eq!(state_of(&stream, 1), InboxState::InTurn);
    assert_eq!(
        stream
            .thread()
            .unwrap()
            .inbox_entry(INBOX(1))
            .unwrap()
            .attempts(),
        2
    );
}

#[test]
fn a_queued_turn_that_is_cancelled_drops_the_item_it_carried() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    queue(&mut stream, 2, "second");
    deliver(&mut stream, 1, 0).unwrap();
    support::client(
        &mut stream,
        botd_domain::ThreadCommand::CancelQueuedTurn { turn: turn(0) },
    )
    .unwrap();
    assert_eq!(
        stream.thread().unwrap().turn(turn(0)).unwrap().phase(),
        TurnPhase::Cancelled
    );
    // Whoever cancelled the turn meant not to read the item: it is not
    // offered again, and the one behind it is next.
    assert_eq!(state_of(&stream, 1), InboxState::Dropped);
    assert_eq!(
        stream
            .thread()
            .unwrap()
            .next_inbox()
            .map(botd_domain::InboxEntry::id),
        Some(INBOX(2))
    );
    // Cancelling again holds.
    assert_eq!(
        support::client(
            &mut stream,
            botd_domain::ThreadCommand::CancelQueuedTurn { turn: turn(0) },
        )
        .unwrap(),
        Vec::new()
    );
}

#[test]
fn a_pending_item_can_be_dropped_and_dropping_holds() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    engine(&mut stream, EngineCommand::DropInbox { item: INBOX(1) }).unwrap();
    assert_eq!(state_of(&stream, 1), InboxState::Dropped);
    assert_eq!(stream.thread().unwrap().next_inbox(), None);
    assert_eq!(
        engine(&mut stream, EngineCommand::DropInbox { item: INBOX(1) }).unwrap(),
        Vec::new()
    );
    // A dropped item is not delivered.
    assert_eq!(
        deliver(&mut stream, 1, 0),
        Err(Rejection::InboxItemNotPending { item: INBOX(1) })
    );
    assert_eq!(
        engine(&mut stream, EngineCommand::DropInbox { item: INBOX(9) }),
        Err(Rejection::InboxItemNotFound { item: INBOX(9) })
    );
}

#[test]
fn an_item_a_turn_carries_is_not_dropped_out_from_under_it() {
    let mut stream = standing_thread();
    queue(&mut stream, 1, "first");
    deliver(&mut stream, 1, 0).unwrap();
    assert_eq!(
        engine(&mut stream, EngineCommand::DropInbox { item: INBOX(1) }),
        Err(Rejection::InboxItemNotPending { item: INBOX(1) })
    );
    assert_eq!(state_of(&stream, 1), InboxState::InTurn);
}

#[test]
fn stopping_work_cancels_what_is_queued_and_drops_what_waits() {
    let mut stream = standing_thread();
    for n in 1..=3 {
        queue(&mut stream, n, "item");
    }
    deliver(&mut stream, 1, 0).unwrap();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    deliver(&mut stream, 2, 1).unwrap();
    engine(&mut stream, EngineCommand::StopWork).unwrap();
    let thread = stream.thread().unwrap();
    assert!(thread.turn(turn(0)).unwrap().interrupt_requested());
    assert_eq!(thread.turn(turn(1)).unwrap().phase(), TurnPhase::Cancelled);
    assert_eq!(state_of(&stream, 2), InboxState::Dropped);
    assert_eq!(state_of(&stream, 3), InboxState::Dropped);
    // The turn in flight took item 1; it ends on its own.
    assert_eq!(state_of(&stream, 1), InboxState::Delivered);
    // Nothing is left to stop.
    assert_eq!(
        engine(&mut stream, EngineCommand::StopWork).unwrap(),
        Vec::new()
    );
}

#[test]
fn a_worker_is_created_with_the_message_it_starts_from() {
    let mut stream = ThreadStream::new(ThreadId::from_u128(0xc1));
    let role = ThreadRole::Worker {
        bot: BOT,
        task: task(1),
        parent: STANDING,
    };
    let create = EngineCommand::CreateForBot {
        spec: spec(),
        role,
        first: Some(first(0)),
    };
    let events = engine(&mut stream, create.clone()).unwrap();
    assert_eq!(events.len(), 2, "the thread, and the turn it starts with");
    let thread = stream.thread().unwrap();
    assert_eq!(thread.role(), role);
    assert_eq!(thread.role().bot(), Some(BOT));
    assert_eq!(thread.role().standing_bot(), None);
    assert_eq!(thread.role().task(), Some(task(1)));
    assert_eq!(thread.role().parent(), Some(STANDING));
    assert_eq!(
        thread.next_queued_turn().map(botd_domain::Turn::id),
        Some(turn(0))
    );
    // Creating it again holds.
    assert_eq!(engine(&mut stream, create).unwrap(), Vec::new());
}

#[test]
fn a_snapshot_window_keeps_the_items_not_yet_delivered() {
    let mut stream = standing_thread();
    for n in 1..=3 {
        queue(&mut stream, n, "item");
    }
    deliver(&mut stream, 1, 0).unwrap();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: botd_domain::TurnOutcome::Completed,
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: botd_domain::TurnCheckpoint::NotCaptured,
        },
    )
    .unwrap();
    let windowed = stream.window(0);
    let thread = windowed.thread().unwrap();
    // The delivered item is long past, and the two that wait are kept.
    let kept: Vec<InboxId> = thread
        .inbox()
        .iter()
        .map(botd_domain::InboxEntry::id)
        .collect();
    assert_eq!(kept, [INBOX(2), INBOX(3)]);
    let round_trip: ThreadStream =
        serde_json::from_value(serde_json::to_value(&windowed).unwrap()).unwrap();
    assert_eq!(round_trip, windowed);
}
