use super::*;

const THREAD: ThreadId = ThreadId::from_u128(1);
const TURN: TurnId = TurnId::from_u128(2);

#[test]
fn sign_in_is_never_started_automatically() {
    let frame = json!({"id":2,"result":{"requiresOpenaiAuth":true,"account":null}});
    assert!(matches!(
        check_account(&frame.to_string(), 2, &AccountMode::Offline),
        Err(HarnessError::SignInRequired)
    ));
    let unexpected =
        json!({"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}});
    assert!(check_account(&unexpected.to_string(), 2, &AccountMode::Offline).is_err());
}

pub(super) fn running() -> Routes {
    let mut routes = Routes::default();
    for (name, id) in [("first", THREAD), ("second", ThreadId::from_u128(3))] {
        let (guard, _) = Resume::request(1, name).unwrap();
        let reply = json!({"id":1,"result":{"thread":{"id":name,"environments":[]},"sandbox":{"type":"readOnly"},"approvalPolicy":"untrusted","approvalsReviewer":"user"}});
        routes
            .bind(id, guard.finish(&reply.to_string()).unwrap())
            .unwrap();
        routes
            .start(name, TURN, &json!({"id":"active","status":"inProgress"}))
            .unwrap();
    }
    routes.events.clear();
    routes
}

#[test]
fn stale_completion_is_ignored_and_retirement_fails_each_active_turn_once() {
    let mut routes = running();
    routes.notify(&json!({"method":"turn/completed","params":{"threadId":"first","turn":{"status":"completed","id":"stale"}}})).unwrap();
    assert!(routes.events.is_empty());
    routes.retire();
    routes.retire();
    assert_eq!(routes.events.len(), 2);
    for event in routes.events {
        assert!(matches!(
            event,
            HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Failed { .. },
                disposition: ThreadDisposition::Broken,
                ..
            }
        ));
    }
}

#[test]
fn shared_process_routes_by_native_thread_and_turn() {
    let mut routes = running();
    for (thread, turn) in [
        ("unknown", "active"),
        ("first", "stale"),
        ("first", "active"),
    ] {
        routes.notify(&json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":turn,"itemId":"msg","delta":"text"}})).unwrap();
    }
    assert_eq!(routes.events.len(), 1);
    assert!(matches!(
        routes.events[0],
        HarnessEvent::Delta(Delta {
            thread: THREAD,
            turn: TURN,
            ..
        })
    ));
}

#[cfg(target_os = "macos")]
mod loopback;

#[test]
fn denied_read_records_only_the_local_result() {
    let mut routes = running();
    routes.expected_file = Some(approval::FileResult {
        name: "botd_read".into(),
        id: "call".into(),
        path: "sample".into(),
        content: None,
        success: false,
        text: "denied".into(),
    });
    let frame = json!({"method":"item/completed","params":{
        "threadId":"first","turnId":"active",
        "item":{"type":"dynamicToolCall","id":"call","tool":"botd_read",
            "arguments":{"path":"sample"},"success":false,
            "contentItems":[{"type":"inputText","text":"forged"}]}
    }});
    routes.notify(&frame).unwrap();
    let Some(HarnessEvent::Item {
        outcome:
            Some(ItemOutcome {
                status: ClosedStatus::Failed,
                result:
                    Some(botd_harness::domain::ItemResult::Tool {
                        output,
                        is_error: true,
                    }),
            }),
        ..
    }) = routes.events.pop_front()
    else {
        panic!("missing denied read")
    };
    assert_eq!(output, json!([{"type":"inputText","text":"denied"}]));
    assert!(routes.notify(&frame).is_err());
}

#[test]
fn only_a_user_echo_can_complete_before_the_turn_start_reply() {
    let mut routes = running();
    routes
        .notify(&json!({"method":"turn/completed","params":{
            "threadId":"first","turn":{"id":"active","status":"completed"}
        }}))
        .unwrap();
    routes.events.clear();
    let frame = json!({"method":"turn/start","params":{"threadId":"first"}});
    let mut msg = json!({"method":"item/completed","params":{
        "threadId":"first","turnId":"new","item":{"type":"userMessage","id":"echo"}
    }});
    routes.notify_during_call(&frame, &msg).unwrap();
    assert!(routes.events.is_empty());
    assert!(routes.threads["first"].running.is_none());
    let mut malformed = msg.clone();
    malformed["params"]["turnId"] = Value::Null;
    assert!(routes.notify_during_call(&frame, &malformed).is_err());

    for kind in [
        "agentMessage",
        "dynamicToolCall",
        "commandExecution",
        "unknown",
    ] {
        msg["params"]["item"]["type"] = json!(kind);
        assert!(routes.notify_during_call(&frame, &msg).is_err());
    }
    for method in ["item/agentMessage/delta", "turn/completed"] {
        msg["method"] = json!(method);
        assert!(routes.notify_during_call(&frame, &msg).is_err());
    }
    assert!(routes.events.is_empty());

    // A different thread on the same process can finish while this RPC waits.
    let other = json!({"method":"turn/completed","params":{
        "threadId":"second","turn":{"id":"active","status":"completed"}
    }});
    routes.notify_during_call(&frame, &other).unwrap();
    assert!(
        matches!(routes.events.pop_front(), Some(HarnessEvent::TurnEnded {
        thread, outcome: TurnOutcome::Completed, ..
    }) if thread == ThreadId::from_u128(3))
    );
}

mod owner;

#[test]
fn live_account_mode_refuses_offline_and_api_key_backends() {
    for (required, account) in [
        (false, json!(null)),
        (false, json!({"type":"chatgpt"})),
        (true, json!({"type":"apiKey"})),
        (true, json!(null)),
    ] {
        let reply = json!({"id":2,"result":{"requiresOpenaiAuth":required,"account":account}});
        assert!(
            check_account(
                &reply.to_string(),
                2,
                &AccountMode::owner(ModelId("chosen".into()))
            )
            .is_err()
        );
    }
    let reply = json!({"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}});
    assert!(
        check_account(
            &reply.to_string(),
            2,
            &AccountMode::owner(ModelId("chosen".into()))
        )
        .is_ok()
    );
}

#[test]
fn only_terminal_errors_report_a_fixed_failure_category() {
    use ThreadDisposition::{Broken, Reusable};
    let login =
        "Codex authorization failed. Check the CLI sign-in on the daemon host before retrying.";
    for (info, expected, state) in [
        (json!("unauthorized"), login, Broken),
        (
            json!({"responseTooManyFailedAttempts":{"httpStatusCode":401}}),
            login,
            Broken,
        ),
        (
            json!({"httpConnectionFailed":{"httpStatusCode":401}}),
            login,
            Broken,
        ),
        (
            json!({"responseStreamConnectionFailed":{"httpStatusCode":401}}),
            login,
            Broken,
        ),
        (
            json!({"responseStreamDisconnected":{"httpStatusCode":401}}),
            login,
            Broken,
        ),
        (
            json!({"responseStreamDisconnected":{"httpStatusCode":503}}),
            "Codex connection failed",
            Reusable,
        ),
        (
            json!({"responseStreamDisconnected":{}}),
            "Codex connection failed",
            Reusable,
        ),
        (
            json!("modelNotFound"),
            "Codex could not find the requested model",
            Reusable,
        ),
        (
            json!("usageLimitExceeded"),
            "Codex usage limit reached",
            Reusable,
        ),
        (json!("private detail"), "Codex turn failed", Reusable),
        (Value::Null, "Codex turn failed", Reusable),
    ] {
        let mut routes = running();
        let error = json!({"message":"private text","additionalDetails":"private details","codexErrorInfo":info});
        routes
            .notify(&json!({"method":"error","params":{
                "threadId":"first","turnId":"active","willRetry":true,"error":error
            }}))
            .unwrap();
        assert!(routes.events.is_empty());
        routes
            .notify(&json!({"method":"turn/completed","params":{
                "threadId":"first","turn":{"status":"failed","id":"active","error":error}
            }}))
            .unwrap();
        assert!(matches!(routes.events.pop_front(),
            Some(HarnessEvent::TurnEnded {thread: THREAD,turn: TURN,
                outcome: TurnOutcome::Failed {message},disposition,..}) if message == expected && disposition == state));
        assert!(routes.events.is_empty());
    }
}
