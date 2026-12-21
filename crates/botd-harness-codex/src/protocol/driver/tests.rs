use super::*;

const THREAD: ThreadId = ThreadId::from_u128(1);
const TURN: TurnId = TurnId::from_u128(2);

#[test]
fn sign_in_is_never_started_automatically() {
    let frame = json!({"id":2,"result":{"requiresOpenaiAuth":true,"account":null}});
    assert!(matches!(
        check_account(&frame.to_string(), 2),
        Err(HarnessError::SignInRequired)
    ));
    let unexpected =
        json!({"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}});
    assert!(check_account(&unexpected.to_string(), 2).is_err());
}

fn running() -> Routes {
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
