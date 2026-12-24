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
        r#"{"id":1,"result":{"turn":{"id":"first","id":"second"}}}"#,
        r#"{"method":"turn/completed","params":{"threadId":"first","threadId":"second"}}"#,
        r#"{"method":"item","params":[{"x":1,"\u0078":2}]}"#,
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

const TOOL: &str = r#"{"id":9,"method":"item/tool/call","params":{"supportedResultFormat":"structuredContent","threadId":"t","turnId":"u","callId":"c","namespace":null,"tool":"botd_read","arguments":{"path":"sample"}}}"#;

async fn callback(frame: &str) -> Fixture {
    Fixture::new(&format!("echo '{frame}'; read -r answer; echo '{{\"method\":\"observed\",\"params\":'\"$answer\"'}}'; read -r done")).await
}

async fn prompt(io: &mut Transport) -> super::Prompt {
    let super::Incoming::Approval(prompt) = io
        .receive_file("t", "u", super::FilePolicy::Sample)
        .await
        .unwrap()
    else {
        panic!("expected approval")
    };
    assert_eq!(prompt.call_id(), "c");
    assert_eq!(prompt.path(), "sample");
    prompt
}

#[tokio::test]
async fn only_one_matching_approval_can_read_the_fixture() {
    use super::Decision::{Accept, Cancel, Decline};
    for (decision, success, text) in [
        (Accept, true, "original"),
        (Decline, false, "denied"),
        (Cancel, false, "denied"),
    ] {
        let mut f = callback(TOOL).await;
        let token = prompt(&mut f.io).await;
        let mut opened = false;
        f.io.answer_file(token, decision, |path| {
            assert_eq!(path, "sample");
            opened = true;
            Ok("original".into())
        })
        .await
        .unwrap();
        assert_eq!(opened, success);
        let frame: serde_json::Value =
            serde_json::from_str(&f.io.receive().await.unwrap()).unwrap();
        assert_eq!(
            frame["params"],
            serde_json::json!({"id":9,"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}})
        );
    }
}

#[tokio::test]
async fn ordinary_receives_and_unexpected_tool_calls_fail_closed() {
    let mut f = callback(TOOL).await;
    assert!(f.io.receive().await.is_err());
    f.stopped();
    for bad in [
        TOOL.replace("item/tool/call", "other"),
        TOOL.replace("\"t\"", "\"other\""),
        TOOL.replace("\"u\"", "\"other\""),
        TOOL.replace("\"c\"", "\" \""),
        TOOL.replace("null", "\"other\""),
        TOOL.replace("botd_read", "botd_write"),
        TOOL.replace("sample", "../sample"),
        TOOL.replace("\"path\"", "\"path\":\"other\",\"path\""),
        TOOL.replace("{\"path\":\"sample\"}", "[\"sample\"]"),
        TOOL.replace("\"path\"", "\"persist\":true,\"path\""),
    ] {
        let mut f = callback(&bad).await;
        assert!(
            f.io.receive_file("t", "u", super::FilePolicy::Sample)
                .await
                .is_err()
        );
        f.stopped();
    }
}

#[tokio::test]
async fn prompt_cannot_cross_processes_or_recycle_an_id() {
    use super::Decision::{Accept, Decline};
    let mut a = callback(TOOL).await;
    let old = prompt(&mut a.io).await;
    drop(a.io);
    let mut b = callback(TOOL).await;
    let _current = prompt(&mut b.io).await;
    assert!(
        b.io.answer_file(old, Accept, |_| panic!("stale"))
            .await
            .is_err()
    );
    b.stopped();
    for next in [
        TOOL.replace(":9,", ":10,"),
        TOOL.replace("\"c\"", "\"fresh\""),
    ] {
        let mut f = Fixture::new(&format!(
            "echo '{TOOL}'; read -r answer; echo '{next}'; read -r more"
        ))
        .await;
        let token = prompt(&mut f.io).await;
        f.io.answer_file(token, Decline, |_| panic!("declined"))
            .await
            .unwrap();
        assert!(
            f.io.receive_file("t", "u", super::FilePolicy::Sample)
                .await
                .is_err()
        );
        f.stopped();
    }
}

#[tokio::test]
async fn prompt_from_an_exited_child_cannot_trigger_a_read() {
    let mut f = Fixture::new(&format!("echo '{TOOL}'")).await;
    let token = prompt(&mut f.io).await;
    let child = f.io.0.as_mut().unwrap().process.child_mut();
    timeout(Duration::from_secs(3), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        f.io.answer_file(token, super::Decision::Accept, |_| panic!("exited"))
            .await
            .is_err()
    );
    f.stopped();
}

#[tokio::test]
async fn pending_withdrawals_and_eof_disarm_the_reader() {
    for frame in [
        "serverRequest/resolved",
        "turn/completed",
        "turn/started",
        "thread/closed",
        "item/completed",
        "error",
        "eof",
        "duplicate",
        "malformed",
    ] {
        let next = match frame {
            "eof" => "exit 0".to_owned(),
            "duplicate" => format!("echo '{TOOL}'; read -r done"),
            "malformed" => "echo broken; read -r done".into(),
            _ => format!("echo '{{\"method\":\"{frame}\",\"params\":{{}}}}'; read -r done"),
        };
        let mut f = Fixture::new(&format!("echo '{TOOL}'; {next}")).await;
        let token = prompt(&mut f.io).await;
        assert!(f.io.receive_pending().await.is_err());
        f.stopped();
        assert!(
            f.io.answer_file(token, super::Decision::Accept, |_| panic!("stale"))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn pending_monitor_preserves_approval_only_after_complete_notifications() {
    let progress = r#"{"method":"thread/tokenUsage/updated","params":{}}"#;
    for partial in [false, true] {
        let prefix = if partial { "{" } else { "" };
        let mut f = Fixture::new(&format!(
            "echo '{TOOL}'; echo '{progress}'; printf '%s' '{prefix}'; read -r done"
        ))
        .await;
        let token = prompt(&mut f.io).await;
        assert_eq!(f.io.receive_pending().await.unwrap(), progress);
        assert!(
            timeout(Duration::from_millis(100), f.io.receive_pending())
                .await
                .is_err()
        );
        let result =
            f.io.answer_file(token, super::Decision::Accept, |_| {
                assert!(!partial);
                Ok("original".to_owned())
            })
            .await;
        assert_eq!(result.is_err(), partial);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn killed_server_ends_the_pending_monitor() {
    let mut f = callback(TOOL).await;
    let _token = prompt(&mut f.io).await;
    f.io.stop_fixture();
    timeout(Duration::from_secs(3), f.io.receive_pending())
        .await
        .unwrap()
        .unwrap_err();
    f.stopped();
}

#[cfg(feature = "local-codex")]
#[test]
fn file_tools_require_the_matching_policy_and_exact_arguments() {
    use super::{FilePolicy, fixture::Calls};
    let begin = |frame: &str, policy| Calls::default().begin(frame, "t", "u", policy);
    let create = TOOL.replace("botd_read", "botd_create").replace(
        r#""path":"sample""#,
        r#""path":"new.rs","content":"fn main() {}""#,
    );
    let check = TOOL
        .replace("botd_read", "botd_check")
        .replace("sample", "test.sh");
    assert!(begin(&check, FilePolicy::Check).is_ok());
    for policy in [
        FilePolicy::Source,
        FilePolicy::Edit,
        FilePolicy::Create,
        FilePolicy::Sample,
    ] {
        assert!(begin(&check, policy).is_err());
    }
    for frame in [
        check.replace("test.sh", "lib.rs"),
        check.replace("botd_check", "exec_command"),
        check.replace(r#""path""#, r#""args":["-c"],"path""#),
        check.replace(r#""path""#, r#""command":"echo","path""#),
        create.replace("botd_create", "botd_check"),
        create.clone(),
    ] {
        assert!(begin(&frame, FilePolicy::Check).is_err());
    }
    let edit = create.replace("botd_create", "botd_edit");
    assert!(begin(&edit, FilePolicy::Edit).is_ok());
    for policy in [FilePolicy::Source, FilePolicy::Create, FilePolicy::Sample] {
        assert!(begin(&edit, policy).is_err());
    }
    assert!(begin(&create, FilePolicy::Edit).is_err());
    assert!(begin(&create, FilePolicy::Create).is_ok());
    assert!(begin(&create, FilePolicy::Sample).is_err());
    assert!(begin(&create, FilePolicy::Source).is_err());
    for frame in [
        create.replace("botd_create", "botd_read"),
        create.replace("botd_create", "botd_write"),
        TOOL.replace("botd_read", "botd_create"),
        create.replace(r#""content":"fn main() {}""#, r#""content":null"#),
        create.replace("fn main() {}", &"x".repeat(4097)),
        create.replace(r#""path":"new.rs""#, r#""path":"a.rs","path":"new.rs""#),
        create.replace(r#""path":"new.rs""#, r#""overwrite":true,"path":"new.rs""#),
    ] {
        assert!(begin(&frame, FilePolicy::Create).is_err());
        assert!(begin(&frame.replace("botd_create", "botd_edit"), FilePolicy::Edit).is_err());
    }
}
