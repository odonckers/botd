use super::*;
use botd_domain::DeviceName;
use botd_engine::{Engine, PeerError, testing::TestDatabase};
use botd_server::links::decisions::{Decisions, WorkerOffer};
use tempfile::TempDir;

fn configure(pair: &mut LinkPair, grant_in_registry: bool, returning: bool) {
    let mut policy = pair.policy.lock().unwrap();
    let mut grant = policy.link[0].clone();
    grant.scope.action = Action::StartWorker;
    policy.link.push(grant.clone());
    policy.bot.push(grant);
    if returning {
        let mut grant = policy.link[0].clone();
        grant.scope.action = Action::ReturnResult;
        policy.link.push(grant.clone());
        policy.bot.push(grant);
    }
    if grant_in_registry {
        pair.version = pair
            .links
            .lock()
            .unwrap()
            .replace_grants(&pair.mac.authority, pair.version, policy.link.clone())
            .unwrap();
        policy.revision = pair.version.revision;
    }
}

struct Trial {
    work: Handoff,
    engine: Engine,
    journal: Decisions,
    path: TempDir,
    pair: LinkPair,
    task: TaskId,
    decision: CommandId,
    db: TestDatabase,
    root: TempDir,
    _registry: TempDir,
}

impl Trial {
    async fn new(approved: bool, grant: bool) -> Self {
        Self::setup(approved, grant, false).await
    }

    async fn setup(approved: bool, grant: bool, returning: bool) -> Self {
        Self::setup_for(approved, grant, returning, build_request()).await
    }

