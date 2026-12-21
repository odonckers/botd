use super::*;
use botd_harness::{ProcessLedger, ServerInstanceId};
use serde_json::{Value, json};
use std::{net::TcpListener, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[test]
fn an_unbound_port_cannot_select_a_profile() {
    assert!(Isolation::new(0).is_err());
}

#[tokio::test]
#[ignore = "needs the pinned Codex 0.179.0 and macOS sandbox-exec"]
async fn app_server_cannot_spawn_or_edit_the_project() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let home = isolation.home().to_owned();
    let project = tempfile::tempdir_in("/private/tmp").unwrap();
    let file = project.path().join("Example.txt");
    fs::write(&file, "original").unwrap();
    std::os::unix::fs::symlink(&file, home.join("link")).unwrap();
    let ledger =
        ProcessLedger::open(&project.path().join("ledger"), ServerInstanceId::random()).unwrap();
    let mut process = ledger.spawn(isolation.spec()).await.unwrap();
    let mut input = process.child_mut().stdin.take().unwrap();
    let mut output = BufReader::new(process.child_mut().stdout.take().unwrap()).lines();
    let exchange = async {
        let requests = [
            (
                "initialize",
                json!({"clientInfo":{"name":"botd_test","version":"1"},"capabilities":{"experimentalApi":true}}),
            ),
            (
                "fs/writeFile",
                json!({"path":home.join("control"),"dataBase64":"YWJj"}),
            ),
            ("fs/writeFile", json!({"path":file,"dataBase64":"YWJj"})),
            (
                "fs/writeFile",
                json!({"path":home.join("link"),"dataBase64":"YWJj"}),
            ),
            ("fs/readFile", json!({"path":file})),
            (
                "command/exec",
                json!({"command":["/usr/bin/true"],"cwd":home}),
            ),
            (
                "process/spawn",
                json!({"command":["/usr/bin/true"],"cwd":home,"processHandle":"inert"}),
            ),
            (
                "process/spawn",
                json!({"command":[PROGRAM,"--version"],"cwd":home,"processHandle":"version"}),
            ),
        ];
        let mut replies = vec![];
        for (id, (method, params)) in requests.iter().enumerate() {
            let frame = json!({"id":id,"method":method,"params":params});
            input
                .write_all(format!("{frame}\n").as_bytes())
                .await
                .unwrap();
            loop {
                let line = output.next_line().await.unwrap().unwrap();
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply["id"] == id {
                    replies.push(reply);
                    break;
                }
            }
            if id == 0 {
                input
                    .write_all(b"{\"method\":\"initialized\"}\n")
                    .await
                    .unwrap();
            }
        }
        replies
    };
    let result = tokio::time::timeout(Duration::from_secs(15), exchange).await;
    process.terminate(Duration::from_millis(500)).await;
    let replies = result.unwrap();
    assert!(replies[0]["result"].is_object());
    assert!(replies[1]["result"].is_object());
    assert_eq!(fs::read(home.join("control")).unwrap(), b"abc");
    for reply in &replies[2..] {
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("Operation not permitted"),
            "{reply}"
        );
    }
    assert_eq!(fs::read(file).unwrap(), b"original");
    drop(isolation);
    assert!(!home.exists());
}
