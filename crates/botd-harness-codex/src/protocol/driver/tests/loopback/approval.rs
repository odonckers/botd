//! Drive a decision through the same channels the engine uses.
use super::{
    sessions::{ensure, event, open, start},
    *,
};
use crate::isolation::Scope;
#[cfg(feature = "local-codex")]
use crate::transport::FilePolicy;
use botd_harness::{
    HarnessDriver, Session,
    domain::{ApprovalAction, ProfileId, RequestAnswer, RequestDetails, RequestId},
};
use std::sync::Mutex;

#[derive(PartialEq)]
enum Scenario {
    Decide,
    Interrupt,
    Cancel,
    Conflict(&'static str, &'static str),
    Expire,
    Exit,
}

async fn request_id(session: &mut Session) -> RequestId {
    let HarnessEvent::RequestOpened {
        thread: THREAD,
        turn: TURN,
        request,
        details:
            RequestDetails::Approval {
                action: ApprovalAction::FileRead,
                summary,
                options,
            },
    } = event(session).await
    else {
        panic!("expected a sample read prompt")
    };
    assert!(summary.contains("sample"));
    for id in ["accept", "decline", "cancel"] {
        assert!(options.iter().any(|o| o.id == id));
    }
    request
}

async fn answer(session: &Session, request: RequestId, option: &str) -> Result<()> {
    session
        .runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: option.into(),
            },
        )
        .await
}

async fn tool_result(session: &mut Session, status: ClosedStatus, text: &str) {
    let HarnessEvent::Item {
        thread: THREAD,
        turn: TURN,
        content: HarnessContent::Tool { .. },
        outcome: Some(outcome),
        ..
    } = event(session).await
    else {
        panic!("expected a tool result")
    };
    assert_eq!(outcome.status, status);
    let Some(botd_harness::domain::ItemResult::Tool { is_error, output }) = outcome.result else {
        panic!("expected a tool output")
    };
    assert_eq!(is_error, status == ClosedStatus::Failed);
    assert_eq!(output, json!([{"type":"inputText","text":text}]));
}

async fn withdraw(
    driver: &runtime::Driver,
    session: &mut Session,
    case: Scenario,
    first: RequestId,
) {
    if case == Scenario::Interrupt {
        // Queue an acceptance behind the interrupt before either returns.
        let (interrupted, late) = tokio::join!(
            biased;
            session.runtime.interrupt(THREAD,TURN,Duration::from_secs(3)),
            answer(session,first,"accept")
        );
        interrupted.unwrap();
        assert!(late.is_err());
    } else if let Scenario::Conflict(one, two) = case {
        let (a, b) = tokio::join!(
            biased;
            answer(session,first,one),
            answer(session,first,two)
        );
        assert!(a.is_err() && b.is_err());
    } else if case == Scenario::Cancel {
        answer(session, first, "cancel").await.unwrap();
    } else if case == Scenario::Exit {
        driver.stop_fixture().await;
    }
    let HarnessEvent::RequestWithdrawn {
        thread: THREAD,
        turn: TURN,
        request,
    } = event(session).await
    else {
        panic!("expected withdrawal")
    };
    assert_eq!(request, first);
    let HarnessEvent::TurnEnded {
        thread: THREAD,
        turn: TURN,
        outcome,
        ..
    } = event(session).await
    else {
        panic!("expected turn end")
    };
    assert!(matches!(
        (case, outcome),
        (
            Scenario::Interrupt | Scenario::Cancel,
            TurnOutcome::Interrupted
        ) | (
            Scenario::Exit | Scenario::Expire | Scenario::Conflict(..),
            TurnOutcome::Failed { .. }
        )
    ));
    assert!(answer(session, first, "accept").await.is_err());
}

