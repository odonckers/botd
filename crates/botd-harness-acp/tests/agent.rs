//! The adapter driving a stand-in ACP agent that plays a script, as a real
//! child process in the ledger, through the harness traits. The rig is in
//! `support`.

mod support;

use support::*;

#[tokio::test]
async fn probe_says_ready_signed_out_or_not_installed() {
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    assert_eq!(
        rig.driver.probe().await,
        Probe::Ready {
            version: "1.2.3".to_owned()
        }
    );

    let signed_out = format!(
        "{}expect session/new\nreplyerr -32000 Sign in to Mistral\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![signed_out]).build().await;
    assert_eq!(
        rig.driver.probe().await,
        Probe::SignInRequired {
            version: "1.2.3".to_owned()
        }
    );
    // Not signed in, no session was seen, so no mode is known to exist.
    assert!(rig.driver.capabilities().permission_modes.is_empty());

    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    std::fs::remove_file(rig.dir.path().join("vibe-acp")).unwrap();
    assert_eq!(rig.driver.probe().await, Probe::NotInstalled);
}

#[tokio::test]
async fn capabilities_come_from_what_the_agent_says() {
    // Vibe lists three of its four modes: `smart-approve` is hidden.
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    let caps = rig.driver.capabilities();
    assert_eq!(
        caps.permission_modes.iter().copied().collect::<Vec<_>>(),
        [
            PermissionMode::ApprovalRequired,
            PermissionMode::AutoAcceptEdits,
            PermissionMode::FullAccess
        ]
    );
    assert_eq!(caps.enforcement, Enforcement::Native);
    for feature in [
        Feature::Resume,
        Feature::Interrupt,
        Feature::LiveModelSwitch,
        Feature::LivePermissionModeSwitch,
        Feature::CommandApproval,
    ] {
        assert!(caps.has(feature), "{feature:?}");
    }
    for feature in [Feature::Rollback, Feature::Fork, Feature::Compact] {
        assert!(!caps.has(feature), "{feature:?}");
    }

    // An agent with no modes asks before it acts; one with modes botd
    // cannot name offers botd nothing to select.
    let plain = format!(
        "{}expect session/new\nreply {{\"sessionId\":\"s\"}}\n",
        init("{}")
    );
    let rig = RigSpec::other(vec![plain]).build().await;
    let caps = rig.driver.capabilities();
    assert_eq!(
        caps.permission_modes.iter().copied().collect::<Vec<_>>(),
        [PermissionMode::ApprovalRequired]
    );
    assert_eq!(caps.enforcement, Enforcement::ClientBoundary);
    assert!(!caps.has(Feature::Resume));
    assert!(!caps.has(Feature::CommandApproval));
    assert_eq!(rig.args_of(1), ["acp"]);

    let modal = discovery(&vibe_session("s", "ask"));
    let rig = RigSpec::other(vec![modal]).build().await;
    assert!(rig.driver.capabilities().permission_modes.is_empty());
}

#[tokio::test]
async fn a_turn_streams_text_and_tool_calls_and_ends() {
    let session = format!(
        "{}{}{}{}{}{}{}",
        init(LOAD),
        format_args!(
            "expect session/new\nreply {}\n",
            vibe_session("sess-1", "ask")
        ),
        "expect session/prompt\n",
        text("Hello "),
        text("world"),
        update(
            &json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"cargo test","kind":"execute","status":"in_progress","rawInput":{"command":"cargo test"}})
        ),
        update(
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"ok"}}]})
        ),
    ) + END_TURN;
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    let native = runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    assert_eq!(native, NativeThreadRef("sess-1".to_owned()));
    runtime.start_turn(turn(ASK, "hi")).await.unwrap();
    let seen = until(&mut events, turn_ended).await;

    let contents: Vec<&HarnessContent> = seen
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Item { content, .. } => Some(content),
            _ => None,
        })
        .collect();
    assert_eq!(
        contents,
        [
            &HarnessContent::AssistantMessage {
                text: "Hello world".to_owned()
            },
            &HarnessContent::Command {
                command: "cargo test".to_owned()
            }
        ]
    );
    assert!(matches!(
        seen.first(),
        Some(HarnessEvent::TurnStarted { .. })
    ));
    assert!(
        seen.iter()
            .any(|e| matches!(e, HarnessEvent::ItemClosed { .. }))
    );
    assert!(matches!(
        seen.last(),
        Some(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
            disposition: ThreadDisposition::Reusable,
            ..
        })
    ));
    // The prompt carried the user's text as ACP says.
    let prompt = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["sessionId"], "sess-1");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "hi");
    runtime.close().await;
}

