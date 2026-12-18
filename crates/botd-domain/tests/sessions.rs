//! What a bot's agent asks of plain sessions, and the steps a thread holds.

mod support;

use botd_domain::{Rejection, SessionCall, ThreadCommand, ThreadSpec};
use serde_json::json;

fn start(project: &str, title: Option<&str>, prompt: &str) -> SessionCall {
    SessionCall::Start {
        project: project.to_owned(),
        title: title.map(str::to_owned),
        prompt: prompt.to_owned(),
    }
}

#[test]
fn a_call_reads_as_the_wire_writes_it() {
    let call: SessionCall = serde_json::from_value(json!({
        "call": "start", "project": "/srv/shop", "prompt": "Go."
    }))
    .unwrap();
    assert_eq!(call, start("/srv/shop", None, "Go."));
    let list: SessionCall = serde_json::from_value(json!({"call": "list"})).unwrap();
    assert_eq!(list, SessionCall::List);
    assert!(serde_json::from_value::<SessionCall>(json!({"call": "stop"})).is_err());
}

#[test]
fn a_call_is_checked_against_the_limits_of_what_it_says() {
    assert_eq!(start("/srv/shop", Some("Fix it"), "Go.").check(), Ok(()));
    assert_eq!(SessionCall::List.check(), Ok(()));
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
fn a_thread_spec_written_before_presets_held_steps_holds_none() {
    let ThreadCommand::Create { mut spec } = support::create() else {
        unreachable!("create makes a thread");
    };
    let written = serde_json::to_value(&spec).unwrap();
    assert!(written.get("ask_before").is_none(), "{written}");
    let back: ThreadSpec = serde_json::from_value(written).unwrap();
    assert_eq!(back.ask_before, Vec::<String>::new());

    spec.ask_before = vec!["start_worker".to_owned()];
    let written = serde_json::to_value(&spec).unwrap();
    assert_eq!(written["ask_before"], json!(["start_worker"]));
    let back: ThreadSpec = serde_json::from_value(written).unwrap();
    assert_eq!(back.ask_before, ["start_worker"]);
}
