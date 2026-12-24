//! Use both real server sockets, an operator session and two TLS channels.
use super::*;
use botd_protocol::{PeerWorkerAction as ActionKind, RequestBody, ResponseBody, ServerFrame};
use serde_json::json;
use std::net::SocketAddr;
use support::{recv, request, send};
use tokio::net::UnixStream;

fn setup_pair(dir: &TempDir) -> LinkPair {
    let mut pair = LinkPair::new(dir);
    let account = ["USER", "LOGNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    let mac = Identity::new(pair.mac.authority.name.clone(), &account);
    for policy in [&mut pair.outbound, &mut *pair.policy.lock().unwrap()] {
        let address = mac.owner().clone();
        policy.eligible[0].address = address.clone();
        policy.link[0].scope.person.address = address.clone();
        policy.bot[0].scope.person.address = address;
    }
    configure(&mut pair, true, true);
    grant_intake(&mut pair);
    pair
}

fn profile(dir: &TempDir, pair: &LinkPair, addr: SocketAddr, worker: SocketAddr) {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    let write = |name: &str, bytes: &[u8]| {
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dir.path().join(name))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    let binding = |a: &Authority| json!({"issuer":a.issuer,"name":a.name,"key":a.key_fingerprint});
    let policy = &pair.outbound;
    let local = binding(&pair.mac.authority);
    let settings = json!({
        "version":2,"local":local,"receiver":binding(&pair.nas.authority),"connect":addr,
        "enrollment":policy.enrollment,"revision":policy.revision,"eligible":policy.eligible,
        "link":policy.link[0],"bot":policy.bot[0],
        "result":{"connect":worker,"enrollment":pair.version.enrollment,"revision":pair.version.revision,
                  "link":policy.link[1],"bot":policy.bot[1]},
    });
    write("identity.json", local.to_string().as_bytes());
    write("sender.json", settings.to_string().as_bytes());
    write("sender.der", pair.mac.cert.as_ref());
    write("sender.pk8", pair.mac.key.secret_der());
    write("receiver.der", pair.nas.cert.as_ref());
    write("transfer.token", pair.token.expose());
    let work = build_request();
    write(
        "work.json",
        json!({"title":work.title,"brief":work.brief})
            .to_string()
            .as_bytes(),
    );
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.path().join("outbox"))
        .unwrap();
}

