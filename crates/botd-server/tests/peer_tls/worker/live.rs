//! A real listener owns the journal. Submit over TLS, approve on the
//! daemon's Unix socket, then use the independent trusted service path.
use super::*;
use botd_server::links::{
    Ingress,
    transport::{WorkerDesk, WorkerMode},
};

#[derive(Clone, Copy)]
enum Outcome {
    Return,
    Cancel,
    Revoke,
}

struct Selection<'a> {
    pair: &'a LinkPair,
    work: &'a Handoff,
    desk: &'a WorkerDesk,
    owner: &'a botd_domain::Origin,
    task: TaskId,
    decision: CommandId,
    mode: WorkerMode,
}

impl Selection<'_> {
    async fn offer(&self, intake: &ResultIntake<'_>) -> Result<WorkerOffer, PeerError> {
        let (client, server) = sockets().await;
        let pair = self.pair;
        let mac = pair.mac.endpoint();
        let remote = pair.nas.remote();
        let command = pair.attempt().command;
        let task = intake.outbox.confirmed(command).unwrap().unwrap();
        let (sent, result) = tokio::join!(
            intake.present_worker(command, task, client, &mac, &remote, pair.token.expose()),
            self.desk
                .offer(self.owner, self.task, self.decision, self.mode, server)
        );
        sent.unwrap();
        result
    }

    async fn check_channel(&self, intake: &ResultIntake<'_>, addr: std::net::SocketAddr) {
        let pair = self.pair;
        let mac = pair.mac.endpoint();
        let nas = pair.nas.remote();
        let command = pair.attempt().command;
        // Neither direction can mistake one channel for the other.
        let socket = TcpStream::connect(addr).await.unwrap();
        assert!(
            intake
                .present_worker(command, self.task, socket, &mac, &nas, pair.token.expose())
                .await
                .is_err()
        );
        let (client, server) = sockets().await;
        let attempt = pair.attempt();
        let (_, result) = tokio::join!(
            mac.send_handoff(
                client,
                &nas,
                pair.token.expose(),
                &pair.outbound,
                &attempt,
                self.work
            ),
            self.desk
                .offer(self.owner, self.task, self.decision, self.mode, server)
        );
        assert!(result.is_err());

        // A second outbox can confirm identical work even with the wrong
        // receiver pin. Its presentation cannot obtain a start offer.
        let dir = spool();
        let mut other = Outbox::open(dir.path(), &pair.mac.authority).unwrap();
        let mut stale = pair.version;
        stale.revision = stale.revision.checked_add(1).unwrap();
        other
            .enqueue_for_result(&pair.outbound, &attempt, self.work, stale)
            .unwrap();
        assert_eq!(submit(&mut other, pair, addr).await, self.task);
        let wrong = ResultIntake {
            outbox: &mut other,
            engine: intake.engine,
            owner: intake.owner,
            policy: intake.policy.clone(),
        };
        assert!(matches!(self.offer(&wrong).await, Err(PeerError::Conflict)));
        assert_eq!(intake.outbox.confirmed(command).unwrap(), Some(self.task));
        assert_eq!(intake.outbox.result_reservation(command).unwrap(), None);
    }

    async fn confirm_start(
        &mut self,
        running: &support::Running,
        identity: &Identity,
        intake: &ResultIntake<'_>,
        addr: std::net::SocketAddr,
    ) -> (WorkerStart, CommandId) {
        let (pair, work, workers, task, mode, owner) = (
            self.pair, self.work, self.desk, self.task, self.mode, self.owner,
        );
        let parent = work.parent.unwrap();
        assert!(self.offer(intake).await.is_err());
        approve_on_original_connection(running, task, &pair.outbound.link[0].scope, work).await;
        assert!(self.offer(intake).await.is_err());
        self.decision = recorded_approval(running, task).await.0;
        if mode == WorkerMode::WithReturn {
            self.check_channel(intake, addr).await;
        }
        self.task = parent;
        assert!(self.offer(intake).await.is_err());
        self.task = task;
        let phone = identity.device_origin(DeviceName::new("phone").unwrap());
        let (_client, socket) = sockets().await;
        assert!(matches!(
            workers
                .offer(&phone, task, self.decision, WorkerMode::Local, socket)
                .await,
            Err(PeerError::Denied(Denial::InvalidOrigin))
        ));
        if mode == WorkerMode::Local {
            self.mode = WorkerMode::WithReturn;
            assert!(self.offer(intake).await.is_err());
            self.mode = mode;
        }
        let wrong = self.offer(intake).await.unwrap();
        assert_eq!(wrong.mode(), mode);
        assert!(
            workers
                .reserve_worker(owner, wrong, self.decision)
                .await
                .is_err()
        );

        let first = self.offer(intake).await.unwrap();
        let second = self.offer(intake).await.unwrap();
        let (a, b) = (first.id(), second.id());
        let (one, two) = tokio::join!(
            workers.reserve_worker(owner, first, a),
            workers.reserve_worker(owner, second, b),
        );
        let (start, id) = match (one, two) {
            (Ok(start), Err(PeerError::Conflict)) => (start, a),
            (Err(PeerError::Conflict), Ok(start)) => (start, b),
            _ => panic!("exactly one reservation expected"),
        };
        assert!(self.offer(intake).await.is_err());
        (start, id)
    }

    async fn return_once(
        &self,
        running: &support::Running,
        start: WorkerStart,
        id: CommandId,
        sender: &Engine,
        outbox: &mut Outbox,
    ) -> CommandId {
        let (pair, work, workers, task, owner) =
            (self.pair, self.work, self.desk, self.task, self.owner);
        let parent = work.parent.unwrap();
        let command = pair.attempt().command;
        let mac = pair.mac.endpoint();
        let nas = pair.nas.remote();
        let offer = workers
            .run_for_return(owner, start, async |job| {
                assert_eq!(job.id(), id);
                assert_eq!(job.request()?.brief, work.brief);
                assert_eq!(recorded_approval(running, task).await.0, self.decision);
                Ok(SUMMARY.into())
            })
            .await
            .unwrap();
        let preview = offer.preview(owner).unwrap();
        assert_eq!(preview.text, SUMMARY);
        assert_eq!(preview.parent, parent);
        let confirmation = preview.release;
        let release = workers
            .reserve_release(owner, offer, confirmation)
            .await
            .unwrap();
        let by = sender.identity().local_origin();
        let intake = ResultIntake {
            outbox,
            engine: sender,
            owner: &by,
            policy: Arc::new(Mutex::new(pair.outbound.clone())),
        };
        let (client, socket) = sockets().await;
        let mut shown = 0;
        let (result, sent) = tokio::join!(
            intake.receive_once(
                command,
                client,
                &mac,
                &nas,
                pair.token.expose(),
                |summary| {
                    shown += 1;
                    assert_eq!(summary.text, SUMMARY);
                    assert_eq!(summary.task, task);
                    assert_eq!(summary.parent, parent);
                    assert_eq!(summary.release, confirmation);
                    Ok(())
                }
            ),
            workers.send_once(owner, release, socket)
        );
        sent.unwrap();
        result.unwrap();
        assert_eq!(shown, 1);
        confirmation
    }
}

