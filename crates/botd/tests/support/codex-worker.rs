//! The real approval, store, engine and worker adapter with a scripted
//! standing bot and CLI. No account or network required.
use super::*;
use botd_client::domain::{
    BotId, BotName, BotStream, CommandId, DecisionAnswer, DecisionId, DeviceName, Hops,
    InboxSource, ModelId, ModelSelection, Origin, PermissionMode, ProfileId, TaskId, TaskPhase,
    ThreadStream,
};
use botd_engine::{
    ActivityConfig, AgentTool, BotDecl, BotsConfig, Durability, Engine, EngineConfig,
    NoCheckpoints, ProcessLedger, ServerInstanceId, TaskRequest,
    fake::{FakeDriver, FakeProgram},
    testing::{identity, origin},
};
use botd_harness_codex::{LocalProfile, local_driver};
use serde_json::json;
use std::{collections::BTreeMap, fs, sync::Arc};

const BOT: BotId = BotId::from_u128(1);
const PRESET: &str = r#"
model = "codex-worker/gpt-5.4"
tools = []
permission_mode = "approval_required"
instructions = "Answer concisely."
"#;

#[test]
fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

fn bots(home: &Home) -> BotsConfig {
    let dir = home.path().join("config/botd");
    fs::create_dir_all(dir.join("presets")).unwrap();
    fs::write(dir.join("presets/review.toml"), PRESET).unwrap();
    fs::create_dir_all(dir.join("bots")).unwrap();
    fs::write(dir.join("bots/chief.toml"), "instructions = \"x\"\n").unwrap();
    let chief = botd_config::bots::load(&home.paths())
        .unwrap()
        .bots
        .pop()
        .unwrap();
    BotsConfig {
        declared: vec![BotDecl {
            id: BOT,
            name: BotName::new("chief").unwrap(),
            avatar: chief.file.avatar,
            contact: chief.file.contact,
            internal_senders: vec![],
            description: "Standing bot".into(),
            instructions: "Parent-only instructions".into(),
            profile: ProfileId("fake".into()),
            model: ModelSelection {
                model: ModelId("fake-model".into()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::ApprovalRequired,
            follows_defaults: false,
            soul: chief.soul,
            home: home.path().join("bots/chief"),
            access: botd_config::schema::Access::none(),
        }],
        max_hops: Hops::new(6),
        permission_mode: Some(PermissionMode::ApprovalRequired),
        config_dir: Some(dir),
        ..BotsConfig::default()
    }
}

async fn start(home: &Home, coordinator: bool) -> Engine {
    let root = home.path();
    let cli = root.join("codex");
    let script = include_str!("codex-owner.sh")
        .replace("set -eu", "set -eu\necho launch >> \"$CODEX_HOME/launches\"")
        .replace("You run as a plain session", "Return one text reply to the requesting bot.")
        .replace("*baseInstructions*|*dynamicTools*)",
                 "*baseInstructions*|*dynamicTools*|*mcpServers*|*'http://'*|*'https://'*)")
        .replace("*'First local question'*)",
                 "*'Parent-only instructions'*|*'Private task'*) exit 1 ;;\n  *'Answer concisely.'*'First local question'*)");
    fs::write(&cli, script).unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    let ledger = ProcessLedger::open(&root.join("processes"), ServerInstanceId::random()).unwrap();
    let driver = FakeDriver::new(
        ProfileId("fake".into()),
        FakeProgram {
            program: std::env::current_exe().unwrap(),
            args: [
                "worker::fake_harness",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ]
            .map(str::to_owned)
            .to_vec(),
        },
        "\nstarted\nhang\n",
        None,
        ledger.clone(),
    );
    let worker = local_driver(
        ledger.clone(),
        cli,
        root.to_owned(),
        root.to_owned(),
        ModelId("fake-model".into()),
        LocalProfile::Worker,
    )
    .unwrap();
    let mut config = bots(home);
    let parent: Arc<dyn botd_engine::HarnessDriver> = if coordinator {
        config.declared[0].profile = ProfileId("codex-coordinator".into());
        config.declared[0].model.model = ModelId("gpt-5.4".into());
        let parent = root.join("coordinator");
        let script = task::script().replace(
            "*'Answer this text task'*'First local question'*) reply='DONE: First result' ;;",
            r#"*'Finish the original task'*'Repeat'*'First reply'*) reply='WORKER: {\"preset\":\"review\",\"prompt\":\"Again\"}' ;;
  *'Finish the original task'*'Private task'*'First reply'*) reply='DONE: Reviewed' ;;
  *'Answer this text task'*'Invalid'*) reply='WORKER: {\"preset\":\"review\",\"prompt\":\"hello\",\"task\":\"evil\"}' ;;
  *'Answer this text task'*'Wrong profile'*) reply='WORKER: {\"preset\":\"other\",\"prompt\":\"hello\"}' ;;
  *'Answer this text task'*'Private task crash'*) reply='WORKER: {\"preset\":\"review\",\"prompt\":\"Stop without a reply\"}' ;;
  *'Answer this text task'*'Private task'*) reply='WORKER: {\"preset\":\"review\",\"prompt\":\"First local question\"}' ;;"#,
        ).replace("read -r turn\ncase", "read -r turn\necho prompt >> \"$CODEX_HOME/parents\"\ncase");
        fs::write(&parent, script).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        local_driver(
            ledger.clone(),
            parent,
            root.to_owned(),
            root.to_owned(),
            ModelId("gpt-5.4".into()),
            LocalProfile::Coordinator,
        )
        .unwrap()
    } else {
        Arc::new(driver)
    };
    let (engine, _) = Engine::start(EngineConfig {
        database: home.db.target().clone(),
        legacy_database: None,
        durability: Durability::Normal,
        ledger,
        drivers: vec![parent, worker],
        checkpoints: Arc::new(NoCheckpoints),
        workdir: root.join("work"),
        asks: root.join("work/asks"),
        interrupt_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(10),
        session_idle_timeout: Duration::from_secs(60),
        max_sessions: BTreeMap::from([(
            ProfileId("codex-worker".into()),
            std::num::NonZeroUsize::MIN,
        )]),
        bots: None,
        memory: Err("offline".into()),
        activity: ActivityConfig::new(root.join("attachments")),
        tool_endpoint: Some("http://127.0.0.1:1/mcp".into()),
        identity: identity(),
    })
    .await
    .unwrap();
    assert!(engine.set_bots(config).await.is_empty());
    engine
}

