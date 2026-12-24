//! Exercise the owner CLI against a real managed database and daemon. Only
//! the vendor process is scripted. Each task must reach a fresh process.
use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn owner_task_records_an_explicit_result_and_survives_restart() {
    exercise("codex-task", false).await;
}

pub(super) fn script() -> String {
    let base = chat::script();
    let (prefix, _) = base.split_once("*'First local question'*)").unwrap();
    format!(
        "{prefix}{}",
        r#"*'Answer this text task'*'First local question'*) reply='DONE: First result' ;;
  *'Answer this text task'*'Unanswerable'*) reply='FAILED: Needs a tool' ;;
  *'Answer this text task'*'Ambiguous'*) reply='All done' ;;
  *'Answer this text task'*'Hold until interrupted'*) reply='' ;;
  *) exit 1 ;;
esac
echo '{"id":5,"result":{"turn":{"id":"turn-a","status":"inProgress"}}}'
if test -z "$reply"; then
    echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"one","delta":"DONE: partial"}}'
    read -r stop
    case "$stop" in *'"turn/interrupt"'*'"threadId":"thread-a"'*'"turnId":"turn-a"'*) ;; *) exit 1 ;; esac
    echo '{"id":6,"result":{}}'
    echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"interrupted"}}}'
else
    printf '{"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","id":"one","text":"%s"}}}\n' "$reply"
    echo '{"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"completed"}}}'
fi
read -r _eof || exit 0
exit 1
"#
    )
}

async fn standing(home: &Home) -> (Client, ThreadId) {
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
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
    (client, thread)
}

async fn interrupt_task(home: &Home) {
    let (client, thread) = standing(home).await;
    let mut transcript = client.subscribe_thread(thread);
    let running = botd(home)
        .args(["run", "--bot", "chief", "--wait", "Hold until interrupted"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let live = transcript
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.in_flight_turn())
                .is_some_and(botd_client::domain::Turn::reached_running)
        })
        .await
        .unwrap();
    let turn = live
        .mirror
        .as_ref()
        .unwrap()
        .stream
        .thread()
        .unwrap()
        .in_flight_turn()
        .unwrap()
        .id();
    drop(live);
    let outcome = client
        .thread_command(
            thread,
            botd_client::command_id(),
            ThreadCommand::Interrupt { turn },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, CommandOutcome::Accepted { .. }));
    let end = running.wait_with_output().await.unwrap();
    assert!(!end.status.success());
    assert!(
        String::from_utf8_lossy(&end.stderr).contains("owner task interrupted"),
        "{end:?}"
    );
}

async fn ready(home: &Home) {
    while !home.paths().path(Location::Socket).exists() {
        sleep(Duration::from_millis(50)).await;
    }
}

pub(super) async fn run(home: &Home, child: &mut tokio::process::Child) {
    ready(home).await;
    let first = botd(home)
        .args(["run", "--bot", "chief", "--wait", "First local question"])
        .output()
        .await
        .unwrap();
    let answer = String::from_utf8(first.stdout).unwrap();
    assert!(
        first.status.success(),
        "{answer} {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(answer.lines().nth(1), Some("First result"));
    let id = answer.lines().next().unwrap();

    for (prompt, reason) in [
        ("Unanswerable", "Needs a tool"),
        ("Ambiguous", "no valid task result"),
    ] {
        let denied = botd(home)
            .args(["run", "--bot", "chief", "--wait", prompt])
            .output()
            .await
            .unwrap();
        assert!(!denied.status.success());
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains(reason),
            "{denied:?}"
        );
    }
    interrupt_task(home).await;
    let linked = botd(home)
        .args([
            "run",
            "--bot",
            "chief",
            "--wait",
            "--after",
            id,
            "First local question",
        ])
        .output()
        .await
        .unwrap();
    assert!(!linked.status.success());
    assert!(
        String::from_utf8_lossy(&linked.stderr).contains("cannot have prerequisites"),
        "{linked:?}"
    );

    stop(child).await;
    *child = botd(home).arg("serve").spawn().unwrap();
    ready(home).await;
    let stored = botd(home).args(["task", id]).output().await.unwrap();
    assert!(stored.status.success());
    assert!(String::from_utf8_lossy(&stored.stdout).contains("done: First result"));
    reject_capture(home).await;
}

// Task permission does not apply to another inbox source, even with an
// identical owner, brief, daemon delivery chain and standing thread.
async fn reject_capture(home: &Home) {
    let (client, thread) = standing(home).await;
    let mut transcript = client.subscribe_thread(thread);
    let capture = botd(home)
        .args(["capture", "--bot", "chief", "First local question"])
        .output()
        .await
        .unwrap();
    assert!(capture.status.success());
    let view = transcript
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turns().get(5))
                .is_some_and(|t| t.phase().is_terminal())
        })
        .await
        .unwrap();
    let turns = view
        .mirror
        .as_ref()
        .unwrap()
        .stream
        .thread()
        .unwrap()
        .turns();
    // The task with a prerequisite and the capture both stopped before the CLI.
    for denied in &turns[4..=5] {
        assert!(!denied.prompt_delivered());
        assert!(matches!(
            denied.outcome(),
            Some(botd_client::domain::TurnOutcome::Failed { message })
                if message.contains("direct message from the local owner")
        ));
    }
}
