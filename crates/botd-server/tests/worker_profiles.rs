//! Profile selection by a preset requires a separate operator decision.
mod support;

use botd_domain::{APPROVE, DENY, DecisionAnswer, DecisionId, ThreadCommand, ThreadId, ToolKind};
use botd_engine::testing::TestDatabase;
use botd_protocol::{CommandOutcome, RequestBody, ResponseBody, ServerFrame};
use serde_json::json;
use support::{
    Harness, Running, ask, command, fake_log, held_task, setup, shell_where, start_worker, tool,
};

#[test]
fn fake_harness() {
    support::fake_harness();
}

async fn choose(
    running: &Running,
    thread: ThreadId,
    decision: DecisionId,
    n: u128,
    option: &str,
) -> CommandOutcome {
    let answer = RequestBody::ThreadCommand {
        thread,
        command_id: command(n),
        command: ThreadCommand::AnswerDecision {
            decision,
            answer: DecisionAnswer::Choose {
                option: option.to_owned(),
            },
        },
    };
    let ServerFrame::Response(response) = ask(running, answer).await else {
        panic!("expected answer")
    };
    let ResponseBody::Outcome(result) = response.body else {
        panic!("expected outcome")
    };
    result
}

async fn request_reader(
    running: &Running,
    bot: &support::Granted,
    task: botd_domain::TaskId,
    prompt: &str,
) -> DecisionId {
    let (refused, reply) = tool(
        bot,
        "start_worker",
        json!({
            "task": task, "prompt": prompt, "preset": "reader"
        }),
    )
    .await;
    assert!(!refused && reply["waiting"] == true, "{reply}");
    let decision: DecisionId = serde_json::from_value(reply["decision"].clone()).unwrap();
    let shell = shell_where(running, |s| {
        s.agent_decisions.iter().any(|d| d.decision == decision)
    })
    .await;
    let held = shell
        .agent_decisions
        .iter()
        .find(|d| d.decision == decision)
        .unwrap();
    assert_eq!(held.thread, bot.thread);
    assert!(held.question.contains("other/second") && held.question.contains(prompt));
    assert_eq!(
        shell
            .threads
            .iter()
            .filter(|t| t.task == Some(task))
            .count(),
        1
    );
    decision
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_approved_request_starts_on_the_other_profile() {
    let db = TestDatabase::new();
    let (dir, paths, config) = setup(Some(&db), &["threads.default_model=fake/first".into()]);
    let presets = paths.dir(botd_config::Dir::Config).join("presets");
    std::fs::create_dir_all(&presets).unwrap();
    std::fs::write(
        presets.join("reader.toml"),
        "model = 'other/second'\ninstructions = 'Review the note.'\ntools = ['read']\n",
    )
    .unwrap();
    let log = fake_log(&paths).with_file_name("other.log");
    let running = Running::boot(dir, Some(db), paths, &config, Harness::HeldPair).await;
    let (task, bot) = held_task(&running).await;
    let first = start_worker(&bot, task, "Original note").await;
    assert!(running.granted(2).await.iter().any(|g| g.thread == first));

    let denied = request_reader(&running, &bot, task, "Denied note").await;
    let allowed = request_reader(&running, &bot, task, "Approved note").await;
    assert_ne!(denied, allowed);
    assert!(matches!(
        choose(&running, bot.thread, denied, 10, DENY).await,
        CommandOutcome::Accepted { .. }
    ));
    assert!(matches!(
        choose(&running, bot.thread, denied, 11, APPROVE).await,
        CommandOutcome::Rejected { .. }
    ));
    assert!(!log.exists());
    assert!(matches!(
        choose(&running, bot.thread, allowed, 12, APPROVE).await,
        CommandOutcome::Accepted { .. }
    ));
    assert!(matches!(
        choose(&running, bot.thread, allowed, 13, APPROVE).await,
        CommandOutcome::Accepted { events: 0, .. }
    ));

    let shell = shell_where(&running, |s| {
        s.threads
            .iter()
            .any(|t| t.task == Some(task) && t.id != first)
    })
    .await;
    let workers: Vec<_> = shell
        .threads
        .iter()
        .filter(|t| t.task == Some(task))
        .collect();
    assert_eq!(workers.len(), 2);
    assert_eq!(shell.thread(first).unwrap().profile.0, "fake");
    let second = workers.iter().find(|t| t.id != first).unwrap();
    assert_eq!(second.parent, Some(bot.thread));
    assert_eq!(second.profile.0, "other");
    assert_eq!(second.model.model.0, "second");
    assert!(second.title.contains("Approved note"), "{}", second.title);
    assert_eq!(second.tools.iter().collect::<Vec<_>>(), [ToolKind::Read]);
    let marker = format!("sent tools {} ", second.id);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(&marker)
        {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // Count grants without printing the temporary endpoint or token.
    let grants = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        grants
            .lines()
            .filter(|l| l.starts_with("sent tools "))
            .count(),
        1
    );
    running.stop().await;
}