async fn start_receiver(
    pair: &LinkPair,
    db: &TestDatabase,
    journal: &TempDir,
) -> (support::Running, Ingress) {
    let (root, paths, config) = support::setup(Some(db), &["server.name=nas".into()]);
    write_builder(&paths);
    let mut server = botd_server::Server::start(&paths, &config, |ledger| {
        vec![support::fake_driver(ledger, None)]
    })
    .await
    .unwrap();
    let desk = server
        .peer_reviews(Decisions::open(journal.path(), &pair.nas.authority).unwrap())
        .unwrap();
    let ingress = Ingress::bind(
        ([127, 0, 0, 1], 0).into(),
        pair.nas.endpoint(),
        pair.mac.remote(),
        pair.links.clone(),
        pair.policy.clone(),
        desk,
    )
    .await
    .unwrap();
    (run_peer_server(server, root, paths), ingress)
}

async fn submit(outbox: &mut Outbox, pair: &LinkPair, addr: std::net::SocketAddr) -> TaskId {
    let command = pair.attempt().command;
    let mac = pair.mac.endpoint();
    let nas = pair.nas.remote();
    outbox
        .send(
            command,
            &mac,
            TcpStream::connect(addr).await.unwrap(),
            &nas,
            pair.token.expose(),
            &pair.outbound,
        )
        .await
        .unwrap()
}

