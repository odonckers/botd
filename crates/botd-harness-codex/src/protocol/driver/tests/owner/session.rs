//! Drive the session interface without the network, a login or a real CLI.
use super::*;

const SCRIPT: &str = r#"set -eu
read -r hello
echo '{"id":1,"result":{"userAgent":"botd/0.179.0"}}'
read -r initialized
read -r account
case "$account" in
  *'"account/read"'*'"refreshToken":false'*) ;;
  *) exit 1 ;;
esac
echo '{"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}}'
read -r settings
case "$settings" in *'"config/read"'*'"includeLayers":false'*) ;; *) exit 1 ;; esac
echo '{"id":3,"result":{"config":{"features":{"shell_tool":false,"view_image":false,"goals":false,"image_generation":false,"multi_agent":false,"multi_agent_v2":false,"unified_exec":false,"apps":false,"plugins":false,"hooks":false,"computer_use":false,"skill_mcp_dependency_install":false,"remote_plugin":false,"code_mode":false,"code_mode_host":false,"external_agent_memory_import":false},"model_provider":"openai","web_search":"disabled","analytics":{"enabled":false},"mcp_servers":{},"model_providers":{},"openai_base_url":null,"notify":null}}}'
read -r thread
case "$thread" in
  *baseInstructions*|*developerInstructions*|*dynamicTools*) exit 1 ;;
esac
for required in '"thread/start"' '"model":"selected"' '"ephemeral":true' '"modelProvider":"openai"' '"environments":[]' '"selectedCapabilityRoots":[]'; do
  case "$thread" in *"$required"*) ;; *) exit 1 ;; esac
done
printf '{"id":4,"result":{"model":"selected","modelProvider":"openai","cwd":"%s","thread":{"id":"thread-a","ephemeral":true,"modelProvider":"openai","cwd":"%s","environments":[]},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}\n' "$PWD" "$PWD"
read -r turn
case "$turn" in *'"turn/start"'*'BOTD_SMOKE_OK'*) ;; *) exit 1 ;; esac
echo '{"id":5,"result":{"turn":{"id":"turn-a","status":"inProgress"}}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"BOTD_"}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"item","delta":"SMOKE_OK"}}'
echo '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","id":"item","text":"BOTD_SMOKE_OK"}}}'
echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"completed"}}}'
read -r eof"#;

fn driver(ledger: &Arc<ProcessLedger>, cwd: PathBuf, script: &'static str) -> runtime::Driver {
    let mut launch = Restricted::scripted(ledger.clone(), cwd, script);
    launch.command_limit = None;
    launch.account = AccountMode::owner(ModelId("selected".into()));
    runtime::Driver::new(ProfileId("owner".into()), Arc::new(launch))
}

#[tokio::test]
async fn owner_session_enforces_its_profile_before_sending() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let ledger = ProcessLedger::open(&cwd, ServerInstanceId::random()).unwrap();
    let driver = driver(&ledger, cwd.clone(), SCRIPT);
    assert!(!driver.capabilities().features.contains(&Feature::Resume));
    assert!(matches!(
        driver.open_session(request(cwd.join("other"))).await,
        Err(HarnessError::Unsupported)
    ));
    let mut trusted = request(cwd.clone());
    trusted.trusted = true;
    assert!(matches!(
        driver.open_session(trusted).await,
        Err(HarnessError::Unsupported)
    ));
    assert_eq!(ledger.entries().unwrap().len(), 0);

    let mut session = driver.open_session(request(cwd.clone())).await.unwrap();
    let mut sibling = request(cwd);
    sibling.thread = ThreadId::from_u128(3);
    assert!(matches!(
        driver.open_session(sibling).await,
        Err(HarnessError::ThreadInUse)
    ));

    let mut resume = ensure("selected");
    resume.resume = Some(NativeThreadRef("foreign-thread".into()));
    for bad in [resume, ensure("other")] {
        assert!(matches!(
            session.runtime.ensure_thread(bad).await,
            Err(HarnessError::Unsupported)
        ));
    }
    session
        .runtime
        .ensure_thread(ensure("selected"))
        .await
        .unwrap();
    assert!(matches!(
        session.runtime.start_turn(prompt("other")).await,
        Err(HarnessError::Unsupported)
    ));
    let mut custom = prompt("selected");
    custom.message.text = "different".into();
    assert!(matches!(
        session.runtime.start_turn(custom).await,
        Err(HarnessError::Unsupported)
    ));
    timeout(Duration::from_secs(5), exercise(&mut session, "selected"))
        .await
        .unwrap()
        .unwrap();
    finish(session).await;
    assert_eq!(ledger.entries().unwrap().len(), 0);

    // The launcher must re-check the account and model on a new worker.
    let next = driver
        .open_session(request(dir.path().canonicalize().unwrap()))
        .await
        .unwrap();
    next.runtime
        .ensure_thread(ensure("selected"))
        .await
        .unwrap();
    assert!(matches!(
        next.runtime.start_turn(prompt("selected")).await,
        Err(HarnessError::Unsupported)
    ));
    finish(next).await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