async fn state(engine: &Engine) -> BotStream {
    engine.read(|r| r.load(BOT)).await.unwrap()
}

async fn view(engine: &Engine, id: ThreadId) -> ThreadStream {
    engine.read(move |r| r.load(id)).await.unwrap()
}

async fn assignment(engine: &Engine) -> (TaskId, ThreadId) {
    let task = submit(engine, 1, "Private task").await;
    loop {
        let stream = state(engine).await;
        let bot = stream.bot().unwrap();
        if bot.task(task).unwrap().phase() == TaskPhase::Working {
            return (task, bot.standing().unwrap().thread);
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn request(engine: &Engine, parent: ThreadId, task: TaskId, prompt: &str) -> DecisionId {
    let reply = engine
        .call_tool(
            parent,
            AgentTool::StartWorker,
            Some(json!({"task":task, "prompt":prompt, "preset":"review"})),
        )
        .await
        .unwrap();
    assert_eq!(reply["waiting"], true);
    let id = serde_json::from_value(reply["decision"].clone()).unwrap();
    let stream = view(engine, parent).await;
    let text = stream.thread().unwrap().decision(id).unwrap().question();
    for expected in [
        "one text reply",
        "chief",
        "codex-worker/gpt-5.4",
        "Answer concisely.",
        prompt,
    ] {
        assert!(text.contains(expected), "{text}");
    }
    id
}

async fn answer(
    engine: &Engine,
    parent: ThreadId,
    n: u128,
    decision: DecisionId,
    sender: Origin,
    option: &str,
) {
    engine
        .dispatch(
            parent,
            CommandId::from_u128(n),
            sender,
            ThreadCommand::AnswerDecision {
                decision,
                answer: DecisionAnswer::Choose {
                    option: option.into(),
                },
            },
        )
        .await
        .unwrap();
}

async fn refused(engine: &Engine, parent: ThreadId, decision: DecisionId, reason: &str) {
    loop {
        let stream = view(engine, parent).await;
        if let Some(item) = stream.thread().unwrap().inbox_entry(decision.answer_item()) {
            assert!(item.text().contains(reason), "{}", item.text());
            return;
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn result(engine: &Engine, parent: ThreadId, task: TaskId) -> ThreadId {
    loop {
        let stream = view(engine, parent).await;
        for entry in stream.thread().unwrap().inbox() {
            if let InboxSource::WorkerResult {
                task: served,
                thread,
            } = entry.source()
            {
                assert_eq!(served, task);
                assert!(entry.text().contains("First reply"), "{}", entry.text());
                return thread;
            }
        }
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn approved_worker_only_runs_the_reviewed_first_turn() {
    let home = Home::new();
    let engine = start(&home, false).await;
    let launches = home.path().join("launches");
    timeout(Duration::from_secs(45), async {
        let (task, parent) = assignment(&engine).await;
        let denied = request(&engine, parent, task, "Denied prompt").await;
        answer(&engine, parent, 2, denied, origin(), "deny").await;
        let remote = request(&engine, parent, task, "Other device").await;
        let device = identity().device_origin(DeviceName::new("laptop").unwrap());
        answer(&engine, parent, 3, remote, device, "approve").await;
        refused(&engine, parent, remote, "local owner's socket").await;
        let path = home.path().join("config/botd/presets/review.toml");
        let changed = request(&engine, parent, task, "Old preset").await;
        fs::write(
            &path,
            PRESET.replace("Answer concisely.", "Different instructions."),
        )
        .unwrap();
        answer(&engine, parent, 6, changed, origin(), "approve").await;
        refused(&engine, parent, changed, "would not read as it did").await;
        fs::write(&path, PRESET).unwrap();
        let allow = request(&engine, parent, task, "First local question").await;
        assert!(!launches.exists());
        answer(&engine, parent, 4, allow, origin(), "approve").await;
        let worker = result(&engine, parent, task).await;
        assert_eq!(
            state(&engine)
                .await
                .bot()
                .unwrap()
                .task(task)
                .unwrap()
                .workers()
                .len(),
            1
        );
        let turn = TurnId::from_u128(21);
        engine
            .dispatch(
                worker,
                CommandId::from_u128(5),
                origin(),
                ThreadCommand::SendMessage {
                    turn,
                    item: ItemId::from_u128(22),
                    message: UserMessage {
                        text: "Second local question".into(),
                        attachments: vec![],
                    },
                },
            )
            .await
            .unwrap();
        loop {
            let stream = view(&engine, worker).await;
            let thread = stream.thread().unwrap();
            if let Some(next) = thread.turn(turn)
                && next.phase().is_settled()
            {
                assert_eq!(next.phase(), TurnPhase::Failed);
                assert_eq!(thread.turns()[0].phase(), TurnPhase::Completed);
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    engine.shutdown().await;
    assert_eq!(fs::read_to_string(launches).unwrap(), "launch\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_coordinator_closes_each_assignment_once() {
    let home = Home::new();
    let engine = start(&home, true).await;
    let presets = home.path().join("config/botd/presets");
    fs::write(
        presets.join("other.toml"),
        PRESET.replace("codex-worker", "codex-coordinator"),
    )
    .unwrap();
    timeout(
        Duration::from_secs(55),
        exercise_coordinator(&engine, &home, &presets),
    )
    .await
    .unwrap();
    engine.shutdown().await;
    assert_eq!(
        fs::read_to_string(home.path().join("launches")).unwrap(),
        "launch\nlaunch\nlaunch\n"
    );
}

async fn exercise_coordinator(engine: &Engine, home: &Home, presets: &std::path::Path) {
    let mut count = 0;
    for (n, prompt, choice, expected) in [
        (1, "Invalid", None, TaskPhase::Failed),
        (2, "Wrong profile", None, TaskPhase::Failed),
        (3, "Private task deny", Some("deny"), TaskPhase::Failed),
        (
            4,
            "Private task changed",
            Some("approve"),
            TaskPhase::Failed,
        ),
        (5, "Private task Repeat", Some("approve"), TaskPhase::Failed),
        (6, "Private task ok", Some("approve"), TaskPhase::Done),
        (7, "Private task crash", Some("approve"), TaskPhase::Failed),
    ] {
        let task = submit(engine, n, prompt).await;
        let mut acted = false;
        loop {
            sleep(Duration::from_millis(20)).await;
            let jobs = state(engine).await;
            let bot = jobs.bot().unwrap();
            let job = bot.task(task).unwrap();
            let Some(standing) = bot.standing() else {
                continue;
            };
            let parent = standing.thread;
            let stream = view(engine, parent).await;
            let Some(thread) = stream.thread() else {
                continue;
            };
            let mut approvals = thread
                .decisions()
                .iter()
                .filter(|d| d.task() == Some(task) && d.gate().is_some());
            let approval = approvals.next();
            assert!(approvals.next().is_none());
            if !job.phase().is_open() {
                assert_eq!(
                    job.phase(),
                    expected,
                    "{prompt} {:?} {:?}",
                    job.outcome(),
                    thread.turns().last().and_then(|t| t.outcome())
                );
                assert_eq!(
                    acted,
                    choice.is_some(),
                    "{prompt} {:?} {:?}",
                    job.outcome(),
                    thread.turns().last().and_then(|t| t.outcome())
                );
                assert_eq!(job.workers().len(), usize::from(n >= 5));
                if n == 6 {
                    assert!(
                        matches!(job.outcome(),Some(botd_client::domain::TaskOutcome::Done{summary}) if summary=="Reviewed")
                    );
                }
                break;
            }
            if let Some(d) = approval
                && !acted
            {
                let option = choice.expect("unexpected proposal");
                assert!(d.question().contains("one final reply"));
                assert!(d.question().contains(if n == 7 {
                    "Stop without a reply"
                } else {
                    "First local question"
                }));
                if n == 4 {
                    fs::write(
                        presets.join("review.toml"),
                        PRESET.replace("Answer concisely.", "Changed."),
                    )
                    .unwrap();
                }
                answer(engine, parent, n + 20, d.id(), origin(), option).await;
                acted = true;
            }
        }
        fs::write(presets.join("review.toml"), PRESET).unwrap();
        count += if matches!(n, 5 | 6) { 2 } else { 1 };
        assert_eq!(
            fs::read_to_string(home.path().join("parents"))
                .unwrap()
                .lines()
                .count(),
            count
        );
    }
}

async fn submit(engine: &Engine, n: u128, prompt: &str) -> TaskId {
    engine
        .submit_task(
            CommandId::from_u128(n),
            origin(),
            TaskRequest {
                bot: BotName::new("chief").unwrap(),
                after: vec![],
                prompt: prompt.into(),
                project: None,
                title: None,
            },
        )
        .await
        .unwrap()
        .task
}
