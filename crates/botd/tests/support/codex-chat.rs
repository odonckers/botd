//! The real owner socket, registry and engine. The scripted CLI accepts
//! only a shaped standing-bot prompt, with no tool or project settings.
use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn owner_chat_rechecks_the_origin_on_a_live_standing_thread() {
    exercise("codex-chat", false).await;
}

pub(super) fn script() -> String {
    include_str!("codex-owner.sh")
        .replace(
            "You run as a plain session",
            "You are the bot chief. Reply directly to your owner. No tools are available.",
        )
        .replace(
            "*baseInstructions*|*dynamicTools*)",
            "*baseInstructions*|*dynamicTools*|*mcpServers*|*'http://'*|*'https://'*)",
        )
        .replace(
            "*'First local question'*)",
            "*'# Your instructions'*'# Event'*'First local question'*)",
        )
        .replace(
            "*'Second local question'*)",
            "*'# Your instructions'*'# Event'*'Second local question'*)",
        )
}

pub(super) async fn run(home: &Home) {
    let socket = home.paths().path(Location::Socket);
    while !socket.exists() {
        sleep(Duration::from_millis(50)).await;
    }
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(socket)],
        autostart: None,
        name: "owner".into(),
    })
    .await
    .unwrap();
    let mut shell = client.subscribe_shell();
    let view = shell
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| m.shell.bots.iter().any(|b| b.standing_thread.is_some()))
        })
        .await
        .unwrap();
    let thread = view.mirror.as_ref().unwrap().shell.bots[0]
        .standing_thread
        .unwrap();
    drop(view);
    let mut transcript = client.subscribe_thread(thread);
    for (n, text) in [(1, "First local question"), (2, "Second local question")] {
        let turn = TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0210 + n);
        let outcome = client
            .thread_command(
                thread,
                botd_client::command_id(),
                ThreadCommand::SendMessage {
                    turn,
                    item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0310 + n),
                    message: UserMessage {
                        text: text.into(),
                        attachments: vec![],
                    },
                },
            )
            .await
            .unwrap();
        assert!(matches!(outcome, CommandOutcome::Accepted { .. }));
        let view = transcript
            .wait_for(|v| {
                v.mirror
                    .as_ref()
                    .and_then(|m| m.stream.thread())
                    .and_then(|t| t.turn(turn))
                    .is_some_and(|t| t.phase().is_terminal())
            })
            .await
            .unwrap();
        let state = view.mirror.as_ref().unwrap().stream.thread().unwrap();
        let delivered = state.turn(turn).unwrap();
        assert_eq!(
            delivered.phase(),
            TurnPhase::Completed,
            "{:?}",
            delivered.outcome()
        );
        let replies: Vec<_> = state
            .items()
            .iter()
            .filter_map(|item| {
                if let ItemContent::Harness(HarnessContent::AssistantMessage { text }) =
                    item.content()
                {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            replies,
            &["First reply", "Second reply"][..usize::try_from(n).unwrap()]
        );
        drop(view);
        if n == 1 {
            reject_delivery(home, &client, thread).await;
        }
    }
}

async fn reject_delivery(home: &Home, client: &Client, thread: ThreadId) {
    let mut transcript = client.subscribe_thread(thread);
    let task = botd(home)
        .args(["run", "--bot", "chief", "Inbox only"])
        .output()
        .await
        .unwrap();
    assert!(task.status.success());
    let denied = transcript
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turns().get(1))
                .is_some_and(|t| t.phase().is_terminal())
        })
        .await
        .unwrap();
    let rejected = &denied
        .mirror
        .as_ref()
        .unwrap()
        .stream
        .thread()
        .unwrap()
        .turns()[1];
    assert!(
        matches!(
            rejected.outcome(),
            Some(botd_client::domain::TurnOutcome::Failed { message })
                if message.contains("direct message from the local owner")
        ),
        "{:?}",
        rejected.outcome()
    );
    drop(denied);
    // The first normal redelivery would occur two seconds after queueing.
    let retry = transcript.wait_for(|v| {
        v.mirror
            .as_ref()
            .and_then(|m| m.stream.thread())
            .is_some_and(|t| t.turns().len() > 2)
    });
    assert!(timeout(Duration::from_secs(3), retry).await.is_err());
    let id = String::from_utf8(task.stdout).unwrap();
    let cancel = botd(home)
        .args(["task", id.trim(), "--cancel"])
        .output()
        .await
        .unwrap();
    assert!(cancel.status.success());
}