fn receiver_identity(pair: &LinkPair) -> Identity {
    let account = ["USER", "LOGNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    Identity::new(pair.nas.authority.name.clone(), &account)
}

async fn exercise_live(outcome: Outcome) {
    let sender_root = tempfile::tempdir().unwrap();
    let sender_db = TestDatabase::new();
    let sender = chief(&sender_root, &sender_db).await;
    let parent = parent_task(&sender).await;
    let work = Handoff {
        parent: Some(parent),
        ..build_request()
    };
    let registry = spool();
    let mut pair = LinkPair::new(&registry);
    let mode = match outcome {
        Outcome::Return => WorkerMode::WithReturn,
        Outcome::Cancel | Outcome::Revoke => WorkerMode::Local,
    };
    configure(&mut pair, true, mode == WorkerMode::WithReturn);
    grant_intake(&mut pair);
    let dir = spool();
    let mut outbox = Outbox::open(dir.path(), &pair.mac.authority).unwrap();
    outbox
        .enqueue_for_result(&pair.outbound, &pair.attempt(), &work, pair.version)
        .unwrap();

    let db = TestDatabase::new();
    let journal = spool();
    let (running, ingress) = start_receiver(&pair, &db, &journal).await;
    let workers = ingress.workers();
    let addr = ingress.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let listener = tokio::spawn(ingress.run(stopped));
    let command = pair.attempt().command;
    let task = submit(&mut outbox, &pair, addr).await;
    let identity = receiver_identity(&pair);
    let owner = identity.local_origin();
    let mut selected = Selection {
        pair: &pair,
        work: &work,
        desk: &workers,
        owner: &owner,
        task,
        decision: CommandId::from_u128(13),
        mode,
    };
    let by = sender.identity().local_origin();
    let intake = ResultIntake {
        outbox: &mut outbox,
        engine: &sender,
        owner: &by,
        policy: Arc::new(Mutex::new(pair.outbound.clone())),
    };
    let (start, id) = selected
        .confirm_start(&running, &identity, &intake, addr)
        .await;
    let mut released = None;
    match outcome {
        Outcome::Cancel => {
            let result = workers
                .run(&owner, start, async |job| {
                    assert_eq!(job.request().unwrap().task_id(), task);
                    listener.abort();
                    assert!(listener.await.unwrap_err().is_cancelled());
                    assert!(job.request().is_err());
                    "withheld"
                })
                .await;
            assert!(result.is_err());
        }
        Outcome::Revoke => {
            pair.links
                .lock()
                .unwrap()
                .revoke(&pair.mac.authority, pair.version)
                .unwrap();
            assert!(
                workers
                    .run(&owner, start, async |_| panic!("revoked start"))
                    .await
                    .is_err()
            );
            stop.send(()).unwrap();
            listener.await.unwrap().unwrap();
        }
        Outcome::Return => {
            let confirmation = selected
                .return_once(&running, start, id, &sender, &mut outbox)
                .await;
            released = Some(confirmation);
            stop.send(()).unwrap();
            listener.await.unwrap().unwrap();
        }
    }
    running.stop().await;
    let history = Decisions::open(journal.path(), &pair.nas.authority).unwrap();
    assert_eq!(history.reservation(task).unwrap(), Some(id));
    assert_eq!(history.release_reservation(task).unwrap(), released);
    assert_eq!(outbox.result_reservation(command).unwrap(), released);
    sender.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn live_approval_and_separate_confirmations_return_once_to_the_parent() {
    Box::pin(exercise_live(Outcome::Return)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_listener_withholds_in_flight_output() {
    Box::pin(exercise_live(Outcome::Cancel)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revocation_blocks_dispatch_and_preserves_the_spent_start() {
    Box::pin(exercise_live(Outcome::Revoke)).await;
}

#[path = "operator.rs"]
mod operator;
