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
    let mut new = botd(home);
    new.arg("new");
    if restart {
        new.args(["--model", "codex-history/gpt-5.4"]);
    }
    let created = new
        .arg("--project")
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
    configure(&home, profile, if restart { "other" } else { "gpt-5.4" });
    let mut child = botd(&home).arg("serve").spawn().unwrap();
    let result = timeout(Duration::from_secs(55), async {
        if profile == "codex-task" {
            task::run(&home, &mut child).await;
        } else if profile == "codex-chat" {
            chat::run(&home).await;
        } else if matches!(
            profile,
            "codex-review" | "codex-create" | "codex-edit" | "codex-check"
        ) {
            review(&home, profile).await;
        } else {
            conversation(&home, &mut child, restart).await;
        }
    })
    .await;
    stop(&mut child).await;
    result.unwrap();
}

fn configure(home: &Home, profile: &str, default: &str) {
    let cli = home.path().join("codex");
    let script = if profile == "codex-task" {
        task::script()
    } else if profile == "codex-chat" {
        chat::script()
    } else {
        include_str!("support/codex-owner.sh").to_owned()
    };
    std::fs::write(&cli, script).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The scripted CLI accepts only gpt-5.4 on both start and resume.
    home.write_config(&format!(
        r#"
[memory]
server = "off"
[threads]
default_model = "{profile}/{default}"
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
            profiles.insert("codex-worker".to_owned());
        }
        botd::serve::register(&config, &profiles, &ledger, home.path())
    };
    let drivers = register(&base, true);
    assert_eq!(drivers.len(), 1);
    assert!(!drivers[0].accepts_bot_sessions());
    assert!(drivers[0].requires_direct_owner());
    assert_eq!(register(&base, false).len(), 0);
    let worker = base.replace("codex/gpt-5.4", "claude/another").replace(
        "[profiles.codex]",
        "[profiles.codex-worker]\nharness = \"codex\"",
    );
    assert!(register(&worker, false).is_empty());
    let workers = register(&worker, true);
    assert_eq!(workers.len(), 1);
    assert!(workers[0].requires_owner_worker_approval() && workers[0].requires_direct_owner());
    assert!(
        register(
            &format!("{worker}[server]\nlisten = [\"127.0.0.1:7443\"]\n"),
            true
        )
        .is_empty()
    );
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

#[tokio::test(flavor = "multi_thread")]
async fn review_requires_trust_and_a_new_approval_for_each_read() {
    exercise("codex-review", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn creation_requires_trust_and_never_overwrites_a_racing_file() {
    exercise("codex-create", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_require_a_read_and_a_fresh_decision_on_unchanged_source() {
    exercise("codex-edit", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn syntax_checks_require_trust_and_a_fresh_approval_for_each_snapshot() {
    exercise("codex-check", false).await;
}

async fn review(home: &Home, profile: &str) {
    let create = profile == "codex-create";
    let edit = profile == "codex-edit";
    let socket = home.paths().path(Location::Socket);
    while !socket.exists() {
        sleep(Duration::from_millis(50)).await;
    }
    let project = home.path().join("review");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("private-project-marker"), "").unwrap();
    let source = project.join("src/lib.rs");
    std::fs::write(&source, "approved source").unwrap();
    std::fs::write(project.join("src/test.sh"), "exit 9\n").unwrap();
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(socket)],
        autostart: None,
        name: "operator".into(),
    })
    .await
    .unwrap();
    for trusted in [false, true] {
        if trusted {
            let grant = botd(home)
                .args(["project", "trust"])
                .arg(&project)
                .output()
                .await
                .unwrap();
            assert!(grant.status.success());
        }
        let created = botd(home)
            .args(["new", "--project"])
            .arg(&project)
            .arg(if profile == "codex-check" {
                "Check source"
            } else if edit {
                "Edit source"
            } else if create {
                "Create source"
            } else {
                "Review source"
            })
            .output()
            .await
            .unwrap();
        assert!(created.status.success());
        let id: ThreadId = String::from_utf8(created.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut transcript = client.subscribe_thread(id);
        if trusted {
            decide_files(&client, id, &project, profile).await;
        }
        let view = transcript
            .wait_for(|v| {
                v.mirror
                    .as_ref()
                    .and_then(|m| m.stream.thread())
                    .and_then(|t| t.turns().first())
                    .is_some_and(|turn| turn.phase().is_terminal())
            })
            .await
            .unwrap();
        let state = view.mirror.as_ref().unwrap().stream.thread().unwrap();
        if trusted {
            verify_file_results(&project, state, profile);
        } else {
            assert_eq!(state.turns()[0].phase(), TurnPhase::Failed);
            assert_eq!(state.requests().len(), 0);
        }
    }
}

fn verify_file_results(
    project: &std::path::Path,
    state: &botd_client::domain::Thread,
    profile: &str,
) {
    use botd_client::domain::ItemResult;
    let create = profile == "codex-create";
    let edit = profile == "codex-edit";
    assert_eq!(state.turns()[0].phase(), TurnPhase::Completed);
    assert_eq!(state.requests().len(), if edit { 6 } else { 3 });
    if profile == "codex-check" {
        let results: Vec<_> = state
            .items()
            .iter()
            .filter_map(|i| match i.result()? {
                ItemResult::Command { output, exit_code } => Some((output.as_str(), *exit_code)),
                ItemResult::Tool { .. } => None,
            })
            .collect();
        assert_eq!(
            results,
            [
                ("denied", None),
                ("syntax OK", Some(0)),
                ("check failed", None)
            ]
        );
        return;
    }
    let results: Vec<_> = state
        .items()
        .iter()
        .filter_map(|i| {
            let ItemResult::Tool { output, is_error } = i.result()? else {
                return None;
            };
            Some((output[0]["text"].as_str().unwrap(), *is_error))
        })
        .collect();
    if edit {
        assert_eq!(
            std::fs::read_to_string(project.join("src/lib.rs")).unwrap(),
            "concurrent work"
        );
        verify_change(
            state,
            "src/lib.rs",
            botd_client::domain::FileChangeKind::Modify,
        );
        let sent = ("Sent to Codex once", false);
        assert_eq!(
            results,
            [sent, ("denied", true), sent, sent, ("edit failed", true)]
        );
        return;
    }
    if create {
        verify_created(project, state);
        assert_eq!(results, [("denied", true), ("create failed", true)]);
        return;
    }
    assert_eq!(
        results,
        [
            ("denied", true),
            ("Sent to Codex once", false),
            ("read failed", true)
        ]
    );
}

async fn decide_files(client: &Client, id: ThreadId, project: &std::path::Path, profile: &str) {
    use botd_client::domain::{ApprovalAction, RequestAnswer, RequestDetails};
    let create = profile == "codex-create";
    let edit = profile == "codex-edit";
    let mut shell = client.subscribe_shell();
    let mut previous = None;
    let choices: &[&str] = if edit {
        &["accept", "decline", "accept", "accept", "accept", "accept"]
    } else {
        &["decline", "accept", "accept"]
    };
    for (index, &option) in choices.iter().enumerate() {
        let view = shell
            .wait_for(|v| {
                v.mirror.as_ref().is_some_and(|m| {
                    m.shell
                        .decisions
                        .first()
                        .is_some_and(|d| d.thread == id && Some(d.request) != previous)
                })
            })
            .await
            .unwrap();
        let decision = &view.mirror.as_ref().unwrap().shell.decisions[0];
        let RequestDetails::Approval {
            action,
            summary,
            options,
        } = &decision.details
        else {
            panic!("expected file approval")
        };
        if profile == "codex-check" {
            assert_eq!(*action, ApprovalAction::Command);
            assert_eq!(options[0].label, "Check syntax");
            assert!(summary.contains("/bin/sh -n -s") && summary.contains("src/test.sh"));
            if index == 2 {
                std::fs::write(project.join("src/test.sh"), "exit 17\n").unwrap();
            }
        } else if edit && index % 2 == 1 {
            assert_eq!(*action, ApprovalAction::FileChange);
            assert_eq!(options[0].label, "Replace file");
            verify_edit_proposal(project, index, summary);
        } else if create {
            assert_eq!(*action, ApprovalAction::FileChange);
            assert!(summary.contains(if index == 2 {
                "occupied.rs"
            } else {
                "hello.rs"
            }));
            assert!(summary.contains(r#""fn main() {}\n""#));
            assert_eq!(options[0].label, "Create file");
            if index < 2 {
                assert!(!project.join("hello.rs").exists());
            }
        } else {
            assert_eq!(*action, ApprovalAction::FileRead);
            assert!(summary.contains("src/lib.rs") && summary.contains("Codex"));
        }
        assert_eq!(options.len(), 3);
        let request = decision.request;
        drop(view);
        if index == 2 && create {
            std::fs::write(project.join("occupied.rs"), "existing user work").unwrap();
        } else if index == 2 && !edit {
            let source = project.join("src/lib.rs");
            std::fs::rename(&source, project.join("prior.rs")).unwrap();
            std::fs::write(source, "changed source").unwrap();
        }
        let answer = RequestAnswer::Choose {
            option: option.into(),
        };
        let result = client
            .thread_command(
                id,
                botd_client::command_id(),
                ThreadCommand::AnswerRequest { request, answer },
            )
            .await
            .unwrap();
        assert!(
            matches!(result, CommandOutcome::Accepted { .. }),
            "{result:?}"
        );
        previous = Some(request);
    }
}

fn verify_created(project: &std::path::Path, state: &botd_client::domain::Thread) {
    assert_eq!(
        std::fs::read_to_string(project.join("hello.rs")).unwrap(),
        "fn main() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("occupied.rs")).unwrap(),
        "existing user work"
    );
    verify_change(state, "hello.rs", botd_client::domain::FileChangeKind::Add);
}

fn verify_change(
    state: &botd_client::domain::Thread,
    expected_path: &str,
    expected_kind: botd_client::domain::FileChangeKind,
) {
    let changes: Vec<_> = state
        .items()
        .iter()
        .filter_map(|item| match item.content() {
            ItemContent::Harness(HarnessContent::FileChange { files }) => Some(files),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, expected_path);
    assert_eq!(changes[0].change, expected_kind);
}

fn verify_edit_proposal(project: &std::path::Path, index: usize, summary: &str) {
    assert!(summary.contains("src/lib.rs"));
    assert!(!summary.contains("approved source"));
    assert!(summary.contains(if index == 5 {
        "later"
    } else {
        r#""replacement\n""#
    }));
    let path = project.join("src/lib.rs");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        if index == 5 {
            "replacement\n"
        } else {
            "approved source"
        }
    );
    if index == 5 {
        std::fs::write(path, "concurrent work").unwrap();
    }
}

#[path = "support/codex-chat.rs"]
mod chat;
#[path = "support/codex-recovery.rs"]
mod recovery;
#[path = "support/codex-task.rs"]
mod task;

#[path = "support/codex-worker.rs"]
mod worker;
