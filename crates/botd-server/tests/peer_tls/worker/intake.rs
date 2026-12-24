use super::*;
use botd_engine::{Identity, TaskRequest};
use botd_server::links::outbox::{Outbox, ResultIntake};

async fn chief(root: &TempDir, db: &TestDatabase) -> Engine {
    let mut bot = builder_decl(root.path());
    bot.id = BotId::from_u128(4);
    bot.name = "chief".parse().unwrap();
    bot.home = root.path().join("chief");
    let identity = Identity::new(DaemonName::new("mac").unwrap(), "ana");
    boot_peer(
        root.path(),
        db,
        identity,
        bot,
        Some(root.path().join("log")),
    )
    .await
}

fn grant_intake(pair: &mut LinkPair) {
    let mut grant = pair.outbound.link[0].clone();
    grant.scope.action = Action::AcceptResult;
    pair.outbound.link.push(grant.clone());
    pair.outbound.bot.push(grant);
}

fn spool() -> TempDir {
    let spool = tempfile::tempdir().unwrap();
    std::fs::set_permissions(spool.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    spool
}

// A concurrent child can inherit the last directory handle until exec.
// Only retry opening this test's private spool after dropping its writer.
fn reopen(dir: &TempDir, pair: &LinkPair) -> std::io::Result<Outbox> {
    use std::io::ErrorKind;
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match Outbox::open(dir.path(), &pair.mac.authority) {
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            result => return result,
        }
    }
}

async fn confirm(t: &Trial, outbox: &mut Outbox) {
    let pair = &t.pair;
    let (sender, receiver) = (pair.mac.endpoint(), pair.nas.endpoint());
    let (from, to) = (pair.mac.remote(), pair.nas.remote());
    let (client, server) = sockets().await;
    let (receipt, ()) = tokio::join!(
        outbox.send(
            pair.attempt().command,
            &sender,
            client,
            &to,
            pair.token.expose(),
            &pair.outbound
        ),
        async {
            let incoming = receiver
                .receive_handoff(server, &from, pair.links.clone(), pair.policy.clone())
                .await
                .unwrap();
            incoming
                .commit(&t.engine)
                .await
                .unwrap()
                .send()
                .await
                .unwrap();
        }
    );
    assert_eq!(receipt.unwrap(), t.task);
}

