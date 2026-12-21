//! The adapter driving a stand-in pi that plays a script, as a real child
//! process in the ledger, through the harness traits. The rig is in
//! `support`.

mod support;

use support::*;

#[tokio::test]
async fn a_turn_streams_text_and_ends_when_pi_settles() {
    let script = format!(
        "{}{PROMPT_STARTED}{}",
        start("s-1"),
        run(&["Hel", "lo \u{2028} world"])
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = rig.open().await;
    let native = session.runtime.ensure_thread(ensure(None)).await.unwrap();
    assert_eq!(native, NativeThreadRef("s-1".to_owned()));
    session.runtime.start_turn(turn("hi")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;

    assert!(matches!(events[0], HarnessEvent::TurnStarted { turn, .. } if turn == TURN));
    let deltas: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Delta(d) => Some((d.channel, d.text.as_str())),
            _ => None,
        })
        .collect();
    // The separator inside a record is text, not a record boundary.
    assert_eq!(
        deltas,
        [
            (DeltaChannel::AssistantText, "Hel"),
            (DeltaChannel::AssistantText, "lo \u{2028} world")
        ]
    );
    let item = events.iter().find_map(|e| match e {
        HarnessEvent::Item {
            content, outcome, ..
        } => Some((content, outcome)),
        _ => None,
    });
    let Some((HarnessContent::AssistantMessage { text }, Some(outcome))) = item else {
        panic!("no message item in {events:?}");
    };
    assert_eq!(text, "Hello \u{2028} world");
    assert_eq!(outcome.status, ClosedStatus::Completed);
    // pi's `input` leaves out the cache, so botd's counts it in.
    let usage = events.iter().find_map(|e| match e {
        HarnessEvent::Usage { usage, .. } => Some(*usage),
        _ => None,
    });
    let usage = usage.expect("usage");
    assert_eq!(
        (
            usage.input_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.output_tokens
        ),
        (15, 3, 2, 5)
    );
    assert_eq!(
        ended(&events),
        (&TurnOutcome::Completed, ThreadDisposition::Reusable)
    );
    assert_eq!(rig.commands("prompt")[0]["message"], "hi");
    // `agent_end` did not end it: the turn ended at `agent_settled`, which
    // came after.
    let end = events.iter().position(turn_ended).unwrap();
    assert_eq!(end, events.len() - 1);
}

#[tokio::test]
async fn a_turn_does_not_end_at_agent_end_while_pi_goes_on() {
    let script = format!(
        "{}{PROMPT_STARTED}{}{}{}",
        start("s"),
        emit(&json!({"type":"agent_end","messages":[],"willRetry":true})),
        "sleep 300\n",
        run(&["done"]),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("hi")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, HarnessEvent::Item { content: HarnessContent::AssistantMessage { text }, .. } if text == "done"))
    );
}

