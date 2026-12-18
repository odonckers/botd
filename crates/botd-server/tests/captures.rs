//! What a person hands a bot and what it asks back, over the wire: a thought
//! is stored and filed, and a decision an agent raised is answered as a
//! command of the thread that raised it.

mod support;

use botd_domain::CommandId;
use botd_protocol::{CommandOutcome, ErrorCode, RequestBody, ResponseBody, ServerFrame};
use support::*;

/// Runs this test binary as the fake provider when it was started as one.
#[test]
fn fake_provider() {
    support::fake_provider();
}

fn capture(n: u128, bot: Option<&str>, text: &str) -> RequestBody {
    RequestBody::Capture {
        command_id: command(n),
        text: text.to_owned(),
        bot: bot.map(|b| botd_domain::BotName::new(b).unwrap()),
        project: None,
    }
}

fn stored(frame: ServerFrame) -> (botd_domain::InboxId, botd_domain::BotId) {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::CaptureStored { capture, bot } => (capture, bot),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn outcome(frame: ServerFrame) -> CommandOutcome {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Outcome(outcome) => outcome,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A thought handed to the default bot is stored once however often it is
/// sent, and the bot files it as a task through its tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_is_stored_over_the_wire_and_filed_by_the_bot() {
    let running = Running::start_with_held_sessions().await;
    let (_, bot) = held_task(&running).await;
    let chief = shell_where(&running, |s| !s.bots.is_empty()).await.bots[0].id;

    let (capture_id, taker) = stored(ask(&running, capture(20, None, "Water the plants.")).await);
    assert_eq!(taker, chief, "no bot named: the default bot took it");
    assert_eq!(
        stored(ask(&running, capture(20, Some("chief"), "Water the plants.")).await),
        (capture_id, chief),
        "the same id is the same thought"
    );

    let (refused, said) = tool(
        &bot,
        "file_capture",
        serde_json::json!({"capture": capture_id, "filing": "task"}),
    )
    .await;
    assert!(!refused, "{said}");
    let filed: botd_domain::TaskId = said["task"].as_str().unwrap().parse().unwrap();
    let shell = shell_where(&running, |s| s.task(filed).is_some()).await;
    assert_eq!(shell.task(filed).unwrap().title, "Water the plants.");
    running.stop().await;
}

/// Each way a capture fails has the code the page gives it.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_that_cannot_be_stored_fails_with_the_code_the_page_names() {
    let running = Running::start_with_provider().await;
    assert_eq!(
        error_code(&ask(&running, capture(21, Some("nobody"), "Thought.")).await),
        ErrorCode::NoSuchBot
    );
    let empty = ask(&running, capture(22, Some("chief"), "  \n ")).await;
    assert_eq!(error_code(&empty), ErrorCode::Malformed);
    match empty {
        ServerFrame::Error(e) => {
            assert!(e.message.contains("the thought is empty"), "{}", e.message);
        }
        other => panic!("{other:?}"),
    }
    let long = "x".repeat(20_001);
    assert_eq!(
        error_code(&ask(&running, capture(23, Some("chief"), &long)).await),
        ErrorCode::Malformed
    );
    let elsewhere = RequestBody::Capture {
        command_id: command(24),
        text: "Thought.".to_owned(),
        bot: None,
        project: Some(botd_protocol::ProjectSelector::Name {
            name: "nonesuch".to_owned(),
        }),
    };
    assert_eq!(
        error_code(&ask(&running, elsewhere).await),
        ErrorCode::ProjectNotFound
    );
    let reserved = capture_as(
        CommandId::from_u128(0x0000_0000_0000_5000_8000_0000_0000_0001),
        "Thought.",
    );
    assert_eq!(
        error_code(&ask(&running, reserved).await),
        ErrorCode::ReservedCommandId
    );
    running.stop().await;

    let running = Running::start_with_flags(&["bots.default=".to_owned()]).await;
    assert_eq!(
        error_code(&ask(&running, capture(25, None, "Thought.")).await),
        ErrorCode::NoDefaultBot
    );
    running.stop().await;
}

fn capture_as(command_id: CommandId, text: &str) -> RequestBody {
    RequestBody::Capture {
        command_id,
        text: text.to_owned(),
        bot: None,
        project: None,
    }
}

