use super::Transport;
use botd_harness::{ProcessLedger, ProgramSpec, ServerInstanceId, Stderr};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

const CALL: &str = r#"{"id":1,"method":"initialize","params":{}}"#;
const NOTE: &str = r#"{"method":"initialized"}"#;
const REPLY: &str = r#"{"id":1,"result":{}}"#;

struct Fixture {
    _home: tempfile::TempDir,
    ledger: Arc<ProcessLedger>,
    io: Transport,
}

impl Fixture {
    async fn new(script: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let ledger =
            ProcessLedger::open(&home.path().join("ledger"), ServerInstanceId::random()).unwrap();
        let io = Transport::spawn(
            &ledger,
            ProgramSpec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                env: vec![],
                cwd: home.path().to_owned(),
                thread: None,
                stderr: Stderr::Piped,
            },
        )
        .await
        .unwrap();
        Self {
            _home: home,
            ledger,
            io,
        }
    }

    fn stopped(&self) {
        assert_eq!(self.ledger.entries().unwrap(), []);
    }
}

#[tokio::test]
async fn interleaved_notifications_do_not_settle_the_call() {
    let mut f = Fixture::new(
        r#"read -r request
printf '%s\n' '{"method":"progress","params":{},"emittedAtMs":1797894605195}' '{"id":1,"result":{}}'
read -r ready
[ "$ready" = '{"method":"initialized"}' ] && echo '{"method":"ready"}'
read -r eof"#,
    )
    .await;
    f.io.send(CALL).await.unwrap();
    assert_eq!(
        f.io.receive().await.unwrap(),
        r#"{"method":"progress","params":{},"emittedAtMs":1797894605195}"#
    );
    assert_eq!(f.io.receive().await.unwrap(), REPLY);
    f.io.send(NOTE).await.unwrap();
    assert_eq!(f.io.receive().await.unwrap(), r#"{"method":"ready"}"#);
    f.io.shutdown().await;
    f.stopped();
    assert!(f.io.send(CALL).await.is_err());
}

#[tokio::test]
async fn unexpected_calls_wrong_ids_and_ambiguous_frames_retire_the_process() {
    for bad in [
        r#"{"id":1,"method":"item/commandExecution/requestApproval","params":{}}"#,
        r#"{"id":"1","result":{}}"#,
        r#"{"id":2,"result":{}}"#,
        r#"{"id":1,"result":{},"emittedAtMs":1}"#,
        r#"{"method":"progress","params":{},"emittedAtMs":"1"}"#,
        r#"{"id":2,"id":1,"result":{}}"#,
        r#"{"id":1,"result":{},"error":{}}"#,
        "not json",
    ] {
        let mut f = Fixture::new(&format!("read -r request; echo '{bad}'; read -r more")).await;
        f.io.send(CALL).await.unwrap();
        assert!(f.io.receive().await.is_err(), "{bad}");
        f.stopped();
        assert!(f.io.receive().await.is_err());
    }
}

#[tokio::test]
async fn eof_does_not_commit_a_partial_reply_or_expose_diagnostics() {
    let mut f = Fixture::new(
        r#"read -r request; echo private-fixture >&2; printf '%s' '{"id":1,"result":{}}'"#,
    )
    .await;
    f.io.send(CALL).await.unwrap();
    let error = f.io.receive().await.unwrap_err();
    assert!(!error.to_string().contains("private-fixture"));
    f.stopped();
}

#[tokio::test]
async fn cancelled_read_preserves_the_prefix() {
    let mut f = Fixture::new(
        r#"read -r request; printf '%s' '{"id":'; read -r ready; echo '1,"result":{}}'"#,
    )
    .await;
    f.io.send(CALL).await.unwrap();
    assert!(
        timeout(Duration::from_millis(50), f.io.receive())
            .await
            .is_err()
    );
    f.io.send(NOTE).await.unwrap();
    assert_eq!(f.io.receive().await.unwrap(), REPLY);
}

#[tokio::test]
async fn duplicate_replies_and_reused_call_ids_fail_closed() {
    for duplicate_reply in [false, true] {
        let mut f = Fixture::new(&format!(
            "read -r request; echo '{REPLY}'; echo '{REPLY}'; read -r more"
        ))
        .await;
        f.io.send(CALL).await.unwrap();
        assert_eq!(f.io.receive().await.unwrap(), REPLY);
        if duplicate_reply {
            assert!(f.io.receive().await.is_err());
        } else {
            assert!(f.io.send(CALL).await.is_err());
        }
        f.stopped();
    }
}

#[tokio::test]
async fn large_or_multiline_frames_are_terminal() {
    let mut f = Fixture::new("while :; do printf '%8192s' x; done").await;
    timeout(Duration::from_secs(5), f.io.receive())
        .await
        .unwrap()
        .unwrap_err();
    f.stopped();
    for bad in [format!("{CALL}\n{NOTE}"), " ".repeat(super::MAX_FRAME + 1)] {
        let mut f = Fixture::new("read -r request").await;
        assert!(f.io.send(&bad).await.is_err());
        f.stopped();
    }
}

#[tokio::test]
async fn interrupted_write_cannot_be_resumed_on_a_partial_frame() {
    let mut f = Fixture::new("exec /bin/sleep 30").await;
    let large = format!(
        r#"{{"id":1,"method":"test","params":"{}"}}"#,
        "x".repeat(super::MAX_FRAME / 2)
    );
    assert!(
        timeout(Duration::from_millis(100), f.io.send(&large))
            .await
            .is_err()
    );
    f.stopped();
    assert!(f.io.send(CALL).await.is_err());
}

#[tokio::test]
async fn dropping_transport_retires_the_ledger_process() {
    let f = Fixture::new("exec /bin/sleep 30").await;
    let entry = f.ledger.entries().unwrap().pop().unwrap();
    assert_eq!(
        botd_harness::start_time(entry.pid),
        Some(entry.start_time.clone())
    );
    drop(f.io);
    assert_eq!(f.ledger.entries().unwrap(), []);
    timeout(Duration::from_secs(5), async {
        while botd_harness::start_time(entry.pid).as_ref() == Some(&entry.start_time) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
