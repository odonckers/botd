use super::*;
use botd_harness::{
    EnsureThread, HarnessDriver, OpenSession, Probe, Session, TurnInput,
    domain::{
        ModelId, ModelSelection, NativeThreadRef, PermissionMode, ProfileId, Tools, UserMessage,
    },
};

pub(super) fn open(thread: ThreadId) -> OpenSession {
    OpenSession {
        thread,
        cwd: "/fixture".into(),
        trusted: false,
        tools: None,
        skills: vec![],
    }
}

pub(super) fn ensure(thread: ThreadId, resume: Option<NativeThreadRef>) -> EnsureThread {
    EnsureThread {
        thread,
        model: ModelSelection {
            model: ModelId("gpt-5.4".into()),
            options: std::collections::BTreeMap::new(),
        },
        permission_mode: PermissionMode::ApprovalRequired,
        tools: Tools::all(),
        resume,
    }
}

pub(super) async fn start(session: &Session, thread: ThreadId) {
    session
        .runtime
        .start_turn(TurnInput {
            thread,
            turn: TURN,
            message: UserMessage {
                text: "fixture".into(),
                attachments: vec![],
            },
            permission_mode: PermissionMode::ApprovalRequired,
            model: ensure(thread, None).model,
        })
        .await
        .unwrap();
}

pub(super) async fn event(session: &mut Session) -> HarnessEvent {
    timeout(Duration::from_secs(8), session.events.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn shared_sessions_route_independently_and_resume_after_last_close() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::offline(ledger.clone(), isolation));
    let driver = runtime::Driver::new(ProfileId("fixture".into()), restriction);
    assert!(matches!(driver.probe().await, Probe::Ready { .. }));
    let second = ThreadId::from_u128(9);
    let mut a = driver.open_session(open(THREAD)).await.unwrap();
    let mut b = driver.open_session(open(second)).await.unwrap();
    assert!(matches!(
        driver.open_session(open(THREAD)).await,
        Err(HarnessError::ThreadInUse)
    ));
    assert_eq!(ledger.entries().unwrap().len(), 1);
    let native = a.runtime.ensure_thread(ensure(THREAD, None)).await.unwrap();
    let other = b.runtime.ensure_thread(ensure(second, None)).await.unwrap();
    assert_ne!(native, other);
    assert!(a.runtime.ensure_thread(ensure(second, None)).await.is_err());
    assert!(
        a.runtime
            .ensure_thread(ensure(THREAD, Some(other)))
            .await
            .is_err()
    );
    let (ready, rx) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        let (mut hanging, _) = request_with_body(&listener);
        ready.send(()).unwrap();
        answer(request_with_body(&listener).0);
        assert_eq!(hanging.read(&mut [0]).unwrap_or(1), 0);
    });
    start(&b, second).await;
    timeout(Duration::from_secs(8), rx).await.unwrap().unwrap();
    start(&a, THREAD).await;
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::TurnStarted { thread: THREAD, .. }
    ));
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::Delta(Delta { thread: THREAD, .. })
    ));
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::Item { thread: THREAD, .. }
    ));
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::TurnEnded {
            thread: THREAD,
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    a.runtime.close().await;
    assert_eq!(ledger.entries().unwrap().len(), 1);
    b.runtime
        .interrupt(second, TURN, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(matches!(event(&mut b).await,HarnessEvent::TurnStarted{thread,..} if thread==second));
    assert!(
        matches!(event(&mut b).await,HarnessEvent::TurnEnded{thread,outcome:TurnOutcome::Interrupted,..} if thread==second)
    );
    b.runtime.close().await;
    server.join().unwrap();
    assert_eq!(ledger.entries().unwrap().len(), 0);
    let a = driver.open_session(open(THREAD)).await.unwrap();
    assert_eq!(
        a.runtime
            .ensure_thread(ensure(THREAD, Some(native.clone())))
            .await
            .unwrap(),
        native
    );
    a.runtime.close().await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn closing_one_active_session_keeps_the_other_turn_running() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::offline(ledger.clone(), isolation));
    let driver = runtime::Driver::new(ProfileId("fixture".into()), restriction);
    let second = ThreadId::from_u128(9);
    let mut a = driver.open_session(open(THREAD)).await.unwrap();
    let mut b = driver.open_session(open(second)).await.unwrap();
    a.runtime.ensure_thread(ensure(THREAD, None)).await.unwrap();
    let native = b.runtime.ensure_thread(ensure(second, None)).await.unwrap();

    let (first, accepted) = tokio::sync::oneshot::channel();
    let (both, pending) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        let (mut hanging, _) = request_with_body(&listener);
        first.send(()).unwrap();
        let (other, _) = request_with_body(&listener);
        both.send(()).unwrap();
        // Only answer the sibling after Codex dropped the first request.
        assert_eq!(hanging.read(&mut [0]).unwrap(), 0);
        answer(other);
    });
    start(&a, THREAD).await;
    timeout(Duration::from_secs(8), accepted)
        .await
        .unwrap()
        .unwrap();
    start(&b, second).await;
    timeout(Duration::from_secs(8), pending)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(8), a.runtime.close())
        .await
        .unwrap();
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::TurnStarted {
            thread: THREAD,
            turn: TURN
        }
    ));
    assert!(matches!(
        event(&mut a).await,
        HarnessEvent::TurnEnded {
            thread: THREAD,
            turn: TURN,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    assert!(a.events.recv().await.is_none());
    assert_eq!(ledger.entries().unwrap().len(), 1);
    assert!(
        matches!(event(&mut b).await, HarnessEvent::TurnStarted {thread, turn: TURN} if thread == second)
    );
    assert!(
        matches!(event(&mut b).await, HarnessEvent::Delta(Delta{thread,..}) if thread == second)
    );
    assert!(matches!(event(&mut b).await, HarnessEvent::Item {thread,..} if thread == second));
    assert!(matches!(event(&mut b).await, HarnessEvent::TurnEnded {
        thread, turn: TURN, outcome: TurnOutcome::Completed, ..
    } if thread == second));
    server.join().unwrap();
    assert_eq!(
        b.runtime.ensure_thread(ensure(second, None)).await.unwrap(),
        native
    );
    b.runtime.close().await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}