async fn offline_server_cannot_satisfy_the_owner_profile() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let driver = driver(
        &ledger,
        dir.path().to_owned(),
        r#"read -r hello
echo '{"id":1,"result":{"userAgent":"botd/0.179.0"}}'
read -r initialized
read -r account
echo '{"id":2,"result":{"requiresOpenaiAuth":false,"account":null}}'
read -r eof"#,
    );
    assert!(
        driver
            .open_session(request(dir.path().to_owned()))
            .await
            .is_err()
    );
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
async fn incompatible_settings_retire_the_server_before_thread_start() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let driver = driver(
        &ledger,
        dir.path().to_owned(),
        r#"read -r hello
echo '{"id":1,"result":{"userAgent":"botd/0.179.0"}}'
read -r initialized
read -r account
echo '{"id":2,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt"}}}'
read -r settings
case "$settings" in *'"config/read"'*) ;; *) exit 1 ;; esac
echo '{"id":3,"result":{"config":{"mcp_servers":{"private":{}}}}}'
read -r eof"#,
    );
    assert!(matches!(
        driver.open_session(request(dir.path().to_owned())).await,
        Err(HarnessError::Failed(s)) if s == "Codex settings are incompatible with a restricted session"
    ));
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[test]
fn owner_only_accepts_one_bounded_botd_skill() {
    let instructions = super::super::super::owner::instructions;
    let skill = botd_harness::Skill {
        name: "botd".into(),
        description: "help".into(),
        body: "Ask for approval.".into(),
    };
    assert_eq!(instructions(&[]).unwrap(), None);
    assert_eq!(
        instructions(std::slice::from_ref(&skill))
            .unwrap()
            .as_deref(),
        Some("<skill name=\"botd\">\nAsk for approval.\n</skill>")
    );
    assert!(instructions(&[skill.clone(), skill.clone()]).is_err());
    for body in [" ".into(), "a\0b".into(), "s".repeat(32 * 1024 + 1)] {
        assert!(
            instructions(&[botd_harness::Skill {
                body,
                ..skill.clone()
            }])
            .is_err()
        );
    }
    assert!(
        instructions(&[botd_harness::Skill {
            name: "other".into(),
            ..skill
        }])
        .is_err()
    );
}

#[cfg(feature = "local-codex")]
#[tokio::test]
async fn local_model_is_chosen_once_and_confirmed_before_the_first_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let ledger = ProcessLedger::open(&cwd, ServerInstanceId::random()).unwrap();
    let mut launch = Restricted::scripted(ledger.clone(), cwd.clone(), SCRIPT);
    launch.command_limit = None;
    launch.account = AccountMode::Local {
        model: ModelId("default".into()),
        mode: super::super::super::local::LocalProfile::Ephemeral,
        _scratch: tempfile::tempdir().unwrap(),
    };
    let driver = runtime::Driver::new(ProfileId("codex".into()), Arc::new(launch));
    assert!(!driver.accepts_bot_sessions());
    let mut session = driver.open_session(request(cwd)).await.unwrap();
    let mut escalation = ensure("other");
    escalation.permission_mode = PermissionMode::AutoAcceptEdits;
    assert!(matches!(
        session.runtime.ensure_thread(escalation).await,
        Err(HarnessError::Unsupported)
    ));
    for bad in ["", " ", "wrong\nmodel"] {
        assert!(matches!(
            session.runtime.ensure_thread(ensure(bad)).await,
            Err(HarnessError::Unsupported)
        ));
    }
    let native = session
        .runtime
        .ensure_thread(ensure("selected"))
        .await
        .unwrap();
    let mut again = ensure("selected");
    again.resume = Some(native);
    session.runtime.ensure_thread(again).await.unwrap();
    for other in ["default", "other"] {
        assert!(matches!(
            session.runtime.ensure_thread(ensure(other)).await,
            Err(HarnessError::Unsupported)
        ));
        assert!(matches!(
            session.runtime.start_turn(prompt(other)).await,
            Err(HarnessError::Unsupported)
        ));
    }
    timeout(Duration::from_secs(5), exercise(&mut session, "selected"))
        .await
        .unwrap()
        .unwrap();
    finish(session).await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}
