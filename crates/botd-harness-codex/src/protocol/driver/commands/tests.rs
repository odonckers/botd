use super::*;
use serde_json::json;

const THREAD: ThreadId = ThreadId::from_u128(1);

fn cancelling() -> Routes {
    let mut routes = super::super::tests::running();
    let review = json!({"id":7,"method":"item/commandExecution/requestApproval",
        "params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,
        "command":"pwd","cwd":"/fixture"}});
    routes
        .command(&review.to_string(), &review, Duration::from_secs(30))
        .unwrap();
    routes.commands.interrupt(THREAD, &mut routes.events);
    assert!(matches!(
        routes.events.pop_front(),
        Some(HarnessEvent::RequestOpened { .. })
    ));
    assert!(matches!(
        routes.events.pop_front(),
        Some(HarnessEvent::RequestWithdrawn { .. })
    ));
    routes
}

fn declined() -> Value {
    json!({"method":"item/completed","params":{"threadId":"first","turnId":"active",
        "item":{"type":"commandExecution","id":"a","command":"pwd","cwd":"/fixture",
        "status":"declined","exitCode":null,"aggregatedOutput":null}}})
}

#[test]
fn only_one_inert_decline_can_follow_a_cancellation() {
    let mut routes = cancelling();
    routes.notify(&declined()).unwrap();
    assert_eq!(routes.events.len(), 0);
    assert!(routes.notify(&declined()).is_err());
    for (key, value) in [
        ("command", json!("ls")),
        ("id", json!("b")),
        ("cwd", json!("/another")),
        ("exitCode", json!(0)),
        ("aggregatedOutput", json!("unexpected")),
        ("status", json!("completed")),
    ] {
        let mut item = declined();
        item["params"]["item"][key] = value;
        assert!(cancelling().notify(&item).is_err(), "{key}");
    }
}

#[test]
fn a_declined_item_cannot_confirm_the_interrupt() {
    let mut routes = cancelling();
    routes.notify(&declined()).unwrap();
    let done = json!({"method":"turn/completed","params":{"threadId":"first",
        "turn":{"id":"active","status":"completed"}}});
    assert!(routes.notify(&done).is_err());
}
