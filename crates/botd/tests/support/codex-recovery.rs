//! A terminal 401 must retire the process. Reusing it would skip account/read.
use super::*;
use botd_client::domain::TurnOutcome;

#[tokio::test(flavor = "multi_thread")]
async fn authorization_failure_requires_a_fresh_login_check_before_resuming() {
    let home = Home::new();
    configure(&home, "codex-history", "gpt-5.4");
    std::fs::write(home.path().join("recovery-test"), "").unwrap();
    let mut child = botd(&home).arg("serve").spawn().unwrap();
    let result = timeout(Duration::from_secs(55), recover(&home)).await;
    stop(&mut child).await;
    result.unwrap();
}

async fn recover(home: &Home) {
    let socket = home.paths().path(Location::Socket);
    while !socket.exists() {
        sleep(Duration::from_millis(50)).await;
    }
    let project = home.path().join("untrusted");
    std::fs::create_dir(&project).unwrap();
    let created = botd(home)
        .args(["new", "--project"])
        .arg(project)
        .arg("First local question")
        .output()
        .await
        .unwrap();
    assert!(created.status.success());
    let thread: ThreadId = String::from_utf8(created.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(socket)],
        autostart: None,
        name: "recovery".into(),
    })
    .await
    .unwrap();
    let mut view = client.subscribe_thread(thread);
    for index in 0..3 {
        if index == 2 {
            // Only the test owner changes the simulated CLI sign-in.
            std::fs::remove_file(home.path().join("simulate-signed-out")).unwrap();
        }
        if index > 0 {
            send_followup(&client, thread, index).await;
        }
        let transcript = view
            .wait_for(|v| {
                v.mirror
                    .as_ref()
                    .and_then(|m| m.stream.thread())
                    .and_then(|t| t.turns().get(index))
                    .is_some_and(|t| t.phase().is_terminal())
            })
            .await
            .unwrap();
        let state = transcript.mirror.as_ref().unwrap().stream.thread().unwrap();
        assert_eq!(state.turns().len(), index + 1);
        let outcome = state.turns()[index].outcome();
        match index {
            0 => assert!(
                matches!(outcome, Some(TurnOutcome::Failed { message }) if message.starts_with("Codex authorization failed")),
                "{outcome:?}"
            ),
            1 => assert!(
                matches!(outcome, Some(TurnOutcome::Failed { message }) if message.contains("the profile is not signed in")),
                "{outcome:?}"
            ),
            _ => assert_eq!(outcome, Some(&TurnOutcome::Completed)),
        }
        let replies: Vec<_> = state
            .items()
            .iter()
            .filter_map(|item| match item.content() {
                ItemContent::Harness(HarnessContent::AssistantMessage { text }) => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(replies, &["Second reply"][..usize::from(index == 2)]);
        let sent = std::fs::read_to_string(home.path().join("submitted")).unwrap();
        assert_eq!(sent, if index == 2 { "5\n7\n" } else { "5\n" });
    }
    let log = botd(home)
        .args(["log", "--session", &thread.to_string(), "--json"])
        .output()
        .await
        .unwrap();
    assert!(log.status.success());
    let log = String::from_utf8(log.stdout).unwrap();
    assert!(log.contains("Codex authorization failed"));
    assert!(!log.contains("private-diagnostic"));
}

async fn send_followup(client: &Client, thread: ThreadId, index: usize) {
    let id = 0x7000_0000_0000_7000_8000_0000_0000_0200 + 2 * index as u128;
    let result = client
        .thread_command(
            thread,
            botd_client::command_id(),
            ThreadCommand::SendMessage {
                turn: TurnId::from_u128(id),
                item: ItemId::from_u128(id + 1),
                message: UserMessage {
                    text: if index == 1 {
                        "Must stay local"
                    } else {
                        "Second local question"
                    }
                    .into(),
                    attachments: vec![],
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(result, CommandOutcome::Accepted { .. }));
}