/// The request that answers `decision`, a command of the thread that raised it.
fn answering(
    thread: botd_domain::ThreadId,
    n: u128,
    decision: botd_domain::DecisionId,
    answer: botd_domain::DecisionAnswer,
) -> RequestBody {
    RequestBody::ThreadCommand {
        thread,
        command_id: command(n),
        command: botd_domain::ThreadCommand::AnswerDecision { decision, answer },
    }
}

/// A question an agent raised is in the shell's queue and on its task, an
/// answer closes it, and the answer's refusals are the ones the page names.
#[tokio::test(flavor = "multi_thread")]
async fn a_decision_an_agent_raised_is_answered_over_the_wire() {
    use botd_domain::{DecisionAnswer, DecisionId, DecisionKind, Rejection};
    let running = Running::start_with_held_sessions().await;
    let (task, bot) = held_task(&running).await;

    let (refused, said) = tool(
        &bot,
        "raise_decision",
        serde_json::json!({"question": "Ship it?", "options": ["yes", "no"], "task": task}),
    )
    .await;
    assert!(!refused, "{said}");
    let decision: DecisionId = said["decision"].as_str().unwrap().parse().unwrap();
    // The server has a memory server configured and none running, so the
    // bot's turn has raised the attention item for that as well.
    let asked = |s: &botd_protocol::ShellSnapshot| {
        s.agent_decisions
            .iter()
            .filter(|d| d.kind == DecisionKind::Question)
            .count()
    };
    let shell = shell_where(&running, |s| asked(s) == 1).await;
    let queued = shell
        .agent_decisions
        .iter()
        .find(|d| d.kind == DecisionKind::Question)
        .unwrap();
    assert_eq!(
        (queued.decision, queued.thread, queued.task),
        (decision, bot.thread, Some(task))
    );
    assert_eq!(queued.kind, DecisionKind::Question);
    assert_eq!(queued.options, ["yes", "no"]);
    assert_eq!(shell.decisions, [], "no provider request is open");
    let listed = shell.task(task).unwrap();
    assert_eq!((listed.open_decisions, listed.needs_user), (1, true));
    assert!(
        shell
            .agent_decisions
            .iter()
            .all(|d| d.kind == DecisionKind::Question
                || d.kind
                    == DecisionKind::Attention {
                        cause: botd_domain::Attention::MemoryUnreachable
                    }),
        "{:?}",
        shell.agent_decisions
    );
    let items = u32::try_from(shell.agent_decisions.len()).unwrap();
    assert_eq!(shell.thread(bot.thread).unwrap().open_decisions, items);

    let answer = |n, answer| answering(bot.thread, n, decision, answer);
    let choose = |option: &str| DecisionAnswer::Choose {
        option: option.to_owned(),
    };
    assert_eq!(
        outcome(ask(&running, answer(30, choose("maybe"))).await),
        CommandOutcome::Rejected {
            rejection: Rejection::OptionNotOffered {
                decision,
                option: "maybe".to_owned()
            }
        }
    );
    let nobody = answering(bot.thread, 31, DecisionId::from_u128(0x77), choose("yes"));
    assert!(matches!(
        outcome(ask(&running, nobody).await),
        CommandOutcome::Rejected {
            rejection: Rejection::NoSuchDecision { .. }
        }
    ));
    assert!(matches!(
        outcome(ask(&running, answer(32, choose("yes"))).await),
        CommandOutcome::Accepted { events: 2, .. }
    ));
    let shell = shell_where(&running, |s| asked(s) == 0).await;
    let listed = shell.task(task).unwrap();
    assert_eq!((listed.open_decisions, listed.needs_user), (0, false));

    // The same words again hold, and other words come too late.
    assert!(matches!(
        outcome(ask(&running, answer(33, choose("yes"))).await),
        CommandOutcome::Accepted { events: 0, .. }
    ));
    assert!(matches!(
        outcome(ask(&running, answer(34, choose("no"))).await),
        CommandOutcome::Rejected {
            rejection: Rejection::DecisionNotOpen { .. }
        }
    ));
    running.stop().await;
}
