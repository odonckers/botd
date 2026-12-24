//! Start the built binary through its normal registry. The CLI stand-in
//! checks that both messages arrive on the same native thread.
#![cfg(feature = "local-codex")]

use botd_client::{
    Client, ConnectOptions, Route,
    domain::{
        HarnessContent, ItemContent, ItemId, ThreadCommand, ThreadId, TurnId, TurnPhase,
        UserMessage,
    },
    protocol::CommandOutcome,
};
use botd_config::Location;
use std::{os::unix::fs::PermissionsExt as _, time::Duration};
use support::Home;
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

mod support;

fn botd(home: &Home) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_botd"));
    cli.env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap())
        .current_dir(home.path())
        .kill_on_drop(true);
    cli
}

async fn conversation(home: &Home, child: &mut tokio::process::Child, restart: bool) {
    let socket = home.paths().path(Location::Socket);
    while !socket.exists() {
        sleep(Duration::from_millis(50)).await;
    }
    let project = home.path().join("untrusted");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("private-project-marker"), "").unwrap();
    let created = botd(home)
        .args(["new", "--project"])
        .arg(&project)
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
    for count in 1..=2 {
        if count == 2 && restart {
            stop(child).await;
            assert!(!socket.exists());
            *child = botd(home).arg("serve").spawn().unwrap();
            while !socket.exists() {
                sleep(Duration::from_millis(50)).await;
            }
        }
        let client = Client::connect(ConnectOptions {
            routes: vec![Route::Socket(socket.clone())],
            autostart: None,
            name: "local-test".into(),
        })
        .await
        .unwrap();
        if count == 2 {
            let result = client
                .thread_command(
                    thread,
                    botd_client::command_id(),
                    ThreadCommand::SendMessage {
                        turn: TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0101),
                        item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0102),
                        message: UserMessage {
                            text: "Second local question".into(),
                            attachments: vec![],
                        },
                    },
                )
                .await
                .unwrap();
            assert!(matches!(result, CommandOutcome::Accepted { .. }));
        }
        let mut view = client.subscribe_thread(thread);
        let transcript = view
            .wait_for(|v| {
                v.mirror
                    .as_ref()
                    .and_then(|m| m.stream.thread())
                    .and_then(|t| t.turns().get(count - 1))
                    .is_some_and(|t| t.phase().is_terminal())
            })
            .await
            .unwrap();
        let state = transcript.mirror.as_ref().unwrap().stream.thread().unwrap();
        assert_eq!(state.turns()[count - 1].phase(), TurnPhase::Completed);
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
        assert_eq!(replies, &["First reply", "Second reply"][..count]);
    }
}

async fn stop(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        let _ = Command::new("kill").arg(pid.to_string()).status().await;
    }
    let status = timeout(Duration::from_secs(15), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn local_registry_keeps_two_turns_in_one_restricted_session() {
    exercise("codex", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn history_profile_recovers_the_same_native_thread_after_restart() {
    exercise("codex-history", true).await;
}

async fn exercise(profile: &str, restart: bool) {
    let home = Home::new();
    let cli = home.path().join("codex");
    std::fs::write(&cli, include_str!("support/codex-owner.sh")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    home.write_config(&format!(
        r#"
[memory]
server = "off"
[threads]
default_model = "{profile}/gpt-5.4"
permission_mode = "approval_required"
[profiles.claude]
enabled = false
[profiles.{profile}]
harness = "codex"
binary = "{}"
home = "{}"
max_sessions = 1
"#,
        cli.display(),
        home.path().display()
    ));
    let mut child = botd(&home).arg("serve").spawn().unwrap();
    let result = timeout(
        Duration::from_secs(55),
        conversation(&home, &mut child, restart),
    )
    .await;
    stop(&mut child).await;
    result.unwrap();
}

#[test]
fn only_a_locally_configured_owner_can_register() {
    let home = Home::new();
    let paths = home.paths();
    let ledger = botd_engine::ProcessLedger::open(
        &home.path().join("ledger"),
        botd_engine::ServerInstanceId::random(),
    )
    .unwrap();
    let base = format!(
        r#"
[profiles.claude]
enabled = false
[threads]
default_model = "codex/gpt-5.4"
permission_mode = "approval_required"
[profiles.codex]
binary = "/bin/sh"
home = "{}"
max_sessions = 1
"#,
        home.path().display()
    );
    let register = |source: &str, explicit: bool| {
        home.write_config(source);
        let config = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
        })
        .unwrap()
        .config;
        let mut profiles = std::collections::BTreeSet::new();
        if explicit {
            profiles.insert("codex".to_owned());
        }
        botd::serve::register(&config, &profiles, &ledger, home.path())
    };
    let drivers = register(&base, true);
    assert_eq!(drivers.len(), 1);
    assert!(!drivers[0].accepts_bot_sessions());
    assert_eq!(register(&base, false).len(), 0);
    for other in [
        base.replace("/bin/sh", "codex"),
        base.replace("max_sessions = 1", "max_sessions = 2"),
        base.replace("approval_required", "auto"),
        base.replace("codex/gpt-5.4", "claude/another"),
        base.replace("[profiles.codex]", "[profiles.owner]\nharness = \"codex\""),
        format!("{base}args = [\"-c\"]\n"),
        format!("{base}inherit_env = [\"PATH\"]\n"),
        format!("{base}[server]\nlisten = [\"127.0.0.1:7443\"]\n"),
    ] {
        assert_eq!(register(&other, true).len(), 0);
    }
    assert_eq!(ledger.entries().unwrap().len(), 0);
}