async fn exercise(case: Scenario) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let scope = Arc::new(Mutex::new(Scope::new().unwrap()));
    let limit = if case == Scenario::Expire {
        Duration::from_millis(300)
    } else {
        Duration::from_secs(20)
    };
    let restriction = Restricted::offline_reads(ledger.clone(), isolation, scope.clone(), limit);
    let restriction = Arc::new(restriction);
    let resume = if case == Scenario::Decide {
        Some(botd_harness::domain::NativeThreadRef(
            seed(&restriction).await,
        ))
    } else {
        None
    };
    let driver = runtime::Driver::new(ProfileId("fixture".into()), restriction);
    let mut session = driver.open_session(open(THREAD)).await.unwrap();
    let native = session
        .runtime
        .ensure_thread(ensure(THREAD, resume.clone()))
        .await
        .unwrap();
    if let Some(original) = resume {
        assert_eq!(native, original);
    }
    let responses = if case == Scenario::Decide { 3 } else { 1 };
    let server = std::thread::spawn(move || read::serve_reads(&listener, responses));
    start(&session, THREAD).await;
    assert!(matches!(
        event(&mut session).await,
        HarnessEvent::TurnStarted {
            thread: THREAD,
            turn: TURN
        }
    ));
    let first = request_id(&mut session).await;
    assert_eq!(scope.lock().unwrap().reads(), 0);
    if case == Scenario::Decide {
        answer(&session, first, "decline").await.unwrap();
        tool_result(&mut session, ClosedStatus::Failed, "denied").await;
        let second = request_id(&mut session).await;
        assert_ne!(first, second);
        assert!(answer(&session, first, "accept").await.is_err());
        assert!(answer(&session, second, "always").await.is_err());
        assert_eq!(scope.lock().unwrap().reads(), 0);
        answer(&session, second, "accept").await.unwrap();
        assert!(answer(&session, second, "accept").await.is_err());
        tool_result(&mut session, ClosedStatus::Completed, "original").await;
        loop {
            match event(&mut session).await {
                HarnessEvent::Delta(_) | HarnessEvent::Item { .. } => {}
                HarnessEvent::TurnEnded {
                    thread: THREAD,
                    turn: TURN,
                    outcome: TurnOutcome::Completed,
                    ..
                } => break,
                _ => panic!("unexpected event after the second decision"),
            }
        }
        assert_eq!(scope.lock().unwrap().reads(), 1);
    } else {
        withdraw(&driver, &mut session, case, first).await;
        assert_eq!(scope.lock().unwrap().reads(), 0);
    }
    session.runtime.close().await;
    server.join().unwrap();
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn resumed_session_requires_a_fresh_choice_for_each_sample_read() {
    exercise(Scenario::Decide).await;
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn interrupted_or_expired_requests_cannot_read() {
    exercise(Scenario::Interrupt).await;
    exercise(Scenario::Cancel).await;
    exercise(Scenario::Expire).await;
    exercise(Scenario::Exit).await;
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn conflicting_answers_never_read_the_sample() {
    for (a, b) in [
        ("decline", "accept"),
        ("accept", "decline"),
        ("accept", "accept"),
    ] {
        exercise(Scenario::Conflict(a, b)).await;
    }
}

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn review_sends_only_the_approved_source_to_the_local_provider() {
    file_operation(FilePolicy::Source).await;
}

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn create_writes_only_after_a_second_explicit_request() {
    file_operation(FilePolicy::Create).await;
}

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn replace_needs_a_separate_read_and_edit_approval() {
    file_operation(FilePolicy::Edit).await;
}

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn syntax_check_returns_only_the_approved_status() {
    file_operation(FilePolicy::Check).await;
}

#[cfg(feature = "local-codex")]
async fn file_operation(policy: FilePolicy) {
    use crate::protocol::driver::project::Project;
    let create = matches!(policy, FilePolicy::Create);
    let edit = matches!(policy, FilePolicy::Edit);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "original").unwrap();
    let check = matches!(policy, FilePolicy::Check);
    let path = if check {
        std::fs::write(root.join("src/test.sh"), "exit 9\n").unwrap();
        "src/test.sh"
    } else if create {
        "hello.rs"
    } else {
        "src/lib.rs"
    };
    let content = (create || edit).then_some("fn main() {}\n");
    let server =
        std::thread::spawn(move || read::serve_file(&listener, 3, path, content, edit, check));
    let mut profile = Profile::launch(Arc::new(Restricted::offline(ledger.clone(), isolation)))
        .await
        .unwrap();
    profile.routes.owner.project = Some(Project::open(&root, policy).unwrap());
    let native = profile.create(THREAD, true).await.unwrap();
    profile.start(&native, TURN, "Review source").await.unwrap();
    timeout(Duration::from_secs(25), async {
        assert!(matches!(
            profile.next().await.unwrap(),
            HarnessEvent::TurnStarted { .. }
        ));
        let first = if edit {
            ("accept", "Sent to Codex once")
        } else {
            ("decline", "denied")
        };
        for (index, (option, expected)) in [first, ("accept", "Sent to Codex once")]
            .into_iter()
            .enumerate()
        {
            let request = review_proposal(
                profile.next().await.unwrap(),
                &root,
                path,
                create || (edit && index == 1),
                edit,
            );
            profile
                .answer(
                    THREAD,
                    request,
                    RequestAnswer::Choose {
                        option: option.into(),
                    },
                )
                .await
                .unwrap();
            let HarnessEvent::Item {
                outcome: Some(outcome),
                ..
            } = profile.next().await.unwrap()
            else {
                panic!("missing read result")
            };
            if check {
                check_result(outcome, index);
            } else if (create || edit) && index == 1 {
                assert_eq!(outcome.status, ClosedStatus::Completed);
                assert!(outcome.result.is_none());
                assert_eq!(
                    std::fs::read_to_string(root.join(path)).unwrap(),
                    content.unwrap()
                );
            } else {
                let Some(botd_harness::domain::ItemResult::Tool { output, .. }) = outcome.result
                else {
                    panic!("missing read output")
                };
                assert_eq!(output, json!([{"type":"inputText","text":expected}]));
            }
        }
        loop {
            match profile.next().await.unwrap() {
                HarnessEvent::TurnEnded {
                    outcome: TurnOutcome::Completed,
                    ..
                } => break,
                HarnessEvent::Delta(_) | HarnessEvent::Item { .. } => {}
                _ => panic!("unexpected review event"),
            }
        }
    })
    .await
    .unwrap();
    profile.retire().await;
    server.join().unwrap();
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[cfg(feature = "local-codex")]
fn review_proposal(
    event: HarnessEvent,
    root: &std::path::Path,
    path: &str,
    write: bool,
    edit: bool,
) -> RequestId {
    let HarnessEvent::RequestOpened {
        request,
        details: RequestDetails::Approval {
            summary, action, ..
        },
        ..
    } = event
    else {
        panic!("missing approval")
    };
    assert!(summary.contains(path));
    if std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext == "sh")
    {
        assert_eq!(action, ApprovalAction::Command);
        assert!(summary.contains("/bin/sh -n -s"));
    } else if write {
        assert_eq!(action, ApprovalAction::FileChange);
        assert!(summary.contains(r#""fn main() {}\n""#));
        if edit {
            assert_eq!(
                std::fs::read_to_string(root.join(path)).unwrap(),
                "original"
            );
        } else {
            assert!(!root.join(path).exists());
        }
    } else {
        assert_eq!(action, ApprovalAction::FileRead);
    }

    request
}

#[cfg(feature = "local-codex")]
fn check_result(outcome: botd_harness::domain::ItemOutcome, index: usize) {
    let Some(botd_harness::domain::ItemResult::Command { output, exit_code }) = outcome.result
    else {
        panic!("missing command status");
    };
    if index == 0 {
        assert_eq!((output.as_str(), exit_code), ("denied", None));
    } else {
        assert_eq!((output.as_str(), exit_code), ("syntax OK", Some(0)));
    }
}
