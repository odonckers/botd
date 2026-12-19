//! A thought handed to a bot is stored before it is read, and the bot files
//! it once: as a note on a task, a subtask or a task of its own.

mod support;

use botd_domain::{
    BotEngineCommand, BotEvent, BotId, BotStream, FileAs, Filed, InboxId, JournalKind,
    PermissionMode, ProfileId, ProjectId, Rejection, TEXT_LIMIT, TaskId, TaskPhase, TextField,
    ThreadId, ThreadOrigin, ThreadSpec, Timestamp, Tools,
};
use support::{PROJECT, model};

const BOT: BotId = BotId::from_u128(0xb0);

fn capture(n: u128) -> InboxId {
    InboxId::from_u128(0xca00 + n)
}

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

fn bot() -> BotStream {
    let mut bot = BotStream::new(BOT);
    run(
        &mut bot,
        &BotEngineCommand::Declare {
            name: "chief".parse().unwrap(),
            description: String::new(),
            standing: ThreadId::from_u128(0xb1),
            spec: ThreadSpec {
                project: PROJECT,
                title: "chief".to_owned(),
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
    bot
}

fn store(
    bot: &mut BotStream,
    n: u128,
    text: &str,
    project: Option<ProjectId>,
) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::StoreCapture {
            capture: capture(n),
            text: text.to_owned(),
            project,
        },
    )
}

fn file(bot: &mut BotStream, n: u128, filing: FileAs) -> Result<Vec<BotEvent>, Rejection> {
    run(
        bot,
        &BotEngineCommand::FileCapture {
            capture: capture(n),
            filing,
        },
    )
}

fn submit(bot: &mut BotStream, n: u128) {
    run(
        bot,
        &BotEngineCommand::SubmitTask {
            after: Vec::new(),
            task: task(n),
            title: format!("task {n}"),
            brief: format!("do {n}"),
            project: None,
        },
    )
    .unwrap();
}

fn note(n: u128, text: &str) -> FileAs {
    FileAs::Note {
        task: task(n),
        note: text.to_owned(),
    }
}

fn unfiled(bot: &BotStream) -> Vec<InboxId> {
    bot.bot()
        .unwrap()
        .unfiled_captures()
        .iter()
        .map(|c| c.id())
        .collect()
}

#[test]
fn a_stored_capture_waits_unfiled_with_its_words_and_project() {
    let mut bot = bot();
    let events = store(&mut bot, 1, "buy milk", Some(PROJECT)).unwrap();
    assert!(matches!(
        events.as_slice(),
        [BotEvent::CaptureStored { .. }]
    ));
    let held = bot.bot().unwrap().capture(capture(1)).unwrap();
    assert_eq!(held.text(), "buy milk");
    assert_eq!(held.project(), Some(PROJECT));
    assert_eq!(held.filed(), None);
    assert_eq!(unfiled(&bot), [capture(1)]);
}

#[test]
fn storing_again_holds_and_other_words_under_the_same_id_are_refused() {
    let mut bot = bot();
    store(&mut bot, 1, "buy milk", None).unwrap();
    assert_eq!(store(&mut bot, 1, "buy milk", None).unwrap(), Vec::new());
    assert_eq!(
        store(&mut bot, 1, "buy bread", None),
        Err(Rejection::AlreadyExists)
    );
    assert_eq!(
        store(&mut bot, 1, "buy milk", Some(PROJECT)),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn a_capture_needs_words_a_bot_that_can_read_them_and_a_limit() {
    let mut bot = bot();
    assert_eq!(
        store(&mut bot, 1, " \n", None),
        Err(Rejection::EmptyMessage)
    );
    assert_eq!(
        store(&mut bot, 1, &"x".repeat(TEXT_LIMIT + 1), None),
        Err(Rejection::TooLong {
            field: TextField::Capture,
            limit: TEXT_LIMIT
        })
    );
    store(&mut bot, 1, &"x".repeat(TEXT_LIMIT), None).unwrap();
    let mut unregistered = BotStream::new(BOT);
    assert_eq!(
        store(&mut unregistered, 1, "buy milk", None),
        Err(Rejection::NotCreated)
    );
    run(&mut bot, &BotEngineCommand::Remove).unwrap();
    assert_eq!(
        store(&mut bot, 2, "buy milk", None),
        Err(Rejection::Removed)
    );
}

#[test]
fn a_note_goes_in_the_journal_and_is_not_what_the_task_is_doing() {
    let mut bot = bot();
    submit(&mut bot, 1);
    run(&mut bot, &BotEngineCommand::StartTask { task: task(1) }).unwrap();
    store(&mut bot, 1, "also the tests", None).unwrap();
    let events = file(&mut bot, 1, note(1, "also port the tests")).unwrap();
    assert!(matches!(
        events.as_slice(),
        [
            BotEvent::TaskNoted { .. },
            BotEvent::CaptureFiled {
                filed: Filed::Note { .. },
                ..
            }
        ]
    ));
    let found = bot.bot().unwrap().task(task(1)).unwrap();
    assert_eq!(found.journal().len(), 1);
    assert_eq!(found.journal()[0].kind, JournalKind::Note);
    assert_eq!(found.journal()[0].line, "also port the tests");
    assert_eq!(found.doing(), None, "a note is not progress");
    assert_eq!(
        bot.bot().unwrap().capture(capture(1)).unwrap().filed(),
        Some(Filed::Note { task: task(1) })
    );
    assert_eq!(unfiled(&bot), []);
}

#[test]
fn a_note_does_not_hide_the_progress_the_bot_reported() {
    let mut bot = bot();
    submit(&mut bot, 1);
    run(
        &mut bot,
        &BotEngineCommand::ReportTask {
            task: task(1),
            report: botd_domain::TaskReport::Status {
                line: "reading the code".to_owned(),
            },
        },
    )
    .unwrap();
    store(&mut bot, 1, "also the tests", None).unwrap();
    file(&mut bot, 1, note(1, "tests too")).unwrap();
    let found = bot.bot().unwrap().task(task(1)).unwrap();
    assert_eq!(found.doing(), Some("reading the code"));
}

#[test]
fn a_note_goes_on_a_task_that_is_open() {
    let mut bot = bot();
    store(&mut bot, 1, "a thought", None).unwrap();
    assert_eq!(
        file(&mut bot, 1, note(9, "x")),
        Err(Rejection::NoSuchTask { task: task(9) })
    );
    submit(&mut bot, 1);
    run(
        &mut bot,
        &BotEngineCommand::ReportTask {
            task: task(1),
            report: botd_domain::TaskReport::Done {
                summary: "done".to_owned(),
            },
        },
    )
    .unwrap();
    assert!(matches!(
        file(&mut bot, 1, note(1, "x")),
        Err(Rejection::TaskNotOpen {
            phase: TaskPhase::Done,
            ..
        })
    ));
    assert_eq!(unfiled(&bot), [capture(1)], "a refusal files nothing");
    run(&mut bot, &BotEngineCommand::Remove).unwrap();
    assert_eq!(file(&mut bot, 1, note(1, "x")), Err(Rejection::Removed));
}

#[test]
fn a_note_has_words_and_a_limit() {
    let mut bot = bot();
    submit(&mut bot, 1);
    store(&mut bot, 1, "a thought", None).unwrap();
    assert_eq!(
        file(&mut bot, 1, note(1, "  ")),
        Err(Rejection::EmptyMessage)
    );
    assert_eq!(
        file(&mut bot, 1, note(1, &"n".repeat(TEXT_LIMIT + 1))),
        Err(Rejection::TooLong {
            field: TextField::Note,
            limit: TEXT_LIMIT
        })
    );
}

#[test]
fn a_subtask_starts_working_under_an_open_task() {
    let mut bot = bot();
    submit(&mut bot, 1);
    store(&mut bot, 1, "port the tests too", None).unwrap();
    let events = file(
        &mut bot,
        1,
        FileAs::Subtask {
            task: task(2),
            parent: task(1),
            title: "tests".to_owned(),
            brief: "Port the tests.".to_owned(),
        },
    )
    .unwrap();
    assert!(matches!(
        events.as_slice(),
        [
            BotEvent::SubtaskCreated { .. },
            BotEvent::CaptureFiled {
                filed: Filed::Subtask { .. },
                ..
            }
        ]
    ));
    let made = bot.bot().unwrap().task(task(2)).unwrap();
    assert_eq!(made.phase(), TaskPhase::Working);
    assert_eq!(made.parent(), Some(task(1)));
    // A subtask needs a parent that is open.
    store(&mut bot, 2, "more", None).unwrap();
    assert_eq!(
        file(
            &mut bot,
            2,
            FileAs::Subtask {
                task: task(3),
                parent: task(9),
                title: "x".to_owned(),
                brief: "y".to_owned(),
            }
        ),
        Err(Rejection::NoSuchTask { task: task(9) })
    );
}

#[test]
fn a_task_of_its_own_runs_in_the_captures_project_and_starts_working() {
    let mut bot = bot();
    store(&mut bot, 1, "buy milk", Some(PROJECT)).unwrap();
    store(&mut bot, 2, "tidy the desk", None).unwrap();
    for (n, t) in [(1, 5), (2, 6)] {
        let events = file(
            &mut bot,
            n,
            FileAs::Task {
                task: task(t),
                title: format!("task {t}"),
                brief: format!("do {t}"),
            },
        )
        .unwrap();
        assert!(matches!(
            events.as_slice(),
            [
                BotEvent::TaskCreated { .. },
                BotEvent::CaptureFiled {
                    filed: Filed::Task { .. },
                    ..
                }
            ]
        ));
    }
    let bot = bot.bot().unwrap();
    assert_eq!(bot.task(task(5)).unwrap().project(), Some(PROJECT));
    assert_eq!(bot.task(task(6)).unwrap().project(), None);
    assert_eq!(bot.task(task(5)).unwrap().phase(), TaskPhase::Working);
    assert_eq!(bot.task(task(5)).unwrap().parent(), None);
}

#[test]
fn filing_the_same_way_again_holds_and_another_way_says_where_it_went() {
    let mut bot = bot();
    submit(&mut bot, 1);
    submit(&mut bot, 2);
    store(&mut bot, 1, "a thought", None).unwrap();
    file(&mut bot, 1, note(1, "noted")).unwrap();
    assert_eq!(file(&mut bot, 1, note(1, "noted")).unwrap(), Vec::new());
    assert_eq!(
        file(&mut bot, 1, note(1, "other words, same task")).unwrap(),
        Vec::new(),
        "the same way is the same task, whatever the words"
    );
    let filed = Filed::Note { task: task(1) };
    assert_eq!(
        file(&mut bot, 1, note(2, "noted")),
        Err(Rejection::CaptureFiled {
            capture: capture(1),
            filed
        })
    );
    assert_eq!(
        file(
            &mut bot,
            1,
            FileAs::Task {
                task: task(7),
                title: "t".to_owned(),
                brief: "b".to_owned()
            }
        ),
        Err(Rejection::CaptureFiled {
            capture: capture(1),
            filed
        })
    );
    assert!(bot.bot().unwrap().task(task(7)).is_none());
    assert_eq!(bot.bot().unwrap().task(task(1)).unwrap().journal().len(), 1);
}

#[test]
fn filing_a_subtask_again_under_another_parent_is_another_way() {
    let mut bot = bot();
    submit(&mut bot, 1);
    submit(&mut bot, 2);
    store(&mut bot, 1, "a thought", None).unwrap();
    let under = |parent| FileAs::Subtask {
        task: task(3),
        parent: task(parent),
        title: "part".to_owned(),
        brief: "Do a part.".to_owned(),
    };
    file(&mut bot, 1, under(1)).unwrap();
    assert_eq!(file(&mut bot, 1, under(1)).unwrap(), Vec::new());
    assert_eq!(
        file(&mut bot, 1, under(2)),
        Err(Rejection::CaptureFiled {
            capture: capture(1),
            filed: Filed::Subtask { task: task(3) }
        })
    );
}

#[test]
fn a_capture_that_does_not_exist_is_refused() {
    let mut bot = bot();
    assert_eq!(
        file(&mut bot, 1, note(1, "x")),
        Err(Rejection::NoSuchCapture {
            capture: capture(1)
        })
    );
}

#[test]
fn unfiled_captures_are_listed_oldest_first_and_filed_ones_drop_out() {
    let mut bot = bot();
    submit(&mut bot, 1);
    for (n, at) in [(2, 20), (1, 10), (3, 30)] {
        let events = bot
            .decide(&BotEngineCommand::StoreCapture {
                capture: capture(n),
                text: format!("thought {n}"),
                project: None,
            })
            .unwrap();
        for event in &events {
            bot.apply(event, Timestamp(at)).unwrap();
        }
    }
    assert_eq!(unfiled(&bot), [capture(1), capture(2), capture(3)]);
    file(&mut bot, 2, note(1, "noted")).unwrap();
    assert_eq!(unfiled(&bot), [capture(1), capture(3)]);
}

#[test]
fn an_event_about_a_capture_that_does_not_fit_changes_nothing() {
    let mut bot = bot();
    store(&mut bot, 1, "a thought", None).unwrap();
    let stored = BotEvent::CaptureStored {
        capture: capture(1),
        text: "other".to_owned(),
        project: None,
    };
    assert!(bot.apply(&stored, Timestamp(2)).is_err());
    assert_eq!(
        bot.bot().unwrap().capture(capture(1)).unwrap().text(),
        "a thought"
    );
    let filed = BotEvent::CaptureFiled {
        capture: capture(2),
        filed: Filed::Note { task: task(1) },
    };
    assert!(bot.apply(&filed, Timestamp(3)).is_err());
    let noted = BotEvent::TaskNoted {
        task: task(1),
        note: "x".to_owned(),
    };
    assert!(bot.apply(&noted, Timestamp(4)).is_err());
}