async fn start_sender(dir: &TempDir, db: &TestDatabase) -> support::Running {
    let (root, paths, config) = support::setup(Some(db), &["server.name=mac".into()]);
    let bots = paths.path(botd_config::Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    std::fs::write(
        bots.join("chief.toml"),
        format!("id = '{}'\ninstructions = 'Review.'\n", BotId::from_u128(4)),
    )
    .unwrap();
    let mut server = botd_server::Server::start(&paths, &config, |ledger| {
        vec![support::fake_driver(ledger, None)]
    })
    .await
    .unwrap();
    server.peer_sender(dir.path(), &config).unwrap();
    run_peer_server(server, root, paths)
}

async fn call(stream: &mut UnixStream, id: u64, body: RequestBody) -> ResponseBody {
    send(stream, &request(id, body)).await;
    let ServerFrame::Response(frame) = recv(stream).await else {
        panic!("expected response to {id}")
    };
    assert_eq!(frame.id, botd_protocol::CallId(id));
    frame.body
}

#[derive(Clone, Copy)]
struct Job {
    parent: TaskId,
    task: TaskId,
    command: CommandId,
}

impl Job {
    async fn dispatch(running: &support::Running, command: CommandId) -> Self {
        let (parent, _) = support::submitted(
            support::ask(running, support::submit(988, Some("chief"), "Check")).await,
        );
        let mut stream = running.connect().await;
        let ResponseBody::PeerSendReview { review, .. } = call(
            &mut stream,
            1,
            RequestBody::ReviewPeerSend { parent, command },
        )
        .await
        else {
            panic!("review")
        };
        let ResponseBody::PeerSent { task, .. } = call(
            &mut stream,
            2,
            RequestBody::SendPeerTask {
                parent,
                command,
                review,
            },
        )
        .await
        else {
            panic!("receipt")
        };
        Self {
            parent,
            task,
            command,
        }
    }

    fn review(self, action: ActionKind) -> RequestBody {
        RequestBody::ReviewPeerWorker {
            parent: self.parent,
            task: self.task,
            command: self.command,
            action,
        }
    }

    fn confirm(self, action: ActionKind, review: CommandId) -> RequestBody {
        RequestBody::ConfirmPeerWorker {
            parent: self.parent,
            task: self.task,
            command: self.command,
            action,
            review,
        }
    }

    async fn prompt(self, stream: &mut UnixStream, id: u64, kind: ActionKind) -> CommandId {
        let ResponseBody::PeerWorkerReview {
            action,
            task,
            parent,
            command,
            summary,
            review,
        } = call(stream, id, self.review(kind)).await
        else {
            panic!("worker review")
        };
        assert_eq!(
            (action, parent, task, command),
            (kind, self.parent, self.task, self.command)
        );
        assert!(summary.0.contains(&build_request().brief));
        assert!(summary.0.contains("Worker endpoint"));
        assert!(summary.0.contains("Receiver enrollment"));
        review
    }

    async fn refuse_mismatches(self, sender: &support::Running, dir: &TempDir) {
        let mut stream = sender.connect().await;
        let first = self.prompt(&mut stream, 1, ActionKind::Present).await;
        let confirm = self.confirm(ActionKind::Present, first);
        assert!(matches!(
            support::ask(sender, confirm.clone()).await,
            ServerFrame::Error(_)
        ));
        send(
            &mut stream,
            &request(2, self.confirm(ActionKind::Receive, first)),
        )
        .await;
        assert!(matches!(recv(&mut stream).await, ServerFrame::Error(_)));
        send(&mut stream, &request(3, confirm)).await;
        assert!(matches!(recv(&mut stream).await, ServerFrame::Error(_)));
        let next = self.prompt(&mut stream, 4, ActionKind::Present).await;
        let path = dir.path().join("sender.json");
        let mut profile = std::fs::read(&path).unwrap();
        profile.push(b'\n');
        std::fs::write(&path, &profile).unwrap();
        send(
            &mut stream,
            &request(5, self.confirm(ActionKind::Present, next)),
        )
        .await;
        assert!(matches!(recv(&mut stream).await, ServerFrame::Error(_)));
    }
}

async fn operator_exchange() {
    let registry = spool();
    let pair = setup_pair(&registry);
    let (db, journal) = (TestDatabase::new(), spool());
    let (receiver, ingress) = start_receiver(&pair, &db, &journal).await;
    let addr = ingress.local_addr().unwrap();
    let desk = ingress.workers();
    let (stop, done) = tokio::sync::oneshot::channel();
    let background = tokio::spawn(ingress.run(done));
    let workers = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = spool();
    profile(&dir, &pair, addr, workers.local_addr().unwrap());
    let source = TestDatabase::new();
    let sender = start_sender(&dir, &source).await;
    let job = Job::dispatch(&sender, pair.attempt().command).await;
    let work = Handoff {
        parent: Some(job.parent),
        ..build_request()
    };
    approve_on_original_connection(&receiver, job.task, &pair.outbound.link[0].scope, &work).await;
    let decision = recorded_approval(&receiver, job.task).await.0;
    let owner = receiver_identity(&pair).local_origin();
    job.refuse_mismatches(&sender, &dir).await;
    let mut stream = sender.connect().await;
    let review = job.prompt(&mut stream, 1, ActionKind::Present).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), workers.accept())
            .await
            .is_err()
    );
    let (proof, offer) = tokio::join!(
        call(&mut stream, 2, job.confirm(ActionKind::Present, review)),
        async {
            let (socket, _) = workers.accept().await.unwrap();
            desk.offer(&owner, job.task, decision, WorkerMode::WithReturn, socket)
                .await
                .unwrap()
        }
    );
    assert!(matches!(proof, ResponseBody::PeerWorkerPresented{task,..} if task==job.task));
    let start_id = offer.id();
    let start = desk.reserve_worker(&owner, offer, start_id).await.unwrap();
    let summary = desk
        .run_for_return(&owner, start, async |job| {
            assert_eq!(job.request()?.brief, work.brief);
            Ok(SUMMARY.into())
        })
        .await
        .unwrap();
    let release_id = summary.preview(&owner).unwrap().release;
    let release = desk
        .reserve_release(&owner, summary, release_id)
        .await
        .unwrap();
    let review = job.prompt(&mut stream, 3, ActionKind::Receive).await;
    let (result, ()) = tokio::join!(
        call(&mut stream, 4, job.confirm(ActionKind::Receive, review)),
        async {
            let (socket, _) = workers.accept().await.unwrap();
            desk.send_once(&owner, release, socket).await.unwrap();
        }
    );
    let ResponseBody::PeerWorkerResult {
        parent,
        task,
        command,
        start,
        release,
        text,
    } = result
    else {
        panic!("summary")
    };
    assert_eq!((parent, task, command), (job.parent, job.task, job.command));
    assert_eq!((start, release), (start_id, release_id));
    assert_eq!(text.0, SUMMARY);
    for action in [ActionKind::Receive, ActionKind::Present] {
        assert!(matches!(
            support::ask(&sender, job.review(action)).await,
            ServerFrame::Error(_)
        ));
    }
    let saved = std::fs::read_to_string(dir.path().join("outbox/outbox.json")).unwrap();
    assert!(saved.contains(&release_id.to_string()));
    assert!(!saved.contains(SUMMARY));
    stop.send(()).unwrap();
    background.await.unwrap().unwrap();
    sender.stop().await;
    receiver.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn local_owner_confirms_presentation_then_receives_only_the_released_result() {
    tokio::time::timeout(Duration::from_secs(60), Box::pin(operator_exchange()))
        .await
        .unwrap();
}