    async fn setup_for(approved: bool, grant: bool, returning: bool, work: Handoff) -> Self {
        let registry = tempfile::tempdir().unwrap();
        let mut pair = LinkPair::new(&registry);
        configure(&mut pair, grant, returning);
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        std::fs::set_permissions(path.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut journal = Decisions::open(path.path(), &pair.nas.authority).unwrap();
        let db = TestDatabase::new();
        let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
        let task = pair
            .submit(&engine, pair.receive(&work).await)
            .await
            .unwrap()
            .task;
        let decision = CommandId::from_u128(11);
        let review = queue_review(&pair, &engine, &work).await;
        journal
            .record(
                &review,
                engine.identity().local_origin().author(),
                decision,
                approved,
                std::time::Instant::now() + Duration::from_secs(60),
            )
            .unwrap();
        Self {
            work,
            engine,
            journal,
            path,
            pair,
            task,
            decision,
            db,
            root,
            _registry: registry,
        }
    }

    async fn offer(&self, work: &Handoff) -> Result<WorkerOffer, PeerError> {
        let review = self
            .pair
            .receive(work)
            .await
            .worker_review(
                &self.engine,
                self.pair.links.clone(),
                self.pair.policy.clone(),
            )
            .await?;
        self.journal
            .offer_worker(
                &self.engine,
                &self.engine.identity().local_origin(),
                self.decision,
                review,
            )
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_confirmed_worker_starts_and_a_restart_cannot_replay_it() {
    let mut t = Trial::new(true, true).await;
    let work = build_request();
    let owner = t.engine.identity().local_origin();
    let phone = t
        .engine
        .identity()
        .device_origin(DeviceName::new("phone").unwrap());
    let mut swapped = work.clone();
    swapped.parent = Some(TaskId::from_u128(700));
    assert!(t.offer(&swapped).await.is_err());
    swapped.parent = None;
    assert!(t.offer(&swapped).await.is_err());
    let wrong = t.offer(&work).await.unwrap();
    assert!(t.journal.reserve_worker(&owner, wrong, t.decision).is_err());
    let paired = t.offer(&work).await.unwrap();
    let nonce = paired.id();
    assert!(t.journal.reserve_worker(&phone, paired, nonce).is_err());
    let first = t.offer(&work).await.unwrap();
    let second = t.offer(&work).await.unwrap();
    let id = first.id();
    assert_ne!(id, second.id());
    assert_eq!(first.request().unwrap().task_id(), t.task);
    let start = t.journal.reserve_worker(&owner, first, id).unwrap();
    let other = second.id();
    assert!(t.journal.reserve_worker(&owner, second, other).is_err());
    let marker = t.root.path().join("worker-output");
    assert!(!marker.exists());
    start
        .run(&t.engine, &owner, async |job| {
            let request = job.request().unwrap();
            assert_eq!(request.parent, work.parent);
            assert_eq!(request.scope, t.pair.outbound.link[0].scope);
            assert_eq!(request.delivery.command, t.pair.attempt().command);
            assert_eq!(job.id(), id);
            assert_eq!(request.brief, work.brief);
            std::fs::write(&marker, job.id().to_string()).unwrap();
        })
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(marker).unwrap(), id.to_string());
    assert_one_queued_task(&t.engine, &t.db, t.task).await;
    t.engine.shutdown().await;
    drop(t.engine);
    drop(t.journal);
    t.engine = boot_receiver(t.root.path(), &t.db, &t.pair.nas.authority).await;
    t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
    assert_eq!(t.journal.reservation(t.task).unwrap(), Some(id));
    assert!(matches!(t.offer(&work).await, Err(PeerError::Conflict)));
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn both_grants_and_the_original_approval_are_required() {
    let work = build_request();
    for (approved, grant) in [(false, true), (true, false)] {
        let t = Trial::new(approved, grant).await;
        let failure = t.offer(&work).await.err().unwrap();
        assert_eq!(
            failure,
            if approved {
                PeerError::Denied(Denial::LinkAccess)
            } else {
                PeerError::Conflict
            }
        );
        assert_eq!(t.journal.reservation(t.task).unwrap(), None);
        t.engine.shutdown().await;
    }
    let mut t = Trial::new(true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.offer(&work).await.unwrap();
    let id = offer.id();
    t.pair.policy.lock().unwrap().bot[1].expires = Timestamp(0);
    assert!(t.journal.reserve_worker(&owner, offer, id).is_err());
    assert_eq!(t.journal.reservation(t.task).unwrap(), None);
    assert!(matches!(
        t.offer(&work).await,
        Err(PeerError::Denied(Denial::BotAccess))
    ));
    {
        let mut policy = t.pair.policy.lock().unwrap();
        policy.bot[1].expires = Timestamp(i64::MAX);
        policy.link.pop();
    }
    assert!(matches!(
        t.offer(&work).await,
        Err(PeerError::Denied(Denial::LinkAccess))
    ));
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn withdrawal_after_sync_prevents_invocation_without_rearming_a_start() {
    let mut t = Trial::new(true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.offer(&build_request()).await.unwrap();
    let id = offer.id();
    let start = t.journal.reserve_worker(&owner, offer, id).unwrap();
    t.pair
        .links
        .lock()
        .unwrap()
        .replace_grants(&t.pair.mac.authority, t.pair.version, vec![])
        .unwrap();
    assert!(
        start
            .run(&t.engine, &owner, async |_| {
                panic!("revoked worker ran")
            })
            .await
            .is_err()
    );
    assert_eq!(t.journal.reservation(t.task).unwrap(), Some(id));
    assert_one_queued_task(&t.engine, &t.db, t.task).await;
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_journal_invalidates_offers_and_unclaimed_starts() {
    let mut t = Trial::new(true, true).await;
    let owner = t.engine.identity().local_origin();
    let work = build_request();
    let stale = t.offer(&work).await.unwrap();
    let id = stale.id();
    drop(t.journal);
    t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
    assert!(stale.request().is_err());
    assert!(t.journal.reserve_worker(&owner, stale, id).is_err());
    let fresh = t.offer(&work).await.unwrap();
    let id = fresh.id();
    let start = t.journal.reserve_worker(&owner, fresh, id).unwrap();
    drop(t.journal);
    t.journal = Decisions::open(t.path.path(), &t.pair.nas.authority).unwrap();
    assert_eq!(t.journal.reservation(t.task).unwrap(), Some(id));
    assert!(
        start
            .run(&t.engine, &owner, async |_| {
                panic!("closed journal released worker")
            })
            .await
            .is_err()
    );
    assert!(t.offer(&work).await.is_err());
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_generation_or_another_person_cannot_use_a_worker_offer() {
    let mut t = Trial::new(true, true).await;
    let owner = t.engine.identity().local_origin();
    let work = build_request();
    let offer = t.offer(&work).await.unwrap();
    let id = offer.id();
    t.pair.policy.lock().unwrap().generation = Uuid::now_v7();
    assert!(t.journal.reserve_worker(&owner, offer, id).is_err());
    {
        let mut policy = t.pair.policy.lock().unwrap();
        policy.bot[1].scope.person.principal.subject = Subject::Person(Uuid::now_v7());
    }
    assert!(matches!(
        t.offer(&work).await,
        Err(PeerError::Denied(Denial::BotAccess))
    ));
    assert_eq!(t.journal.reservation(t.task).unwrap(), None);
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revocation_during_work_withholds_output_and_keeps_the_start_consumed() {
    let mut t = Trial::new(true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.offer(&build_request()).await.unwrap();
    let id = offer.id();
    let start = t.journal.reserve_worker(&owner, offer, id).unwrap();
    let result = start
        .run(&t.engine, &owner, async |job| {
            assert_eq!(job.request().unwrap().task_id(), t.task);
            t.pair.policy.lock().unwrap().bot.pop();
            assert!(job.request().is_err());
            "private local output"
        })
        .await;
    assert_eq!(result, Err(PeerError::Denied(Denial::BotAccess)));
    assert_eq!(t.journal.reservation(t.task).unwrap(), Some(id));
    t.engine.shutdown().await;
}

#[path = "worker/release.rs"]
mod release;
