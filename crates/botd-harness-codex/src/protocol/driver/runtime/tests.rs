use super::*;
use botd_harness::{ProcessLedger, ServerInstanceId, ThreadDisposition, domain::TurnOutcome};
use tokio::time::timeout;

async fn open(commands: &Commands, thread: ThreadId) -> Session {
    let (tx, rx) = oneshot::channel();
    assert!(
        commands
            .send(Command::Open(
                thread,
                commands.clone(),
                super::super::OwnerSession::default(),
                tx
            ))
            .is_ok()
    );
    rx.await.unwrap().unwrap()
}

async fn close_first(script: &'static str, confirmed: bool) {
    let home = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(home.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::scripted(
        ledger.clone(),
        home.path().to_owned(),
        script,
    ));
    let profile = Profile {
        transport: restriction.spawn().await.unwrap(),
        restriction,
        id: 0,
        routes: super::super::tests::running(),
        pending: None,
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(run(profile, rx));
    let first = ThreadId::from_u128(1);
    let second = ThreadId::from_u128(3);
    let mut a = open(&tx, first).await;
    let mut b = open(&tx, second).await;
    a.runtime.close().await;
    if confirmed {
        assert_eq!(ledger.entries().unwrap().len(), 1);
        assert!(
            matches!(a.events.recv().await, Some(HarnessEvent::TurnEnded {
            thread, outcome: TurnOutcome::Interrupted, ..
        }) if thread == first)
        );
        assert!(
            matches!(b.events.recv().await, Some(HarnessEvent::TurnEnded {
            thread, outcome: TurnOutcome::Completed, ..
        }) if thread == second)
        );
        b.runtime.close().await;
    } else {
        assert!(tx.is_closed());
        for (id, session) in [(first, &mut a), (second, &mut b)] {
            assert!(
                matches!(session.events.recv().await, Some(HarnessEvent::TurnEnded {
                thread, outcome: TurnOutcome::Failed { .. }, disposition: ThreadDisposition::Broken, ..
            }) if thread == id)
            );
        }
    }
    worker.await.unwrap();
    assert!(a.events.recv().await.is_none());
    assert!(b.events.recv().await.is_none());
    assert_eq!(ledger.entries().unwrap(), []);
}

#[tokio::test]
async fn close_routes_sibling_completion_before_interrupt_reply() {
    let script = r#"read -r request
case "$request" in
    *'"turn/interrupt"'*'"threadId":"first"'*'"turnId":"active"'*) ;;
    *) exit 1 ;;
esac
echo '{"method":"turn/completed","params":{"threadId":"second","turn":{"id":"active","status":"completed"}}}'
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#;
    timeout(Duration::from_secs(8), close_first(script, true))
        .await
        .unwrap();
}

#[tokio::test]
async fn lost_interrupt_confirmation_fails_both_turns_once() {
    let script = r#"read -r request
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"stale","status":"interrupted"}}}'"#;
    timeout(Duration::from_secs(8), close_first(script, false))
        .await
        .unwrap();
}

mod commands;