#[tokio::test]
async fn commands_files_and_other_tools_become_items_that_close_with_their_results() {
    let call = |id: &str, name: &str, args: &Value| {
        emit(&json!({"type":"tool_execution_start","toolCallId":id,"toolName":name,"args":args}))
    };
    let end = |id: &str, name: &str, result: &Value, error: bool| {
        emit(
            &json!({"type":"tool_execution_end","toolCallId":id,"toolName":name,"result":result,"isError":error}),
        )
    };
    let script = format!(
        "{}{PROMPT_STARTED}{}{}{}{}{}{}{}{}{}{}",
        start("s"),
        emit(&json!({"type":"agent_start"})),
        emit(&json!({"type":"message_start","message":{"role":"assistant"}})),
        call("c1", "bash", &json!({"command":"echo hi"})),
        emit(
            &json!({"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"h"}]}})
        ),
        emit(
            &json!({"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"hi\n"}]}})
        ),
        end(
            "c1",
            "bash",
            &json!({"content":[{"type":"text","text":"hi\n"}],"structuredContent":{"exit_code":0}}),
            false
        ),
        call("c2", "write", &json!({"path":"new.txt","content":"x"}))
            + &end("c2", "write", &json!({"content":[]}), false),
        call("c3", "mcp__botd__ping", &json!({}))
            + &end(
                "c3",
                "mcp__botd__ping",
                &json!({"content":[{"type":"text","text":"boom"}]}),
                true
            ),
        // Left open when pi settles.
        call("c4", "edit", &json!({"path":"a.rs","edits":[]})),
        settled(true),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;

    let items: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Item { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        items[0],
        HarnessContent::Command {
            command: "echo hi".to_owned()
        }
    );
    let HarnessContent::FileChange { files } = &items[1] else {
        panic!("{items:?}")
    };
    // A file that does not exist yet is added.
    assert_eq!(
        (files[0].path.as_str(), files[0].change),
        ("new.txt", FileChangeKind::Add)
    );
    assert!(matches!(&items[2], HarnessContent::Tool { name, .. } if name == "mcp__botd__ping"));
    let HarnessContent::FileChange { files } = &items[3] else {
        panic!("{items:?}")
    };
    assert_eq!(files[0].change, FileChangeKind::Modify);

    // Output streams as the tool's own tail, whether pi's updates replace or
    // extend each other.
    let output: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Delta(d) if d.channel == DeltaChannel::CommandOutput => {
                Some(d.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(output, ["h", "i\n"]);

    let closes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::ItemClosed { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(closes[0].status, ClosedStatus::Completed);
    assert_eq!(
        closes[0].result,
        Some(ItemResult::Command {
            output: "hi\n".to_owned(),
            exit_code: Some(0)
        })
    );
    assert_eq!(closes[1].status, ClosedStatus::Completed);
    assert_eq!(closes[2].status, ClosedStatus::Failed);
    assert!(matches!(
        closes[2].result,
        Some(ItemResult::Tool { is_error: true, .. })
    ));
    // The edit that never finished is closed as interrupted before the end.
    assert_eq!(closes[3].status, ClosedStatus::Interrupted);
    assert_eq!(ended(&events).0, &TurnOutcome::Interrupted);
}

#[tokio::test]
async fn a_failed_model_call_fails_the_turn_with_pis_message() {
    let failed = format!(
        "{}{}{}",
        emit(&json!({"type":"message_start","message":{"role":"assistant"}})),
        emit(&json!({"type":"message_end","message":
            {"role":"assistant","content":[],"stopReason":"error","errorMessage":"529 overloaded","usage":usage(1, 0)}})),
        settled(false),
    );
    let script = format!("{}{PROMPT_STARTED}{failed}", start("s"));
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    assert_eq!(
        ended(&events),
        (
            &TurnOutcome::Failed {
                message: "529 overloaded".to_owned()
            },
            ThreadDisposition::Reusable
        )
    );
}

#[tokio::test]
async fn a_prompt_pi_refuses_for_want_of_a_key_is_a_sign_in_error() {
    let script = format!(
        "{}expect prompt\nreplyerr No API key found for the selected model.\n\nUse /login\n",
        start("s")
    );
    let rig = RigSpec::new(vec![script]).build();
    let session = started(&rig).await;
    let error = session.runtime.start_turn(turn("go")).await.unwrap_err();
    assert_eq!(error, HarnessError::SignInRequired);
}

#[tokio::test]
async fn a_prompt_an_extension_handled_ends_the_turn_at_once() {
    let script = format!(
        "{}expect prompt\nreply {{\"disposition\":\"handled\"}}\n",
        start("s")
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("/mine")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    assert_eq!(
        ended(&events),
        (&TurnOutcome::Completed, ThreadDisposition::Reusable)
    );
}

#[tokio::test]
async fn a_message_sent_while_a_turn_runs_steers_it() {
    let script = format!(
        "{}{PROMPT_STARTED}expect steer\nreply {{\"disposition\":\"queued\"}}\n{}",
        start("s"),
        run(&["ok"]),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    let steer = |turn, text: &str| SteerInput {
        thread: THREAD,
        turn,
        message: UserMessage {
            text: text.to_owned(),
            attachments: vec![],
        },
    };
    // No turn runs yet.
    assert_eq!(
        session.runtime.steer(steer(TURN, "too early")).await,
        Err(HarnessError::SteerDeclined)
    );
    session.runtime.start_turn(turn("go")).await.unwrap();
    session.runtime.steer(steer(TURN, "go left")).await.unwrap();
    let _ = until(&mut session.events, turn_ended).await;
    assert_eq!(rig.commands("steer")[0]["message"], "go left");
    assert_eq!(rig.commands("steer").len(), 1);
    assert_eq!(rig.driver.capabilities().steering, Steering::TextOnly);
}

#[tokio::test]
async fn an_interrupt_aborts_and_the_turn_ends_interrupted() {
    let script = format!(
        "{}{PROMPT_STARTED}{}expect clear_queue\nreply {{\"steering\":[],\"followUp\":[]}}\nexpect abort\n{}reply\n",
        start("s"),
        emit(&json!({"type":"agent_start"})),
        settled(true),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    // Nothing runs, so there is nothing to stop.
    session
        .runtime
        .interrupt(THREAD, TURN, Duration::from_secs(1))
        .await
        .unwrap();
    session.runtime.start_turn(turn("go")).await.unwrap();
    session
        .runtime
        .interrupt(THREAD, TURN, Duration::from_secs(10))
        .await
        .unwrap();
    let events = until(&mut session.events, turn_ended).await;
    assert_eq!(
        ended(&events),
        (&TurnOutcome::Interrupted, ThreadDisposition::Reusable)
    );
    let kinds: Vec<_> = rig
        .received()
        .iter()
        .map(|v| v["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds[kinds.len() - 2..], ["clear_queue", "abort"]);
}

#[tokio::test]
async fn an_interrupt_pi_never_confirms_times_out() {
    let script = format!(
        "{}{PROMPT_STARTED}expect clear_queue\nreply\nexpect abort\nreply\n",
        start("s"),
    );
    let rig = RigSpec::new(vec![script]).build();
    let session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    let error = session
        .runtime
        .interrupt(THREAD, TURN, Duration::from_millis(500))
        .await
        .unwrap_err();
    assert_eq!(error, HarnessError::InterruptTimeout);
}

#[tokio::test]
async fn a_model_and_its_thinking_level_are_set_by_name() {
    let script = format!(
        "{}expect set_model\nreply {{}}\nexpect set_thinking_level\nreply\n{PROMPT_STARTED}{}expect set_model\nreply {{}}\n",
        start("s"),
        run(&["a"]),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = rig.open().await;
    let mut request = ensure(None);
    request.model = ModelSelection {
        model: ModelId("mock/m2".to_owned()),
        options: BTreeMap::from([("thinking".to_owned(), "high".to_owned())]),
    };
    session
        .runtime
        .ensure_thread(request.clone())
        .await
        .unwrap();
    // The same selection is not sent again with the turn.
    let mut input = turn("go");
    input.model = request.model.clone();
    session.runtime.start_turn(input).await.unwrap();
    let _ = until(&mut session.events, turn_ended).await;
    // A bare id that one provider has is enough, and a change goes live.
    session
        .runtime
        .apply_model(THREAD, model("m1"))
        .await
        .unwrap();

    let set = rig.commands("set_model");
    assert_eq!(
        (set[0]["provider"].as_str(), set[0]["modelId"].as_str()),
        (Some("mock"), Some("m2"))
    );
    assert_eq!(set[1]["modelId"], "m1");
    assert_eq!(rig.commands("set_thinking_level")[0]["level"], "high");
}

#[tokio::test]
async fn a_model_pi_does_not_list_is_refused_with_what_it_lists() {
    let script = format!(
        "{}expect get_available_models\nreply {{\"models\":[{{\"id\":\"m1\",\"provider\":\"mock\"}}]}}\n",
        start("s")
    );
    let rig = RigSpec::new(vec![script]).build();
    let session = rig.open().await;
    let mut request = ensure(None);
    request.model = model("nope");
    let why = failure(session.runtime.ensure_thread(request).await.unwrap_err());
    assert!(
        why.contains("pi has no model `nope`") && why.contains("mock/m1"),
        "{why}"
    );

    // Two providers with one id need the provider named.
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig.open().await;
    let mut request = ensure(None);
    request.model = model("shared");
    let why = failure(session.runtime.ensure_thread(request).await.unwrap_err());
    assert!(why.contains("provider/shared"), "{why}");

    let mut selection = model("m1");
    selection
        .options
        .insert("effort".to_owned(), "x".to_owned());
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = started(&rig).await;
    let why = failure(
        session
            .runtime
            .apply_model(THREAD, selection)
            .await
            .unwrap_err(),
    );
    assert!(why.contains("no model option effort"), "{why}");
    let mut selection = model("m1");
    selection
        .options
        .insert("thinking".to_owned(), "loud".to_owned());
    let why = failure(
        session
            .runtime
            .apply_model(THREAD, selection)
            .await
            .unwrap_err(),
    );
    assert!(why.contains("not a pi thinking level"), "{why}");
}

#[tokio::test]
async fn compact_asks_pi_to_compact() {
    let script = format!(
        "{}expect compact\nreply {{\"summary\":\"s\"}}\n",
        start("s")
    );
    let rig = RigSpec::new(vec![script]).build();
    let session = started(&rig).await;
    session.runtime.compact(THREAD).await.unwrap();
    assert_eq!(rig.commands("compact").len(), 1);
}

#[tokio::test]
async fn a_thread_resumes_by_switching_to_the_session_file_of_the_recorded_id() {
    let script = format!(
        "{}expect switch_session\nreply {{\"cancelled\":false}}\nexpect get_state\nreply {{\"sessionId\":\"s-old\"}}\nexpect get_available_models\nreply {{\"models\":[]}}\n",
        "expect get_state\nreply {\"sessionId\":\"s-new\"}\n",
    );
    let rig = RigSpec::new(vec![script]).build();
    let sessions = rig.dir.path().join("data/pi-sessions/pi");
    std::fs::create_dir_all(&sessions).unwrap();
    let file = sessions.join("2026-12-18T10-00-00-000Z_s-old.jsonl");
    std::fs::write(&file, "{}\n").unwrap();
    // A file of another session whose name only ends the same way.
    std::fs::write(
        sessions.join("2026-12-18T10-00-00-000Z_not-s-old.jsonl"),
        "",
    )
    .unwrap();
    let session = rig.open().await;
    let native = session
        .runtime
        .ensure_thread(ensure(Some("s-old")))
        .await
        .unwrap();
    assert_eq!(native, NativeThreadRef("s-old".to_owned()));
    let switch = &rig.commands("switch_session")[0];
    assert_eq!(switch["sessionPath"], file.to_str().unwrap());
    assert!(
        rig.args_of(1)
            .windows(2)
            .any(|w| w[0] == "--session-dir" && w[1] == sessions.to_str().unwrap())
    );
    assert!(rig.driver.capabilities().has(Feature::Resume));
}

#[tokio::test]
async fn a_session_pi_never_stored_is_replaced_by_the_new_one() {
    // A thread whose first turn failed to start left no file behind.
    let rig = RigSpec::new(vec![start("s-fresh")]).build();
    let session = rig.open().await;
    let native = session
        .runtime
        .ensure_thread(ensure(Some("s-gone")))
        .await
        .unwrap();
    assert_eq!(native, NativeThreadRef("s-fresh".to_owned()));
    assert_eq!(rig.commands("switch_session"), Vec::<Value>::new());
}

#[tokio::test]
async fn a_resume_pi_lands_on_the_wrong_session_for_is_refused() {
    let script = "expect get_state\nreply {\"sessionId\":\"s-new\"}\nexpect switch_session\nreply {\"cancelled\":false}\nexpect get_state\nreply {\"sessionId\":\"other\"}\n".to_owned();
    let rig = RigSpec::new(vec![script]).build();
    let sessions = rig.dir.path().join("data/pi-sessions/pi");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("2026-12-18T10-00-00-000Z_s-old.jsonl"),
        "{}\n",
    )
    .unwrap();
    let session = rig.open().await;
    let why = failure(
        session
            .runtime
            .ensure_thread(ensure(Some("s-old")))
            .await
            .unwrap_err(),
    );
    assert!(why.contains("pi opened session other"), "{why}");
}

fn limited(kinds: &[ToolKind]) -> EnsureThread {
    EnsureThread {
        tools: kinds.iter().copied().collect(),
        ..ensure(None)
    }
}

#[tokio::test]
async fn tools_reach_pi_as_an_allowlist_of_exactly_the_kinds() {
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let args = rig.args_of(1);
    let list =
        |args: &[String]| args[args.iter().position(|a| a == "--tools").unwrap() + 1].clone();
    assert_eq!(list(&args), "read,grep,find,ls,edit,write,bash");
    // Extensions of the user's stay: nothing limits them but the allowlist.
    assert!(!args.contains(&"--no-extensions".to_owned()));
    assert!(args.contains(&"--no-mcp".to_owned()));

    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig.open().await;
    session
        .runtime
        .ensure_thread(limited(&[ToolKind::Read, ToolKind::Web]))
        .await
        .unwrap();
    let args = rig.args_of(1);
    // pi has no web tool, so the limit that allows it adds nothing.
    assert_eq!(list(&args), "read,grep,find,ls");
    // An extension could widen the set while it runs, so none loads.
    assert!(args.contains(&"--no-extensions".to_owned()));

    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig.open().await;
    session
        .runtime
        .ensure_thread(limited(&[ToolKind::Web]))
        .await
        .unwrap();
    assert!(rig.args_of(1).contains(&"--no-tools".to_owned()));
}

#[tokio::test]
async fn pi_runs_offline_with_its_folder_and_never_nested_in_another_pi() {
    let mut spec = RigSpec::new(vec![start("s")]);
    spec.home = Some("/home/me/.pi-work");
    spec.env = vec![("PI_OFFLINE", "0")];
    spec.configured = vec![("OPENAI_API_KEY", "sk-the-profile-key")];
    let rig = spec.build();
    let session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let env = rig.env_of(1);
    assert_eq!(env["PI_OFFLINE"], "1");
    assert_eq!(env["PI_CODING_AGENT_DIR"], "/home/me/.pi-work");
    assert!(!env.contains_key("PI_CODING_AGENT"));
    assert!(!env.contains_key("CLAUDECODE"));
    assert_eq!(env["OPENAI_API_KEY"], "sk-the-profile-key");
    // Credentials come through the environment, never the command line.
    assert!(
        rig.args_of(1)
            .iter()
            .all(|a| !a.contains("sk-the-profile-key"))
    );
}

#[tokio::test]
async fn a_project_botd_does_not_trust_is_not_approved() {
    for (trusted, approved) in [(false, false), (true, true)] {
        let rig = RigSpec::new(vec![start("s")]).build();
        let session = rig.open_with(trusted, None).await;
        session.runtime.ensure_thread(ensure(None)).await.unwrap();
        let args = rig.args_of(1);
        // Only a project botd trusts is left to pi's own trust decision, and
        // pi is never told to approve one.
        assert_eq!(
            !args.contains(&"--no-approve".to_owned()),
            approved,
            "{args:?}"
        );
        assert!(!args.contains(&"--approve".to_owned()));
    }
}

#[tokio::test]
async fn pi_offers_only_full_access_and_refuses_the_others() {
    let rig = RigSpec::new(vec![start("s")]).build();
    let caps = rig.driver.capabilities();
    assert_eq!(
        caps.permission_modes.iter().copied().collect::<Vec<_>>(),
        [FULL]
    );
    assert_eq!(caps.enforcement, Enforcement::Native);
    for feature in [
        Feature::Interrupt,
        Feature::Resume,
        Feature::LiveModelSwitch,
        Feature::Compact,
        Feature::McpTools,
    ] {
        assert!(caps.has(feature), "{feature:?}");
    }
    for feature in [
        Feature::Rollback,
        Feature::Fork,
        Feature::CommandApproval,
        Feature::LivePermissionModeSwitch,
        Feature::StructuredQuestions,
    ] {
        assert!(!caps.has(feature), "{feature:?}");
    }

    let session = rig.open().await;
    let mut request = ensure(None);
    request.permission_mode = PermissionMode::ApprovalRequired;
    let why = failure(session.runtime.ensure_thread(request).await.unwrap_err());
    assert!(why.contains("full_access"), "{why}");
    // Nothing was started for it.
    assert_eq!(rig.args_of(1), Vec::<String>::new());
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let mut input = turn("go");
    input.permission_mode = PermissionMode::Auto;
    assert!(failure(session.runtime.start_turn(input).await.unwrap_err()).contains("full_access"));
}

#[tokio::test]
async fn calls_pi_lacks_are_unsupported_and_no_request_ever_opens() {
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = started(&rig).await;
    assert_eq!(
        session
            .runtime
            .rollback(THREAD, RollbackTarget::ThreadStart)
            .await,
        Err(HarnessError::Unsupported)
    );
    assert_eq!(
        session
            .runtime
            .fork(ForkThread {
                source: THREAD,
                up_to: None,
                target: ThreadId::from_u128(8)
            })
            .await,
        Err(HarnessError::Unsupported)
    );
    assert!(
        session
            .runtime
            .answer(
                THREAD,
                RequestId::from_u128(1),
                RequestAnswer::Choose {
                    option: "x".to_owned()
                }
            )
            .await
            .is_err()
    );
    let mut input = turn("see");
    input.message.attachments = vec![botd_harness::domain::Attachment {
        hash: botd_harness::domain::ContentHash::from_sha256([0; 32]),
        name: "a.png".to_owned(),
        media_type: "image/png".to_owned(),
    }];
    assert!(failure(session.runtime.start_turn(input).await.unwrap_err()).contains("attachments"));
}

#[tokio::test]
async fn an_extension_dialog_is_dismissed_not_answered() {
    let script = format!(
        "{}{PROMPT_STARTED}{}expectraw\n{}",
        start("s"),
        emit(
            &json!({"type":"extension_ui_request","id":"d1","method":"select","title":"Allow?","options":["Allow","Block"]})
        ),
        run(&["ok"]),
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    let _ = until(&mut session.events, turn_ended).await;
    let reply = rig
        .received()
        .into_iter()
        .find(|v| v["type"] == "extension_ui_response")
        .expect("a reply");
    assert_eq!(
        reply,
        json!({"type":"extension_ui_response","id":"d1","cancelled":true})
    );
}

#[tokio::test]
async fn botds_tool_endpoint_reaches_pi_as_an_extension_with_the_token_in_a_private_file() {
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig
        .open_with(
            true,
            Some(ToolEndpoint {
                url: "http://127.0.0.1:4317/mcp".to_owned(),
                token: "thread-token-0123".to_owned(),
            }),
        )
        .await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let args = rig.args_of(1);
    // Only the extension botd wrote is loaded: no pi MCP support.
    let at = args.iter().position(|a| a == "-e").expect("an extension");
    assert_eq!(args.iter().filter(|a| *a == "-e").count(), 1);
    assert!(!args.iter().any(|a| a.contains("builtin")));
    let extension = PathBuf::from(&args[at + 1]);
    assert!(args.contains(&"--no-extensions".to_owned()));
    assert!(!args.contains(&"--no-mcp".to_owned()));
    assert!(args.contains(&"--tools".to_owned()));
    assert!(args.iter().any(|a| a.ends_with(",mcp__botd__*")));
    // The token is neither in pi's environment nor on a command line nor in
    // the extension: it is in a file of the private folder.
    assert!(
        rig.env_of(1)
            .values()
            .all(|v| !v.contains("thread-token-0123"))
    );
    assert!(args.iter().all(|a| !a.contains("thread-token-0123")));
    let source = std::fs::read_to_string(&extension).unwrap();
    assert!(source.contains("http://127.0.0.1:4317/mcp"));
    assert!(!source.contains("thread-token-0123"));
    let token = extension.with_file_name("token");
    assert_eq!(
        std::fs::read_to_string(&token).unwrap(),
        "thread-token-0123"
    );
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&extension), 0o600);
    assert_eq!(mode(&token), 0o600);
    assert_eq!(mode(extension.parent().unwrap()), 0o700);

    // It goes with the session.
    session.runtime.close().await;
    assert!(!extension.exists());

    // A thread with no endpoint has no extension, whatever the limit.
    let rig = RigSpec::new(vec![start("s")]).build();
    let session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let args = rig.args_of(1);
    assert!(args.contains(&"--no-mcp".to_owned()));
    assert!(!args.contains(&"-e".to_owned()));
}

#[tokio::test]
async fn pis_words_in_a_failure_are_redacted_like_the_rest_of_its_output() {
    let endpoint = || {
        Some(ToolEndpoint {
            url: "http://127.0.0.1:1/mcp".to_owned(),
            token: "thread-token-0123".to_owned(),
        })
    };
    // A refusal that echoes the token.
    let script = format!(
        "{}expect prompt\nreplyerr bad header Bearer thread-token-0123 and sk-the-profile-key\n",
        start("s")
    );
    let mut spec = RigSpec::new(vec![script]);
    spec.configured = vec![("OPENAI_API_KEY", "sk-the-profile-key")];
    let rig = spec.build();
    let session = rig.open_with(true, endpoint()).await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let why = failure(session.runtime.start_turn(turn("go")).await.unwrap_err());
    assert!(
        why.starts_with("pi refused: ") && why.contains("[redacted]"),
        "{why}"
    );
    assert!(
        !why.contains("thread-token-0123") && !why.contains("sk-the-profile-key"),
        "{why}"
    );

    // A process that dies with the token on its error output.
    let script = format!(
        "{}{PROMPT_STARTED}stderr fatal: sk-the-profile-key rejected\nexit 3\n",
        start("s")
    );
    let mut spec = RigSpec::new(vec![script]);
    spec.configured = vec![("OPENAI_API_KEY", "sk-the-profile-key")];
    let rig = spec.build();
    let mut session = rig.open_with(true, endpoint()).await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("go")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    let shown = format!("{events:?}");
    assert!(shown.contains("fatal: [redacted] rejected"), "{shown}");
    assert!(!shown.contains("sk-the-profile-key"), "{shown}");
}

#[tokio::test]
async fn a_response_whose_error_is_not_a_string_still_settles_its_call() {
    let script = format!(
        "{}expect prompt\nreplyraw {{\"success\":false,\"error\":{{\"code\":7,\"message\":\"nope\"}}}}\n",
        start("s")
    );
    let rig = RigSpec::new(vec![script]).build();
    let session = started(&rig).await;
    let why = failure(
        tokio::time::timeout(WAIT, session.runtime.start_turn(turn("go")))
            .await
            .expect("the call is answered")
            .unwrap_err(),
    );
    assert!(
        why.starts_with("pi refused: ") && why.contains("nope"),
        "{why}"
    );
}

#[tokio::test]
async fn secrets_in_pis_environment_are_redacted_from_what_a_command_prints() {
    let print = json!({"content":[{"type":"text","text":"TOKEN=thread-token-0123 KEY=sk-the-profile-key"}]});
    let script = format!(
        "{}{PROMPT_STARTED}{}{}{}",
        start("s"),
        emit(
            &json!({"type":"tool_execution_start","toolCallId":"c","toolName":"bash","args":{"command":"env | grep thread-token-0123"}})
        ),
        emit(
            &json!({"type":"tool_execution_end","toolCallId":"c","toolName":"bash","result":print,"isError":false})
        ),
        settled(false),
    );
    let mut spec = RigSpec::new(vec![script]);
    spec.configured = vec![("OPENAI_API_KEY", "sk-the-profile-key")];
    let rig = spec.build();
    let mut session = rig
        .open_with(
            true,
            Some(ToolEndpoint {
                url: "http://127.0.0.1:1/mcp".to_owned(),
                token: "thread-token-0123".to_owned(),
            }),
        )
        .await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("go")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    let shown = format!("{events:?}");
    assert!(
        !shown.contains("thread-token-0123") && !shown.contains("sk-the-profile-key"),
        "{shown}"
    );
    assert!(shown.contains("[redacted]"));
}

#[tokio::test]
async fn a_process_that_exits_mid_turn_fails_the_turn_and_breaks_the_thread() {
    let script = format!("{}{PROMPT_STARTED}exit 3\n", start("s"));
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    let events = until(&mut session.events, turn_ended).await;
    let (outcome, disposition) = ended(&events);
    assert!(matches!(outcome, TurnOutcome::Failed { .. }));
    assert_eq!(disposition, ThreadDisposition::Broken);
    // The channel ends after the turn is reported.
    let rest = tokio::time::timeout(WAIT, async {
        let mut rest = Vec::new();
        while let Some(event) = session.events.recv().await {
            rest.push(event);
        }
        rest
    })
    .await
    .expect("the channel closes");
    assert!(
        rest.iter().all(|e| matches!(e, HarnessEvent::Status(_))),
        "{rest:?}"
    );
}

#[tokio::test]
async fn closing_ends_the_open_turn_and_the_process() {
    let script = format!("{}{PROMPT_STARTED}", start("s"));
    let rig = RigSpec::new(vec![script]).build();
    let mut session = started(&rig).await;
    session.runtime.start_turn(turn("go")).await.unwrap();
    session.runtime.close().await;
    let events = until(&mut session.events, turn_ended).await;
    assert_eq!(ended(&events).0, &TurnOutcome::Interrupted);
}

#[tokio::test]
async fn a_session_never_started_closes_without_a_process() {
    let rig = RigSpec::new(vec![start("s")]).build();
    let mut session = rig.open().await;
    session.runtime.close().await;
    while session.events.recv().await.is_some() {}
    assert_eq!(rig.args_of(1), Vec::<String>::new());
}

#[tokio::test]
async fn probe_says_ready_signed_out_or_not_installed() {
    let version = "1.2.3\n".to_owned();
    let models = |list: &str| format!("expect get_available_models\nreply {{\"models\":{list}}}\n");
    let rig = RigSpec::new(vec![
        version.clone(),
        models("[{\"id\":\"m\",\"provider\":\"p\"}]"),
    ])
    .build();
    assert_eq!(
        rig.driver.probe().await,
        Probe::Ready {
            version: "1.2.3".to_owned()
        }
    );
    // The probe starts no extension, MCP server, tool or session.
    let args = rig.args_of(2);
    for flag in [
        "--no-session",
        "--no-extensions",
        "--no-mcp",
        "--no-tools",
        "--no-approve",
    ] {
        assert!(args.contains(&flag.to_owned()), "{flag} in {args:?}");
    }
    assert_eq!(rig.env_of(2)["PI_OFFLINE"], "1");

    let rig = RigSpec::new(vec![version.clone(), models("[]")]).build();
    assert_eq!(
        rig.driver.probe().await,
        Probe::SignInRequired {
            version: "1.2.3".to_owned()
        }
    );

    let rig = RigSpec::new(vec![version.clone(), "exit 1\n".to_owned()]).build();
    assert!(matches!(
        rig.driver.probe().await,
        Probe::UnsupportedVersion { .. }
    ));

    let rig = RigSpec::new(vec!["exit 1\n".to_owned()]).build();
    assert!(matches!(
        rig.driver.probe().await,
        Probe::UnsupportedVersion { .. }
    ));

    let rig = RigSpec::new(vec![version]).build();
    std::fs::remove_file(rig.dir.path().join("pi")).unwrap();
    assert_eq!(rig.driver.probe().await, Probe::NotInstalled);
}

#[tokio::test]
async fn a_silent_pi_holds_the_probe_for_ten_seconds_at_most() {
    let rig = RigSpec::new(vec!["1.2.3\n".to_owned(), "sleep 60000\n".to_owned()]).build();
    let started = std::time::Instant::now();
    assert!(matches!(
        rig.driver.probe().await,
        Probe::UnsupportedVersion { .. }
    ));
    assert!(
        started.elapsed() < Duration::from_secs(14),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn an_unlisted_model_between_turns_neither_sends_the_prompt_nor_loses_the_selection() {
    let set = "expect set_model\nreply {}\n";
    let refresh =
        "expect get_available_models\nreply {\"models\":[{\"id\":\"m2\",\"provider\":\"mock\"}]}\n";
    let script = format!(
        "{}{set}{PROMPT_STARTED}{}{set}{PROMPT_STARTED}{}{refresh}{PROMPT_STARTED}{}",
        start("retained"),
        run(&["one"]),
        run(&["two"]),
        run(&["three"])
    );
    let rig = RigSpec::new(vec![script]).build();
    assert!(
        rig.driver
            .capabilities()
            .features
            .contains(&Feature::LiveModelSwitch)
    );
    let mut session = rig.open().await;
    let native = session.runtime.ensure_thread(ensure(None)).await.unwrap();
    let input = |n, name: &str, text: &str| TurnInput {
        turn: TurnId::from_u128(n),
        model: model(name),
        ..turn(text)
    };

    for (n, name, text) in [
        (1, "mock/m1", "first"),
        (2, "mock/m2", "second"),
        (4, "mock/m2", "after refusal"),
    ] {
        if n == 4 {
            let error = session
                .runtime
                .start_turn(input(3, "mock/missing", "withheld"))
                .await
                .unwrap_err();
            assert!(failure(error).contains("pi has no model"));
        }
        session
            .runtime
            .start_turn(input(n, name, text))
            .await
            .unwrap();
        let events = until(&mut session.events, turn_ended).await;
        assert_eq!(
            ended(&events),
            (&TurnOutcome::Completed, ThreadDisposition::Reusable)
        );
        assert!(
            matches!(events.last(), Some(HarnessEvent::TurnEnded {turn,..}) if *turn == TurnId::from_u128(n))
        );
    }
    assert_eq!(
        session.runtime.ensure_thread(ensure(None)).await.unwrap(),
        native
    );
    session.runtime.close().await;
    let selections = rig.commands("set_model");
    assert_eq!(selections.len(), 2);
    for (command, expected) in selections.iter().zip(["m1", "m2"]) {
        assert_eq!(command["provider"], "mock");
        assert_eq!(command["modelId"], expected);
    }
    let prompts = rig.commands("prompt");
    let messages: Vec<_> = prompts
        .iter()
        .map(|p| p["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["first", "second", "after refusal"]);
    assert_eq!(rig.commands("get_available_models").len(), 2);
}
