use std::sync::Arc;

use botd_domain::{DecisionId, TaskId, ThreadId, TurnId};
use serde_json::json;
use uuid::Uuid;

use super::caller::CallKey;
use super::{AgentTool, Audience, Tokens, ToolError, create, read, worker};
use crate::EngineError;

#[test]
fn a_token_works_until_its_grant_is_dropped() {
    let tokens = Arc::new(Tokens::default());
    let thread = ThreadId::from_uuid(Uuid::now_v7());
    let grant = tokens.grant(thread);
    let other = tokens.grant(ThreadId::from_uuid(Uuid::now_v7()));
    assert_ne!(grant.token(), other.token());
    assert_eq!(tokens.thread(grant.token()), Some(thread));
    let token = grant.token().to_owned();
    drop(grant);
    assert_eq!(tokens.thread(&token), None);
    assert!(tokens.thread("nope").is_none());
}

#[test]
fn a_worker_is_offered_only_the_tools_it_may_call() {
    let worker = Audience::Worker(TaskId::from_uuid(Uuid::now_v7()));
    assert_eq!(
        worker.tools().collect::<Vec<_>>(),
        [
            AgentTool::StartWorker,
            AgentTool::MessageThread,
            AgentTool::RaiseDecision,
            AgentTool::WithdrawDecision
        ]
    );
    // `configure`, `start_session` and `list_sessions` are for a bot's `botd`
    // calls from its shell, not endpoint tools.
    for tool in [
        AgentTool::Configure,
        AgentTool::StartSession,
        AgentTool::ListSessions,
        AgentTool::ReadSession,
        AgentTool::MessageSession,
        AgentTool::StopSession,
    ] {
        assert!(!Audience::Bot.tools().any(|offered| offered == tool));
    }
    assert_eq!(
        Audience::Bot.tools().count(),
        AgentTool::ALL.len() - 6,
        "every other tool is offered to a bot"
    );
    for tool in AgentTool::ALL.into_iter().filter(|tool| tool.on_endpoint()) {
        assert_eq!(AgentTool::named(tool.name()), Some(tool));
    }
    assert_eq!(AgentTool::named("configure"), None);
    assert_eq!(AgentTool::named("start_session"), None);
    assert_eq!(AgentTool::named("rm"), None);
}

#[test]
fn every_tool_that_reaches_a_bot_is_for_the_bots_own_thread() {
    let worker = Audience::Worker(TaskId::from_uuid(Uuid::now_v7()));
    for tool in [
        AgentTool::ListBots,
        AgentTool::MessageBot,
        AgentTool::HandOffTask,
        AgentTool::Escalate,
        AgentTool::CreateBot,
    ] {
        assert!(!worker.allows(tool), "{tool:?}");
    }
}

