//! The rules the decision queue and the inbox share: what a text must say,
//! what a command to raise a decision takes, and where a turn's message came
//! from.

mod support;

use botd_domain::{
    Attention, BotId, DecisionId, EngineCommand, Hops, InboxId, InboxSource, JournalKind,
    LINE_LIMIT, PermissionMode, ProfileId, Raise, Rejection, TaskId, TextField, ThreadId,
    ThreadOrigin, ThreadRole, ThreadSpec, ThreadStream, Tools,
};
use support::{PROJECT, engine, item, model, turn};

#[test]
fn a_text_that_must_say_something_is_refused_as_empty_before_it_is_refused_as_long() {
    let blank_and_long = " ".repeat(LINE_LIMIT + 10);
    assert_eq!(
        TextField::StatusLine.require(&blank_and_long),
        Err(Rejection::EmptyMessage)
    );
    assert_eq!(
        TextField::StatusLine.require(&"x".repeat(LINE_LIMIT + 1)),
        Err(Rejection::TooLong {
            field: TextField::StatusLine,
            limit: LINE_LIMIT
        })
    );
    assert_eq!(TextField::StatusLine.require("a line"), Ok(()));
    // Where a field may be empty, `check` leaves that to the caller.
    assert_eq!(TextField::Title.check(""), Ok(()));
}

fn standing() -> ThreadStream {
    let thread = ThreadId::from_u128(0x51);
    let mut stream = ThreadStream::new(thread);
    engine(
        &mut stream,
        EngineCommand::CreateForBot {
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
            role: ThreadRole::Standing {
                bot: BotId::from_u128(0xb0),
            },
            first: None,
        },
    )
    .unwrap();
    stream
}

#[test]
fn a_turn_says_where_the_message_it_delivers_came_from() {
    let mut stream = standing();
    let capture = InboxId::from_u128(0x77);
    engine(
        &mut stream,
        EngineCommand::QueueInbox {
            item: capture,
            source: InboxSource::Capture { capture },
            text: "a thought".to_owned(),
            hops: Hops::ZERO,
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::DeliverInbox {
            item: capture,
            turn: turn(1),
            prompt: item(1),
        },
    )
    .unwrap();
    let thread = stream.thread().unwrap();
    assert_eq!(
        thread.carried_source(turn(1)),
        Some(InboxSource::Capture { capture })
    );
    assert_eq!(thread.carried_source(turn(2)), None, "no such turn");
}

#[test]
fn a_command_to_raise_a_decision_carries_what_its_kind_takes() {
    let question = EngineCommand::RaiseDecision {
        decision: DecisionId::from_u128(1),
        question: "Ship it?".to_owned(),
        raise: Raise::Question {
            task: Some(TaskId::from_u128(2)),
            options: vec!["yes".to_owned(), "no".to_owned()],
        },
    };
    let attention = EngineCommand::RaiseDecision {
        decision: DecisionId::from_u128(3),
        question: "Memory is down.".to_owned(),
        raise: Raise::Attention {
            cause: Attention::MemoryUnreachable,
        },
    };
    let json = serde_json::to_value(&question).unwrap();
    assert_eq!(json["kind"], "question");
    assert_eq!(json["options"][1], "no");
    let json = serde_json::to_value(&attention).unwrap();
    assert_eq!(json["kind"], "attention");
    assert_eq!(json["cause"], "memory_unreachable");
    assert!(json.get("options").is_none() && json.get("task").is_none());
    for command in [question, attention] {
        let text = serde_json::to_string(&command).unwrap();
        assert_eq!(
            serde_json::from_str::<EngineCommand>(&text).unwrap(),
            command
        );
    }
}

#[test]
fn a_journal_line_is_a_status_unless_it_says_it_is_a_note() {
    assert_eq!(JournalKind::default(), JournalKind::Status);
    assert!(JournalKind::Status.is_status() && !JournalKind::Note.is_status());
    assert_eq!(
        serde_json::to_string(&JournalKind::Note).unwrap(),
        "\"note\""
    );
}

#[test]
fn a_turn_carries_the_hops_of_the_item_it_delivers_and_a_message_has_none() {
    let mut stream = standing();
    let message = InboxId::from_u128(0x78);
    engine(
        &mut stream,
        EngineCommand::QueueInbox {
            item: message,
            source: InboxSource::BotMessage {
                from: BotId::from_u128(0xb2),
            },
            text: "Message from bot writer.".to_owned(),
            hops: Hops::new(3),
        },
    )
    .unwrap();
    // Queueing it again with another count is a different item.
    assert_eq!(
        engine(
            &mut stream,
            EngineCommand::QueueInbox {
                item: message,
                source: InboxSource::BotMessage {
                    from: BotId::from_u128(0xb2),
                },
                text: "Message from bot writer.".to_owned(),
                hops: Hops::new(4),
            },
        ),
        Err(Rejection::AlreadyExists)
    );
    engine(
        &mut stream,
        EngineCommand::DeliverInbox {
            item: message,
            turn: turn(1),
            prompt: item(1),
        },
    )
    .unwrap();
    let thread = stream.thread().unwrap();
    assert_eq!(thread.inbox_entry(message).unwrap().hops(), Hops::new(3));
    assert_eq!(thread.turn(turn(1)).unwrap().hops(), Hops::new(3));
}