#[test]
fn opt_in_requires_both_sender_grants_and_a_parent_before_dispatch() {
    let registry = tempfile::tempdir().unwrap();
    let mut pair = LinkPair::new(&registry);
    let dir = spool();
    let mut queue = Outbox::open(dir.path(), &pair.mac.authority).unwrap();
    let work = build_request();
    let enqueue = |q: &mut Outbox, p: &LinkPair, w: &Handoff| {
        q.enqueue_for_result(&p.outbound, &p.attempt(), w, p.version)
    };
    assert!(enqueue(&mut queue, &pair, &work).is_err());
    grant_intake(&mut pair);
    assert!(
        enqueue(
            &mut queue,
            &pair,
            &Handoff {
                parent: None,
                ..work.clone()
            }
        )
        .is_err()
    );
    let link = pair.outbound.link.pop().unwrap();
    assert!(enqueue(&mut queue, &pair, &work).is_err());
    pair.outbound.link.push(link);
    let bot = pair.outbound.bot.pop().unwrap();
    assert!(enqueue(&mut queue, &pair, &work).is_err());
    pair.outbound.bot.push(bot);
    assert_eq!(queue.pending().unwrap(), Vec::<CommandId>::new());
    enqueue(&mut queue, &pair, &work).unwrap();
    assert!(matches!(
        Outbox::open(dir.path(), &pair.mac.authority),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
    drop(queue);
    let mut queue = reopen(&dir, &pair).unwrap();
    pair.outbound.generation = Uuid::now_v7();
    pair.outbound.revision = pair.outbound.revision.checked_add(1).unwrap();
    assert!(
        queue
            .reauthorize(&pair.outbound, &pair.attempt(), &work)
            .is_err()
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Success,
    DisplayFailed,
    Revoked,
    OtherOwner,
    MissingReceipt,
    WrongEnrollment,
    WrongRevision,
    NoOptIn,
    WrongParent,
    ChangedWork,
    PreviouslySpent,
    MovedKey,
    WriteFailed,
}

async fn prepare_queue(case: Case, t: &Trial, dir: &TempDir) -> Outbox {
    let mut queue = Outbox::open(dir.path(), &t.pair.mac.authority).unwrap();
    let mut version = t.pair.version;
    match case {
        Case::WrongEnrollment => version.enrollment = Uuid::now_v7(),
        Case::WrongRevision => version.revision = version.revision.checked_add(1).unwrap(),
        _ => {}
    }
    if case == Case::NoOptIn {
        queue
            .enqueue(&t.pair.outbound, &t.pair.attempt(), &t.work)
            .unwrap();
    } else {
        queue
            .enqueue_for_result(&t.pair.outbound, &t.pair.attempt(), &t.work, version)
            .unwrap();
    }
    if case != Case::MissingReceipt {
        confirm(t, &mut queue).await;
    }
    drop(queue);
    let file = dir.path().join("outbox.json");
    if matches!(case, Case::ChangedWork | Case::PreviouslySpent) {
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let entry = &mut json["entries"][0];
        if case == Case::ChangedWork {
            entry["work"]["brief"] = "Different assignment".into();
        } else {
            entry["return_path"]["reservation"] = serde_json::json!({
                "start": CommandId::from_u128(98), "release": CommandId::from_u128(99)
            });
        }
        std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
    }
    let queue = reopen(dir, &t.pair).unwrap();
    if case == Case::WriteFailed {
        std::fs::rename(&file, dir.path().join("saved")).unwrap();
        std::fs::create_dir(&file).unwrap();
    }
    queue
}

fn check_reservation(
    case: Case,
    queue: Outbox,
    dir: &TempDir,
    t: &Trial,
    id: CommandId,
    spent: bool,
) {
    let command = t.pair.attempt().command;
    if case == Case::WriteFailed {
        assert!(queue.result_reservation(command).is_err());
        return;
    }
    let previous = (case == Case::PreviouslySpent).then_some(CommandId::from_u128(99));
    drop(queue);
    let queue = reopen(dir, &t.pair).unwrap();
    assert_eq!(
        queue.result_reservation(command).unwrap(),
        spent.then_some(id).or(previous),
        "{case:?}"
    );
    let file = dir.path().join("outbox.json");
    let bytes = std::fs::read_to_string(&file).unwrap();
    assert!(!bytes.contains(SUMMARY));
    if spent {
        drop(queue);
        let mut json: serde_json::Value = serde_json::from_str(&bytes).unwrap();
        let reservation = &mut json["entries"][0]["return_path"]["reservation"];
        reservation["start"] = reservation["release"].clone();
        std::fs::write(file, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(matches!(
            reopen(dir, &t.pair),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData
        ));
    }
}

async fn run(case: Case) {
    exercise(case, false).await;
}

async fn parent_task(sender: &Engine) -> TaskId {
    sender
        .submit_task(
            CommandId::from_u128(981),
            sender.identity().local_origin(),
            TaskRequest {
                bot: "chief".parse().unwrap(),
                prompt: "Inspect the build".into(),
                title: None,
                project: None,
                after: vec![],
            },
        )
        .await
        .unwrap()
        .task
}

async fn exercise(case: Case, network: bool) {
    let root = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    let mut sender = chief(&root, &db).await;
    let owner = sender.identity().local_origin();
    let parent = parent_task(&sender).await;
    let mut work = build_request();
    if case != Case::WrongParent {
        work.parent = Some(parent);
    }
    let mut t = Trial::setup_for(true, true, true, work).await;
    grant_intake(&mut t.pair);
    let dir = spool();
    let mut queue = prepare_queue(case, &t, &dir).await;
    let mut policy = t.pair.outbound.clone();
    policy.generation = Uuid::now_v7();
    if case == Case::Success {
        sender.shutdown().await;
        drop(sender);
        sender = chief(&root, &db).await;
    }
    let by = t.engine.identity().local_origin();
    let offer = t.summary().await;
    let id = offer.preview(&by).unwrap().release;
    let release = t.journal.reserve_release(&by, offer, id).unwrap();
    if case == Case::Revoked {
        policy.bot.pop();
    } else if case == Case::MovedKey {
        policy.route.to.key_fingerprint = [42; 32];
    }
    let local = if case == Case::OtherOwner {
        sender
            .identity()
            .device_origin(DeviceName::new("phone").unwrap())
    } else {
        owner
    };
    let intake = ResultIntake {
        outbox: &mut queue,
        engine: &sender,
        owner: &local,
        policy: Arc::new(Mutex::new(policy)),
    };
    let mut calls = 0;
    let show = |summary: botd_server::links::decisions::WorkerSummary<'_>| {
        calls += 1;
        assert_eq!(summary.parent, parent);
        assert_eq!(summary.task, t.task);
        assert_eq!(summary.text, SUMMARY);
        assert_eq!(summary.release, id);
        if case == Case::DisplayFailed {
            return Err(PeerError::Unavailable);
        }
        Ok(())
    };
    let result = if network {
        let (client, server) = sockets().await;
        let pair = &t.pair;
        let (mac, remote) = (pair.mac.endpoint(), pair.nas.endpoint());
        let (from, to) = (pair.mac.remote(), pair.nas.remote());
        let (result, sent) = tokio::join!(
            intake.receive_once(
                pair.attempt().command,
                client,
                &mac,
                &to,
                pair.token.expose(),
                show
            ),
            release.send_once(&t.engine, &by, server, &remote, &from)
        );
        assert_eq!(
            sent.is_ok(),
            matches!(case, Case::Success | Case::DisplayFailed),
            "{case:?} {sent:?}"
        );
        assert_eq!(t.journal.release_reservation(t.task).unwrap(), Some(id));
        result
    } else {
        release
            .deliver_to_parent(&t.engine, &by, intake, show)
            .await
    };
    assert_eq!(result.is_ok(), case == Case::Success, "{case:?} {result:?}");
    let spent = matches!(case, Case::Success | Case::DisplayFailed);
    assert_eq!(calls, usize::from(spent), "{case:?} {result:?}");
    check_reservation(case, queue, &dir, &t, id, spent);
    sender.shutdown().await;
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_live_original_parent_can_receive_a_reviewed_result_after_restart() {
    run(Case::Success).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_display_spends_the_reservation_without_saving_the_summary() {
    run(Case::DisplayFailed).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn neither_a_release_nor_a_receipt_can_replace_live_sender_access() {
    for case in [
        Case::Revoked,
        Case::OtherOwner,
        Case::WrongParent,
        Case::NoOptIn,
    ] {
        run(case).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unconfirmed_or_differently_bound_work_cannot_accept_a_result() {
    for case in [
        Case::MissingReceipt,
        Case::WrongEnrollment,
        Case::WrongRevision,
    ] {
        run(case).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_assignment_or_previously_spent_return_is_inert() {
    for case in [Case::ChangedWork, Case::PreviouslySpent, Case::MovedKey] {
        run(case).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uncertain_write_blocks_display_and_further_outbox_use() {
    run(Case::WriteFailed).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_only_reaches_the_original_parent_once_after_restart() {
    for case in [Case::Success, Case::DisplayFailed, Case::PreviouslySpent] {
        exercise(case, true).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_requires_sender_grants_owner_and_durable_intake() {
    for case in [
        Case::Revoked,
        Case::OtherOwner,
        Case::WrongParent,
        Case::NoOptIn,
        Case::MissingReceipt,
        Case::WriteFailed,
    ] {
        exercise(case, true).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_cannot_cross_assignments_or_enrollments() {
    for case in [
        Case::WrongEnrollment,
        Case::WrongRevision,
        Case::ChangedWork,
        Case::MovedKey,
    ] {
        exercise(case, true).await;
    }
}

#[path = "channel.rs"]
mod channel;

#[path = "live.rs"]
mod live;
