//! Restart a separate sender while a committed reply is held by the receiver.
use super::*;
use botd_server::links::outbox::Outbox;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, Command};

const CHILD: &str = "BOTD_TEST_OUTBOX_SENDER";

#[derive(serde::Serialize, serde::Deserialize)]
struct Fixture {
    sender: Vec<u8>,
    receiver: Vec<u8>,
    key: Vec<u8>,
    token: [u8; 32],
    enrollment: Uuid,
    port: u16,
    retry: bool,
}

async fn run_sender() {
    let f: Fixture = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let authority = |name: &str, id, cert: &CertificateDer<'_>| Authority {
        issuer: Uuid::from_u128(id),
        name: DaemonName::new(name).unwrap(),
        key_fingerprint: fingerprint(cert).unwrap(),
    };
    let sender = CertificateDer::from(f.sender);
    let receiver = CertificateDer::from(f.receiver);
    let route = Route {
        from: authority("mac", 1, &sender),
        to: authority("nas", 2, &receiver),
    };
    let endpoint = Endpoint::new(
        route.from.clone(),
        sender,
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(f.key)),
    )
    .unwrap();
    let remote = Remote::new(route.to.clone(), receiver).unwrap();
    let scope = handoff_scope(&route);
    let policy = handoff_policy(
        &route,
        Grant {
            scope: scope.clone(),
            expires: Timestamp(i64::MAX),
        },
        Version {
            enrollment: f.enrollment,
            revision: std::num::NonZeroU64::MIN,
        },
    );
    let command = CommandId::from_u128(6);
    let attempt = Attempt {
        route: &route,
        scope: &scope,
        command,
        enrollment: f.enrollment,
        revision: policy.revision,
        generation: policy.generation,
        now: Timestamp(10),
        hops: Hops::new(1),
    };
    let mut queue = Outbox::open(std::path::Path::new("."), &route.from).unwrap();
    if f.retry {
        assert_eq!(queue.pending().unwrap(), [command]);
        queue
            .reauthorize(&policy, &attempt, &build_request())
            .unwrap();
    } else {
        queue.enqueue(&policy, &attempt, &build_request()).unwrap();
    }
    let socket = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
    queue
        .send(command, &endpoint, socket, &remote, &f.token, &policy)
        .await
        .unwrap();
    assert!(f.retry);
}

async fn spawn_sender(pair: &LinkPair, spool: &tempfile::TempDir, port: u16, retry: bool) -> Child {
    let fixture = Fixture {
        sender: pair.mac.cert.to_vec(),
        receiver: pair.nas.cert.to_vec(),
        key: pair.mac.key.secret_der().to_vec(),
        token: *pair.token.expose(),
        enrollment: pair.outbound.enrollment,
        port,
        retry,
    };
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "outbox_crash::sender_exit_between_commit_and_reply",
        ])
        .env(CHILD, "1")
        .current_dir(spool.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // Pass only disposable credentials through a private pipe.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&fixture).unwrap())
        .await
        .unwrap();
    child
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sender_exit_between_commit_and_reply() {
    if std::env::var_os(CHILD).is_some() {
        run_sender().await;
        return;
    }
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let spool = tempfile::tempdir().unwrap();
    std::fs::set_permissions(spool.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut pair = LinkPair::new(&dir);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut first = None;
    for retry in [false, true] {
        let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
        let mut child =
            spawn_sender(&pair, &spool, listener.local_addr().unwrap().port(), retry).await;
        let (socket, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let incoming = pair
            .nas
            .endpoint()
            .receive_handoff(
                socket,
                &pair.mac.remote(),
                Arc::clone(&pair.links),
                Arc::clone(&pair.policy),
            )
            .await
            .unwrap();
        let prepared = incoming.commit(&engine).await.unwrap();
        let committed = db.session().scalar("SELECT task_id FROM peer_receipts");
        if retry {
            prepared.send().await.unwrap();
            assert!(child.wait().await.unwrap().success());
            assert_eq!(first.as_ref(), Some(&committed));
            let queue = Outbox::open(spool.path(), &pair.mac.authority).unwrap();
            let task = queue.confirmed(pair.attempt().command).unwrap().unwrap();
            assert_eq!(task.to_string(), committed);
            assert_one_queued_task(&engine, &db, task).await;
        } else {
            first = Some(committed);
            child.kill().await.unwrap();
            assert_eq!(child.wait().await.unwrap().signal(), Some(9));
            drop(prepared);
        }
        engine.shutdown().await;
        drop(engine);
        pair = pair.reopen(&dir);
    }
}
