//! What a bot's agent asks of plain sessions, and the steps a thread holds.

mod support;

use botd_domain::{
    EngineCommand, GatedTool, Hops, InboxId, InboxSource, Rejection, StartSession, ThreadCommand,
    ThreadSpec, ThreadState, ThreadStream,
};
use serde_json::json;

fn start(project: &str, title: Option<&str>, prompt: &str) -> StartSession {
    StartSession {
        project: project.to_owned(),
        title: title.map(str::to_owned),
        prompt: prompt.to_owned(),
    }
}

#[test]
fn a_call_reads_as_the_wire_writes_it() {
    let call: StartSession =
        serde_json::from_value(json!({"project": "/srv/shop", "prompt": "Go."})).unwrap();
    assert_eq!(call, start("/srv/shop", None, "Go."));
    assert!(serde_json::from_value::<StartSession>(json!({"project": "/srv/shop"})).is_err());
}

#[test]
fn a_call_is_checked_against_the_limits_of_what_it_says() {
    assert_eq!(start("/srv/shop", Some("Fix it"), "Go.").check(), Ok(()));
    let long = |n: usize| "x".repeat(n);
    assert_eq!(start("", None, "Go.").check(), Err(Rejection::EmptyMessage));
    for call in [
        start(&long(201), None, "Go."),
        start("/srv/shop", Some(&long(121)), "Go."),
        start("/srv/shop", None, &long(20_001)),
    ] {
        assert!(
            matches!(call.check(), Err(Rejection::TooLong { .. })),
            "{call:?}"
        );
    }
}

#[test]
fn a_project_and_a_title_are_one_line_without_control_characters() {
    for call in [
        start("/srv/shop\n/etc", None, "Go."),
        start("/srv/\u{1b}[31mshop", None, "Go."),
        start("/srv/shop", Some("Two\nlines"), "Go."),
    ] {
        assert!(
            matches!(call.check(), Err(Rejection::ControlCharacter { .. })),
            "{call:?}"
        );
    }
    assert!(matches!(
        start("/srv/shop", None, "Go.\u{1b}[31m").check(),
        Err(Rejection::ControlCharacter { .. })
    ));
    // A prompt is prose: it may hold new lines.
    assert_eq!(start("/srv/shop", None, "One.\nTwo.").check(), Ok(()));
}

#[test]
fn a_thread_spec_written_before_presets_held_steps_holds_none() {
    let ThreadCommand::Create { mut spec } = support::create() else {
        unreachable!("create makes a thread");
    };
    let written = serde_json::to_value(&spec).unwrap();
    assert!(written.get("ask_before").is_none(), "{written}");
    let back: ThreadSpec = serde_json::from_value(written).unwrap();
    assert_eq!(back.ask_before, Vec::<GatedTool>::new());

    spec.ask_before = vec![GatedTool::StartWorker];
    let written = serde_json::to_value(&spec).unwrap();
    assert_eq!(written["ask_before"], json!(["start_worker"]));
    let back: ThreadSpec = serde_json::from_value(written).unwrap();
    assert_eq!(back.ask_before, [GatedTool::StartWorker]);
}

#[test]
fn a_message_waiting_for_a_turn_makes_a_session_queued_and_a_stop_makes_it_idle() {
    let mut stream = ThreadStream::new(botd_domain::ThreadId::from_u128(0x51));
    support::client(&mut stream, support::create()).unwrap();
    let state = |stream: &ThreadStream| stream.thread().unwrap().state();
    assert_eq!(state(&stream), ThreadState::Idle);
    support::engine(
        &mut stream,
        EngineCommand::QueueInbox {
            item: InboxId::from_u128(0x77),
            source: InboxSource::BotMessage {
                from: botd_domain::BotId::from_u128(0xb0),
            },
            text: "Message from bot.".to_owned(),
            hops: Hops::ZERO,
        },
    )
    .unwrap();
    assert_eq!(state(&stream), ThreadState::Queued);
    assert!(stream.thread().unwrap().has_work());
    support::engine(&mut stream, EngineCommand::StopWork).unwrap();
    assert_eq!(state(&stream), ThreadState::Idle);
    assert!(!stream.thread().unwrap().has_work());
}