#[test]
fn a_tools_arguments_are_described_by_the_struct_that_reads_them() {
    let required = |tool: AgentTool| {
        let schema = tool.input_schema();
        assert_eq!(schema["type"], "object", "{tool:?}");
        assert!(schema.get("$schema").is_none(), "{tool:?}");
        let mut required: Vec<String> = schema["required"]
            .as_array()
            .map(|r| {
                r.iter()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        required.sort();
        let mut properties: Vec<String> = schema["properties"]
            .as_object()
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default();
        properties.sort();
        (required, properties)
    };
    assert_eq!(
        required(AgentTool::StartWorker),
        (
            vec!["prompt".to_owned()],
            vec![
                "permission_mode".to_owned(),
                "preset".to_owned(),
                "prompt".to_owned(),
                "task".to_owned(),
                "title".to_owned()
            ]
        )
    );
    assert_eq!(
        required(AgentTool::ReportTask).0,
        ["report", "task", "text"]
    );
    assert_eq!(required(AgentTool::MessageThread).0, ["text", "thread"]);
    assert_eq!(
        required(AgentTool::CreateSubtask).0,
        ["brief", "parent", "title"]
    );
    let report = AgentTool::ReportTask.input_schema();
    assert_eq!(
        report["properties"]["report"]["enum"],
        json!(["status", "done", "failed"])
    );
}

#[test]
fn arguments_that_do_not_fit_say_which_tool_and_why() {
    let nothing = read::<worker::MessageThread>(AgentTool::MessageThread, None);
    let Err(ToolError::Refused(why)) = nothing else {
        panic!("no arguments for a tool that needs some");
    };
    assert!(
        why.contains("message_thread") && why.contains("thread"),
        "{why}"
    );
    let Err(ToolError::Refused(why)) =
        read::<worker::MessageThread>(AgentTool::MessageThread, Some(json!("text")))
    else {
        panic!("arguments that are not an object");
    };
    assert_eq!(why, "The arguments must be an object.");
    let args = read::<worker::StartWorker>(
        AgentTool::StartWorker,
        Some(json!({"prompt": "go", "unknown": 1, "title": null})),
    );
    assert!(args.is_ok_and(|a| a.prompt == "go" && a.title.is_none()));
}

#[test]
fn what_failed_is_not_what_the_agent_reads() {
    let error = ToolError::from(EngineError::Refused("/home/user/secret/path".to_owned()));
    assert!(!error.to_string().contains("secret"));
}

#[test]
fn the_values_of_a_new_bots_file_are_read_by_the_rule_of_their_config_key() {
    let call = |arguments| read::<create::CreateBot>(AgentTool::CreateBot, Some(arguments));
    let Err(ToolError::Refused(why)) = call(json!({"name": "Not A Name", "instructions": "x"}))
    else {
        panic!("a name the loader would refuse");
    };
    assert!(why.contains("create_bot") && why.contains("name"), "{why}");
    let Err(ToolError::Refused(why)) = call(json!({
        "name": "scribe",
        "instructions": "x",
        "access": {"oversee": "everyone"}
    })) else {
        panic!("a value of a choice key that is not one of its values");
    };
    assert!(why.contains("not one of"), "{why}");
    let Err(ToolError::Refused(why)) = call(json!({
        "name": "scribe",
        "instructions": "x",
        "access": {"talk_to": ["self"]}
    })) else {
        panic!("`self` names no bot to talk to");
    };
    assert!(why.contains("self"), "{why}");
    assert!(
        call(json!({
            "name": "scribe",
            "instructions": "x",
            "access": {"talk_to": ["peers", "ops"], "oversee": "reports", "ask_before": ["message_bot"]}
        }))
        .is_ok()
    );
}

#[test]
fn the_arguments_of_create_bot_list_the_values_a_choice_key_takes() {
    let schema = AgentTool::CreateBot.input_schema();
    let oversee = &schema["properties"]["access"]["properties"]["oversee"];
    let text = oversee.to_string();
    for value in ["none", "reports", "team"] {
        assert!(text.contains(value), "{text}");
    }
}

#[test]
fn a_call_the_person_approved_makes_the_same_ids_each_time_it_is_tried() {
    let thread = ThreadId::from_u128(0x7);
    let approved = CallKey::Approved(DecisionId::from_uuid(Uuid::now_v7()));
    let another = CallKey::Approved(DecisionId::from_uuid(Uuid::now_v7()));
    for what in ["worker", "turn", "prompt", "fact"] {
        assert_eq!(approved.mint(what), approved.mint(what), "{what}");
        assert_ne!(approved.mint(what), another.mint(what), "{what}");
    }
    // What it makes is told apart by what it is, so the worker's thread is
    // not its first turn.
    assert_ne!(approved.mint("worker"), approved.mint("turn"));
    // A try that ends where the first began is the one call.
    assert_eq!(
        approved.source(thread, &[b"start_worker"]),
        approved.source(thread, &[b"anything"])
    );

    // A call a turn makes is new each time it makes something, so two
    // workers asked for in one turn are two.
    let turn = CallKey::Turn(TurnId::from_uuid(Uuid::now_v7()));
    assert_ne!(turn.mint("worker"), turn.mint("worker"));
    // And is one call by what it says and where: parts do not run together.
    assert_eq!(
        turn.source(thread, &[b"ab", b"c"]),
        turn.source(thread, &[b"ab", b"c"])
    );
    assert_ne!(
        turn.source(thread, &[b"ab", b"c"]),
        turn.source(thread, &[b"a", b"bc"])
    );
    let next = CallKey::Turn(TurnId::from_uuid(Uuid::now_v7()));
    assert_ne!(turn.source(thread, &[b"ab"]), next.source(thread, &[b"ab"]));
}