#[tokio::test]
async fn a_permission_request_round_trips_with_the_agents_option_ids() {
    let ask = json!({"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{
        "sessionId":"sess-1",
        "toolCall":{"toolCallId":"t1","title":"rm -rf target","kind":"execute"},
        "options":[
            {"optionId":"allow_once","name":"Allow once","kind":"allow_once"},
            {"optionId":"allow_session_exact","name":"Allow for this session","kind":"allow_always"},
            {"optionId":"reject_once","name":"Deny","kind":"reject_once"}]}});
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\nask {ask}\nexpectreply\n{END_TURN}",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "clean")).await.unwrap();
    let seen = until(&mut events, |e| {
        matches!(e, HarnessEvent::RequestOpened { .. })
    })
    .await;
    assert!(seen.iter().any(|e| matches!(e, HarnessEvent::CapabilitiesObserved { observation, .. }
        if observation.offered.is_err() && observation.provider.is_err()
        && observation.enforcement.as_ref().is_ok_and(|values| values.contains(&(botd_harness::domain::ToolKind::Shell, botd_harness::domain::ToolDecision::Asked))))));
    let Some(HarnessEvent::RequestOpened {
        request, details, ..
    }) = seen.last().cloned()
    else {
        panic!("{seen:?}");
    };
    let RequestDetails::Approval {
        options, summary, ..
    } = &details
    else {
        panic!("{details:?}");
    };
    assert_eq!(summary, "rm -rf target");
    assert_eq!(
        options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["allow_once", "allow_session_exact", "reject_once"]
    );
    // An option the agent did not offer is refused.
    let bad = runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "yes".to_owned(),
            },
        )
        .await;
    assert!(matches!(bad, Err(HarnessError::Failed(_))));
    runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "allow_session_exact".to_owned(),
            },
        )
        .await
        .unwrap();
    until(&mut events, turn_ended).await;
    let answer = rig
        .received()
        .into_iter()
        .find(|m| m["id"] == 900)
        .expect("the agent got an answer");
    assert_eq!(
        answer["result"],
        json!({"outcome":{"outcome":"selected","optionId":"allow_session_exact"}})
    );
    runtime.close().await;
}

