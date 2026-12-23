use super::*;

const RESOLVED: &str =
    r#"{"method":"serverRequest/resolved","params":{"threadId":"thread-a","requestId":7}}"#;

fn frame(index: usize) -> &'static str {
    include_str!("frames.jsonl").lines().nth(index).unwrap()
}

fn value(index: usize) -> Value {
    serde_json::from_str(frame(index)).unwrap()
}

fn connect() -> Connection {
    let mut connection = resume_thread();
    assert!(connection.start_turn("turn-a"));
    connection
}

fn resume_thread() -> Connection {
    let (resume, request) = Resume::request(1, "thread-a").unwrap();
    assert_eq!(request, value(0));
    resume.finish(frame(1)).unwrap()
}

#[test]
fn resume_requires_explicitly_empty_environments() {
    for fields in [
        r#""environments":[{"environmentId":"local","cwd":"/fixture","runtimeWorkspaceRoots":["/fixture"]}],"#,
        "",
        r#""environments":null,"#,
        r#""environments":{},"#,
        r#""environments":[],"environments":[],"#,
    ] {
        let reply = frame(1).replace(r#""environments":[],"#, fields);
        let (resume, _) = Resume::request(1, "thread-a").unwrap();
        assert!(resume.finish(&reply).is_none(), "accepted {fields:?}");
    }
}

#[test]
fn resume_requires_exact_response_and_manual_review() {
    assert!(Resume::request(1, " ").is_none());
    for (path, drift) in [
        ("/id", json!("1")),
        ("/result/thread/id", json!("thread-b")),
        ("/result/approvalPolicy", json!("on-request")),
        ("/result/approvalsReviewer", json!("auto_review")),
        ("/result/sandbox/type", json!("dangerFullAccess")),
        ("/result/sandbox/networkAccess", json!(true)),
    ] {
        for bad in [drift, Value::Null] {
            let mut reply = value(1);
            *reply.pointer_mut(path).unwrap() = bad;
            assert!(
                Resume::request(1, "thread-a")
                    .unwrap()
                    .0
                    .finish(&reply.to_string())
                    .is_none(),
                "{path}"
            );
        }
    }
    for bad in [
        r#"{"id":1,"error":{"code":-1,"message":"missing"}}"#.to_owned(),
        frame(1).replace("\"result\":", "\"error\":null,\"result\":"),
        frame(1).replace(r#""id":"thread-a""#, r#""id":"other","id":"thread-a""#),
    ] {
        assert!(
            Resume::request(1, "thread-a")
                .unwrap()
                .0
                .finish(&bad)
                .is_none()
        );
    }
}

#[test]
fn identical_commands_and_sandbox_retry_each_need_a_fresh_decision() {
    let mut connection = connect();
    let mut previous = None;
    for (index, decision) in [
        (2, Decision::Accept),
        (4, Decision::Decline),
        (6, Decision::Cancel),
    ] {
        let prompt = connection.receive(frame(index)).unwrap();
        assert_eq!(prompt.params.command, "ls");
        if let Some(old) = previous {
            assert!(connection.answer(&old, Decision::Accept).is_none());
        }
        assert_eq!(
            connection.answer(&prompt, decision).unwrap(),
            value(index + 1)
        );
        assert!(connection.answer(&prompt, Decision::Accept).is_none());
        previous = Some(prompt);
    }
    assert!(connection.receive(frame(2)).is_none());
}

#[test]
fn reconnect_invalidates_even_an_identical_pending_prompt() {
    let old = connect().receive(frame(2)).unwrap();
    let mut connection = connect();
    let current = connection.receive(frame(2)).unwrap();
    assert!(connection.answer(&old, Decision::Accept).is_none());
    assert_eq!(
        connection.answer(&current, Decision::Decline),
        Some(json!({"id":7,"result":{"decision":"decline"}}))
    );
}

#[test]
fn ambiguous_requests_invalidate_pending_decisions() {
    let mut connection = connect();
    let first = connection.receive(frame(2)).unwrap();
    assert!(connection.receive(frame(6)).is_none());
    assert!(connection.answer(&first, Decision::Accept).is_none());
    for replay in [
        frame(2).replace("\"id\":7", "\"id\":99"),
        frame(6).replace("\"id\":8", "\"id\":7"),
    ] {
        let mut connection = connect();
        let prompt = connection.receive(frame(2)).unwrap();
        connection.answer(&prompt, Decision::Accept).unwrap();
        assert!(connection.receive(&replay).is_none());
    }
}

#[test]
fn malformed_or_unsupported_frames_cannot_prompt() {
    for key in ["threadId", "turnId", "itemId", "command", "startedAtMs"] {
        let mut request = value(2);
        request["params"].as_object_mut().unwrap().remove(key);
        assert!(connect().receive(&request.to_string()).is_none());
    }
    for (key, bad) in [
        ("threadId", json!("other")),
        ("turnId", json!("other")),
        ("itemId", json!("")),
        ("command", json!(" ")),
        ("command", json!("unknown")),
        ("command", Value::Null),
        ("approvalId", json!(" ")),
        ("kind", json!("writeStdin")),
        ("kind", json!("humanCommand")),
        ("networkApprovalContext", json!({})),
        ("proposedExecpolicyAmendment", json!(["ls"])),
        ("commandActions", json!([{"type":"unknown","command":"ls"}])),
    ] {
        let mut request = value(2);
        request["params"][key] = bad;
        assert!(connect().receive(&request.to_string()).is_none(), "{key}");
    }
    for bad in [
        "{".to_owned(),
        json!([7,value(2)["method"],value(2)["params"]]).to_string(),
        json!({"id":7,"method":value(2)["method"],"params":["thread-a","turn-a","item-a",null,"ls","command",10,null,null]}).to_string(),
        frame(2).replace("commandExecution", "fileChange"),
        frame(2).replace("\"id\":7", "\"id\":7.1"),
        frame(2).replace("\"id\":7", "\"id\":8,\"id\":7"),
        frame(2).replace("\"command\":", r#""command":"other","command":"#),
        frame(2).replace("\"params\":", "\"result\":{},\"params\":"),
    ] {
        assert!(connect().receive(&bad).is_none());
    }
}

#[test]
fn reconnect_requires_a_matching_resume_reply_before_approvals() {
    let (resume, mut request) = Resume::request(2, "thread-a").unwrap();
    assert_eq!(request["id"], 2);
    request["id"] = json!(1);
    assert_eq!(request, value(0));
    assert!(resume.finish(frame(1)).is_none());

    let mut reply = value(1);
    reply["id"] = json!(2);
    let (resume, _) = Resume::request(2, "thread-a").unwrap();
    let mut connection = resume.finish(&reply.to_string()).unwrap();
    assert!(connection.start_turn("turn-a"));
    let prompt = connection.receive(frame(2)).unwrap();
    assert!(connection.receive(RESOLVED).is_none());
    assert!(connection.answer(&prompt, Decision::Accept).is_none());
}

#[test]
fn request_cannot_select_a_different_turn() {
    let mut connection = connect();
    let other = frame(2).replace("turn-a", "turn-b");
    assert!(connection.receive(&other).is_none());
}

#[test]
fn approvals_require_an_active_turn() {
    assert!(resume_thread().receive(frame(2)).is_none());
    assert!(!resume_thread().start_turn(" "));
    let mut connection = connect();
    let old = connection.receive(frame(2)).unwrap();
    connection.end_turn();
    assert!(connection.answer(&old, Decision::Accept).is_none());
    assert!(connection.receive(frame(4)).is_none());
}

#[test]
fn a_late_answer_cannot_settle_the_next_turn() {
    let mut connection = connect();
    let old = connection.receive(frame(2)).unwrap();
    connection.end_turn();
    assert!(connection.start_turn("turn-b"));
    let next = connection
        .receive(&frame(4).replace("turn-a", "turn-b"))
        .unwrap();
    assert!(connection.answer(&old, Decision::Accept).is_none());
    assert_eq!(connection.answer(&next, Decision::Decline), Some(value(5)));
    connection.end_turn();
    assert!(!connection.start_turn("turn-a"));
}

#[test]
fn disconnect_is_terminal_even_when_retained() {
    let mut connection = connect();
    let old = connection.receive(frame(2)).unwrap();
    connection.disconnect();
    assert!(connection.answer(&old, Decision::Accept).is_none());
    connection.end_turn();
    assert!(!connection.start_turn("turn-b"));
    assert!(connection.receive(frame(4)).is_none());
}

#[test]
fn withdrawal_retires_only_the_matching_prompt() {
    let mut connection = connect();
    let old = connection.receive(frame(2)).unwrap();
    assert!(connection.receive(RESOLVED).is_none());
    assert!(connection.answer(&old, Decision::Accept).is_none());
    let next = connection.receive(frame(4)).unwrap();
    assert!(connection.answer(&old, Decision::Accept).is_none());
    assert_eq!(connection.answer(&next, Decision::Decline), Some(value(5)));
}

#[test]
fn ambiguous_withdrawals_fail_closed() {
    for bad in [
        RESOLVED.replace("thread-a", "thread-b"),
        RESOLVED.replace(":7", r#":"7""#),
        RESOLVED.replace(":7", r#":7,"extension":null"#),
    ] {
        let mut connection = connect();
        let old = connection.receive(frame(2)).unwrap();
        assert!(connection.receive(&bad).is_none());
        assert!(connection.answer(&old, Decision::Accept).is_none());
        assert!(connection.receive(frame(4)).is_none());
    }
}

#[test]
fn request_ids_cannot_be_recycled_across_turns() {
    let mut connection = connect();
    let old = connection.receive(frame(2)).unwrap();
    connection.end_turn();
    assert!(connection.start_turn("turn-b"));
    assert!(
        connection
            .receive(&frame(2).replace("turn-a", "turn-b"))
            .is_none()
    );
    assert!(connection.answer(&old, Decision::Accept).is_none());
}

mod restart;

#[test]
fn explicit_choices_restrict_the_answer_and_require_local_scope() {
    let mut msg = value(2);
    msg["params"]["environmentId"] = json!("local");
    msg["params"]["availableDecisions"] = json!(["decline", "cancel"]);
    let mut connection = connect();
    let prompt = connection.receive(&msg.to_string()).unwrap();
    assert!(connection.answer(&prompt, Decision::Accept).is_none());
    assert_eq!(
        connection.answer(&prompt, Decision::Decline).unwrap()["result"]["decision"],
        "decline"
    );
    for (key, bad) in [
        ("environmentId", json!("remote")),
        ("availableDecisions", json!(["accept"])),
        ("availableDecisions", json!(["accept", "accept", "cancel"])),
        (
            "availableDecisions",
            json!(["cancel", "approveUnknownScope"]),
        ),
        ("proposedExecpolicyAmendment", json!(["different"])),
        ("additionalPermissions", json!({"network":{"enabled":true}})),
    ] {
        let mut rejected = msg.clone();
        rejected["params"][key] = bad;
        assert!(connect().receive(&rejected.to_string()).is_none());
    }
}

fn workspace_reply() -> Value {
    let mut reply = value(1);
    reply["result"]["runtimeWorkspaceRoots"] = json!(["/fixture"]);
    reply["result"]["thread"]["environments"] =
        json!([{"environmentId":"local","cwd":"/fixture","runtimeWorkspaceRoots":["/fixture"]}]);
    reply
}

fn pinned(reply: &Value) -> Option<Connection> {
    let (resume, _) = Resume::request(1, "thread-a")?;
    resume.finish_at(&reply.to_string(), Some("/fixture"))
}

#[test]
fn command_workspace_is_exact_on_create_and_resume() {
    let reply = workspace_reply();
    assert!(pinned(&reply).is_some());
    for (path, drift) in [
        ("/result/cwd", json!("/another")),
        ("/result/runtimeWorkspaceRoots", json!(["/another"])),
        ("/result/thread/cwd", json!("/another")),
        ("/result/thread/environments", json!([])),
        (
            "/result/thread/environments/0/environmentId",
            json!("remote"),
        ),
        ("/result/thread/environments/0/cwd", json!("/other")),
        (
            "/result/thread/environments/0/runtimeWorkspaceRoots",
            json!(["/fixture", "/other"]),
        ),
        ("/result/approvalPolicy", json!("on-request")),
        ("/result/sandbox/networkAccess", json!(true)),
    ] {
        for bad in [drift, Value::Null] {
            let mut wrong = reply.clone();
            *wrong.pointer_mut(path).unwrap() = bad;
            assert!(pinned(&wrong).is_none(), "{path}");
        }
    }
}

#[test]
fn a_bound_command_rejects_missing_or_substituted_workspace_evidence() {
    let mut prompt = value(2);
    prompt["params"]["environmentId"] = json!("local");
    prompt["params"]["availableDecisions"] = json!(["accept", "cancel"]);
    let receive = |attempt: &Value| {
        let mut connection = pinned(&workspace_reply()).unwrap();
        assert!(connection.start_turn("turn-a"));
        connection.receive(&attempt.to_string()).is_some()
    };
    assert!(receive(&prompt));
    assert!(!receive(&value(2)));
    for (key, value) in [
        ("cwd", json!("/fixture/other")),
        ("cwd", Value::Null),
        ("environmentId", json!("remote")),
        ("environmentId", Value::Null),
    ] {
        let mut other = prompt.clone();
        other["params"][key] = value;
        assert!(!receive(&other));
    }
}