#[tokio::test]
async fn an_interrupt_cancels_the_prompt_and_the_turn_ends_interrupted() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{}expect session/cancel\nreply {{\"stopReason\":\"cancelled\"}}\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
        text("working"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "long")).await.unwrap();
    until(&mut events, |e| matches!(e, HarnessEvent::Delta(_))).await;
    runtime
        .interrupt(THREAD, TURN, Duration::from_secs(10))
        .await
        .unwrap();
    let seen = until(&mut events, turn_ended).await;
    assert!(matches!(
        seen.last(),
        Some(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    let cancel = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/cancel")
        .unwrap();
    assert_eq!(cancel["params"]["sessionId"], "sess-1");
    assert!(cancel["id"].is_null(), "a cancel is a notification");
    runtime.close().await;
}

#[tokio::test]
async fn a_thread_resumes_with_session_load_and_the_recorded_id() {
    let session = format!(
        "{}expect session/load\nreply {{\"modes\":{{\"currentModeId\":\"ask\",\"availableModes\":[{{\"id\":\"ask\",\"name\":\"Ask\"}}]}}}}\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    let native = runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    assert_eq!(native, NativeThreadRef("sess-old".to_owned()));
    let load = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/load")
        .unwrap();
    assert_eq!(load["params"]["sessionId"], "sess-old");
    // Only the discovery opened a new session.
    let news = rig
        .received()
        .iter()
        .filter(|m| m["method"] == "session/new")
        .count();
    assert_eq!(news, 1);
    runtime.close().await;

    // An agent that only has `session/resume` is resumed with that.
    let caps = r#"{"loadSession":true,"sessionCapabilities":{"resume":{}}}"#;
    let session = format!("{}expect session/resume\nreply {{}}\n", init(caps));
    let rig = RigSpec::other(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    assert!(
        rig.received()
            .iter()
            .any(|m| m["method"] == "session/resume")
    );
}

#[tokio::test]
async fn a_tool_limit_is_refused_for_an_agent_botd_cannot_limit() {
    let plain = format!(
        "{}expect session/new\nreply {{\"sessionId\":\"s\"}}\n",
        init(LOAD)
    );
    let rig = RigSpec::other(vec![plain]).build().await;
    let Session { runtime, .. } = rig.open().await;
    let mut request = ensure(ASK, None);
    request.tools = [ToolKind::Read].into_iter().collect();
    let error = runtime.ensure_thread(request).await.unwrap_err();
    let HarnessError::Failed(why) = error else {
        panic!("{error:?}");
    };
    assert!(why.contains("cannot limit"), "{why}");
    // Only the discovery started the agent.
    assert!(!rig.dir.path().join("env.2").exists());
}

#[tokio::test]
async fn the_vibe_entry_sets_its_modes_tools_telemetry_and_home() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/set_mode\nreply {{}}\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let mut spec = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session]);
    // The user's own `VIBE_ENABLE_TELEMETRY=true` cannot win.
    spec.env = vec![
        ("VIBE_ENABLE_TELEMETRY", "true"),
        ("VIBE_ENABLED_TOOLS", "[]"),
    ];
    spec.home = Some("/home/me/.vibe-work");
    let rig = spec.build().await;
    let Session { runtime, .. } = rig.open().await;
    let mut request = ensure(PermissionMode::AutoAcceptEdits, None);
    request.tools = [ToolKind::Read, ToolKind::Shell].into_iter().collect();
    runtime.ensure_thread(request).await.unwrap();

    // The discovery and the session both ran with the profile's variables.
    for n in [1, 2] {
        let env = rig.env_of(n);
        assert_eq!(env["VIBE_ENABLE_TELEMETRY"], "false", "start {n}");
        assert_eq!(env["VIBE_HOME"], "/home/me/.vibe-work", "start {n}");
        assert!(!env.contains_key("CLAUDECODE"), "start {n}");
        assert!(!env.contains_key("CLAUDE_CODE_SESSION_ID"), "start {n}");
    }
    let limit: Vec<String> = serde_json::from_str(&rig.env_of(2)["VIBE_ENABLED_TOOLS"]).unwrap();
    assert_eq!(limit, ["read_file", "grep", "bash"]);
    // The discovery had no tool limit.
    assert_eq!(rig.env_of(1)["VIBE_ENABLED_TOOLS"], "[]");
    // The mode is Vibe's own id for botd's.
    let set = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/set_mode")
        .unwrap();
    assert_eq!(
        set["params"],
        json!({"sessionId":"sess-1","modeId":"accept-edits"})
    );
    runtime.close().await;
}

#[tokio::test]
async fn calls_the_agent_lacks_are_declined_or_unsupported() {
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    let steer = runtime
        .steer(botd_harness::SteerInput {
            thread: THREAD,
            turn: TURN,
            message: UserMessage {
                text: "more".to_owned(),
                attachments: vec![],
            },
        })
        .await;
    assert_eq!(steer, Err(HarnessError::SteerDeclined));
    assert_eq!(
        runtime.compact(THREAD).await,
        Err(HarnessError::Unsupported)
    );
    assert_eq!(
        runtime
            .rollback(THREAD, botd_harness::RollbackTarget::ThreadStart)
            .await,
        Err(HarnessError::Unsupported)
    );
    runtime.close().await;
}

#[tokio::test]
async fn a_signed_out_agent_fails_the_thread_with_sign_in_required() {
    let signed_out = format!(
        "{}expect session/new\nreplyerr -32000 Sign in to Mistral\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![signed_out]).build().await;
    let Session { runtime, events } = rig.open().await;
    let error = runtime.ensure_thread(ensure(ASK, None)).await.unwrap_err();
    assert_eq!(error, HarnessError::SignInRequired);
    runtime.close().await;
    drop(events);
}

fn limited(kinds: &[ToolKind]) -> EnsureThread {
    let mut request = ensure(ASK, None);
    request.tools = kinds.iter().copied().collect();
    request
}

fn failure(error: HarnessError) -> String {
    let HarnessError::Failed(why) = error else {
        panic!("{error:?}");
    };
    why
}

/// An agent profile file of Vibe's outranks the environment, so a limit botd
/// passes there would be silently ignored. The thread is refused instead.
#[tokio::test]
async fn a_tool_limit_is_refused_when_an_agent_file_sets_the_tools() {
    let home = tempfile::tempdir().unwrap();
    let mut spec = RigSpec::vibe(vec![
        discovery(&vibe_session("s", "ask")),
        discovery(&vibe_session("sess-1", "ask")),
    ]);
    spec.home = Some(home.path().to_str().unwrap());
    let rig = spec.build().await;
    let user_agents = home.path().join("agents");
    let project_agents = rig.dir.path().join(".vibe/agents");
    std::fs::create_dir_all(&user_agents).unwrap();
    std::fs::create_dir_all(&project_agents).unwrap();

    // Files that set no tools, or that Vibe cannot load, do not matter.
    std::fs::write(user_agents.join("ask.toml"), "description = \"x\"\n").unwrap();
    std::fs::write(user_agents.join("broken.toml"), "enabled_tools = [").unwrap();
    std::fs::write(user_agents.join("notes.txt"), "enabled_tools = []").unwrap();
    let Session { runtime, .. } = rig.open().await;
    runtime
        .ensure_thread(limited(&[ToolKind::Read]))
        .await
        .unwrap();
    runtime.close().await;

    for (dir, file, body) in [
        (&user_agents, "ask.toml", "enabled_tools = [\"bash\"]\n"),
        (
            &project_agents,
            "review.toml",
            "disabled_tools = [\"grep\"]\n",
        ),
    ] {
        std::fs::write(dir.join(file), body).unwrap();
        let Session { runtime, events } = rig.open().await;
        let why = failure(
            runtime
                .ensure_thread(limited(&[ToolKind::Read]))
                .await
                .unwrap_err(),
        );
        assert!(why.contains("ignore botd's tool limit"), "{why}");
        assert!(why.contains(file), "{why}");
        runtime.close().await;
        drop(events);
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    // Only the discovery and the one clean start ran the agent.
    assert!(!rig.dir.path().join("env.3").exists());

    // A thread with every tool has no limit to undo.
    std::fs::write(user_agents.join("ask.toml"), "enabled_tools = [\"bash\"]\n").unwrap();
    let Session { runtime, .. } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.close().await;
}

/// Vibe loads a project's config from a folder its own trust store trusts,
/// whatever botd decided. botd says untrusted: the session is refused.
#[tokio::test]
async fn a_project_vibe_trusts_but_botd_does_not_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let mut spec = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))]);
    spec.home = Some(home.path().to_str().unwrap());
    let rig = spec.build().await;
    let store = home.path().join("trusted_folders.toml");
    let project = rig.dir.path().canonicalize().unwrap();
    let parent = project.parent().unwrap();
    let write = |trusted: &[&std::path::Path], untrusted: &[&std::path::Path]| {
        let list = |paths: &[&std::path::Path]| {
            paths
                .iter()
                .map(|p| format!("{:?}", p.to_str().unwrap()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        std::fs::write(
            &store,
            format!(
                "trusted = [{}]\nuntrusted = [{}]\n",
                list(trusted),
                list(untrusted)
            ),
        )
        .unwrap();
    };

    // No store: nothing is trusted.
    assert!(rig.open_as(false).await.is_ok());

    // A parent Vibe trusts covers the project.
    write(&[parent], &[]);
    let why = failure(rig.open_as(false).await.err().expect("refused"));
    assert!(why.contains("botd does not trust this project"), "{why}");
    assert!(why.contains(parent.to_str().unwrap()), "{why}");
    assert!(why.contains("trusted_folders.toml"), "{why}");
    // botd trusts it too: nothing to say.
    assert!(rig.open_as(true).await.is_ok());

    // A closer decision of Vibe's own wins, as in Vibe.
    write(&[parent], &[&project]);
    assert!(rig.open_as(false).await.is_ok());
    write(&[&project], &[parent]);
    assert!(rig.open_as(false).await.is_err());

    // A store Vibe cannot read decides nothing.
    std::fs::write(&store, "trusted = 3").unwrap();
    assert!(rig.open_as(false).await.is_ok());
}

/// The next turn may start as soon as the engine sees a turn end. Its mark
/// must survive the end of the one before, or an interrupt of it is lost.
#[tokio::test]
async fn an_interrupt_of_the_turn_that_follows_one_still_cancels() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{END_TURN}expect session/prompt\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "one")).await.unwrap();
    until(&mut events, turn_ended).await;

    let mut second = turn(ASK, "two");
    second.turn = TurnId::from_u128(2);
    runtime.start_turn(second).await.unwrap();
    let interrupted = runtime
        .interrupt(THREAD, TurnId::from_u128(2), Duration::from_millis(700))
        .await;
    // The agent never answers the second prompt, so the wait times out; the
    // cancel is what must have been sent.
    assert_eq!(interrupted, Err(HarnessError::InterruptTimeout));
    assert!(
        rig.received()
            .iter()
            .any(|m| m["method"] == "session/cancel")
    );
    runtime.close().await;
}

/// The server waits for discovery before it opens its socket, so a silent
/// agent must not hold it for long.
#[tokio::test]
async fn a_silent_agent_holds_the_driver_for_ten_seconds_at_most() {
    let silent = "expect initialize\n".to_owned();
    let started = std::time::Instant::now();
    let rig = RigSpec::vibe(vec![silent]).build().await;
    assert!(started.elapsed() < Duration::from_secs(13));
    assert!(rig.driver.capabilities().permission_modes.is_empty());
}

#[tokio::test]
async fn botds_tool_endpoint_reaches_the_agent_as_an_mcp_server() {
    let endpoint = ToolEndpoint {
        url: "http://127.0.0.1:4100/mcp".to_owned(),
        token: "tok-secret".to_owned(),
    };
    let http = r#"{"loadSession":true,"mcpCapabilities":{"http":true}}"#;
    let session = format!(
        "{}expect session/new\nreply {}\n",
        init(http),
        vibe_session("sess-1", "ask")
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open_with(false, Some(endpoint.clone())).await.unwrap();
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    let opened = rig
        .received()
        .into_iter()
        .rfind(|m| m["method"] == "session/new")
        .unwrap();
    assert_eq!(
        opened["params"]["mcpServers"],
        json!([{
            "type": "http",
            "name": "botd",
            "url": "http://127.0.0.1:4100/mcp",
            "headers": [{"name": "Authorization", "value": "Bearer tok-secret"}],
        }])
    );
    assert!(rig.env_of(1).values().all(|v| !v.contains("tok-secret")));
    runtime.close().await;

    // An agent that cannot reach an HTTP MCP server gets no thread, rather
    // than a thread that silently lacks botd's tools.
    let session = init(LOAD);
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open_with(false, Some(endpoint)).await.unwrap();
    let refused = runtime.ensure_thread(ensure(ASK, None)).await.unwrap_err();
    assert!(refused.to_string().contains("HTTP MCP"), "{refused}");
}
