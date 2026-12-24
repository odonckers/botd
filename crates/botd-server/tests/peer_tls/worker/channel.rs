//! Force interruptions at the two protocol boundaries on real TLS sockets.
use super::*;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_is_withheld_on_revocation_before_ready() {
    let mut t = Trial::setup(true, true, true).await;
    let owner = t.engine.identity().local_origin();
    let offer = t.summary().await;
    let summary = offer.preview(&owner).unwrap();
    let release = summary.release;
    let request = serde_json::to_vec(&(
        "botd-result/1",
        summary.delivery.issuer,
        summary.delivery.command,
        summary.task,
        summary.binding,
        summary.scope,
        summary.parent,
        &t.work.title,
        &t.work.brief,
    ))
    .unwrap();
    let permit = t.journal.reserve_release(&owner, offer, release).unwrap();
    let (client, server) = sockets().await;
    let pair = &t.pair;
    let (mac, remote) = (pair.mac.endpoint(), pair.nas.endpoint());
    let (from, to) = (pair.mac.remote(), pair.nas.remote());
    let (sent, ()) = tokio::join!(
        permit.send_once(&t.engine, &owner, server, &remote, &from),
        async {
            let mut stream = mac.connect(client, &to, pair.token.expose()).await.unwrap();
            let digest = Sha256::digest(request);
            stream.write_all(b"result/1").await.unwrap();
            stream.write_all(&digest).await.unwrap();
            stream.flush().await.unwrap();
            let mut metadata = [0; 64];
            stream.read_exact(&mut metadata).await.unwrap();
            assert_eq!(&metadata[..32], &digest[..]);
            assert_eq!(&metadata[48..], release.as_uuid().as_bytes());
            pair.links
                .lock()
                .unwrap()
                .revoke(&pair.mac.authority, pair.version)
                .unwrap();
            stream.write_u8(1).await.unwrap();
            stream.write_all(&metadata[48..]).await.unwrap();
            stream.flush().await.unwrap();
            assert!(stream.read_u8().await.is_err(), "no result length or text");
        }
    );
    assert!(sent.is_err());
    assert_eq!(
        t.journal.release_reservation(t.task).unwrap(),
        Some(release)
    );
    t.engine.shutdown().await;
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    WrongAssignment,
    SameId,
    Reload,
    Lost,
    Oversize,
    Control,
    Revoke,
}

async fn interrupt(fault: Fault) {
    let root = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    let sender = chief(&root, &db).await;
    let owner = sender.identity().local_origin();
    let mut work = build_request();
    work.parent = Some(parent_task(&sender).await);
    let mut t = Trial::setup_for(true, true, true, work).await;
    grant_intake(&mut t.pair);
    let dir = spool();
    let mut outbox = prepare_queue(Case::Success, &t, &dir).await;
    let pair = &t.pair;
    let policy = Arc::new(Mutex::new(pair.outbound.clone()));
    let intake = ResultIntake {
        outbox: &mut outbox,
        engine: &sender,
        owner: &owner,
        policy: policy.clone(),
    };
    let (mac, remote) = (pair.mac.endpoint(), pair.nas.endpoint());
    let (from, to) = (pair.mac.remote(), pair.nas.remote());
    let (client, server) = sockets().await;
    let id = CommandId::from_u128(501);
    let (result, ()) = tokio::join!(
        intake.receive_once(
            pair.attempt().command,
            client,
            &mac,
            &to,
            pair.token.expose(),
            |_| panic!("display after {fault:?}")
        ),
        async {
            let (mut stream, _) = remote.accept(server, &from, &pair.links).await.unwrap();
            let mut pull = [0; 40];
            stream.read_exact(&mut pull).await.unwrap();
            assert_eq!(&pull[..8], b"result/1");
            if matches!(fault, Fault::WrongAssignment) {
                pull[8] ^= 1;
            }
            if matches!(fault, Fault::Reload) {
                policy.lock().unwrap().generation = Uuid::now_v7();
            }
            let start = if matches!(fault, Fault::SameId) {
                id
            } else {
                CommandId::from_u128(500)
            };
            let bytes = [
                &pull[8..],
                start.as_uuid().as_bytes(),
                id.as_uuid().as_bytes(),
            ]
            .concat();
            stream.write_all(&bytes).await.unwrap();
            stream.flush().await.unwrap();
            if matches!(
                fault,
                Fault::WrongAssignment | Fault::SameId | Fault::Reload
            ) {
                assert!(stream.read_u8().await.is_err());
                return;
            }
            let mut ready = [0; 17];
            stream.read_exact(&mut ready).await.unwrap();
            assert_eq!(ready[0], 1);
            assert_eq!(&ready[1..], id.as_uuid().as_bytes());
            match fault {
                Fault::Lost => stream.write_all(&[0, 8, b'a']).await.unwrap(),
                Fault::Oversize => stream.write_u16(16_385).await.unwrap(),
                Fault::Control => stream.write_all(&[0, 2, b'a', 0x1b]).await.unwrap(),
                Fault::Revoke => {
                    policy.lock().unwrap().bot.pop();
                    stream.write_all(&[0, 2, b'o', b'k']).await.unwrap();
                }
                _ => unreachable!(),
            }
            stream.flush().await.unwrap();
        }
    );
    assert!(result.is_err());
    let spent = matches!(
        fault,
        Fault::Lost | Fault::Oversize | Fault::Control | Fault::Revoke
    );
    check_reservation(Case::Success, outbox, &dir, &t, id, spent);
    sender.shutdown().await;
    t.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_rejects_misdirected_metadata_before_reservation() {
    for fault in [Fault::WrongAssignment, Fault::SameId, Fault::Reload] {
        interrupt(fault).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_summary_lost_or_withdrawn_after_reservation_stays_spent() {
    for fault in [Fault::Lost, Fault::Oversize, Fault::Control, Fault::Revoke] {
        interrupt(fault).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn presentation_requires_the_confirmed_task_and_live_grants_after_the_echo() {
    let root = tempfile::tempdir().unwrap();
    let db = TestDatabase::new();
    let sender = chief(&root, &db).await;
    let owner = sender.identity().local_origin();
    let work = Handoff {
        parent: Some(parent_task(&sender).await),
        ..build_request()
    };
    let mut t = Trial::setup_for(true, true, true, work).await;
    grant_intake(&mut t.pair);
    let pair = &t.pair;
    let (mac, nas) = (pair.mac.endpoint(), pair.nas.endpoint());
    let (from, to) = (pair.mac.remote(), pair.nas.remote());
    let command = pair.attempt().command;
    for case in [
        Case::NoOptIn,
        Case::MissingReceipt,
        Case::PreviouslySpent,
        Case::OtherOwner,
        Case::Success,
    ] {
        let dir = spool();
        let mut outbox = prepare_queue(case, &t, &dir).await;
        let phone = sender
            .identity()
            .device_origin(DeviceName::new("phone").unwrap());
        let intake = ResultIntake {
            outbox: &mut outbox,
            engine: &sender,
            owner: if case == Case::OtherOwner {
                &phone
            } else {
                &owner
            },
            policy: Arc::new(Mutex::new(pair.outbound.clone())),
        };
        let (client, mut server) = sockets().await;
        let expected = if case == Case::Success {
            TaskId::from_u128(42)
        } else {
            t.task
        };
        assert!(
            intake
                .present_worker(command, expected, client, &mac, &to, pair.token.expose())
                .await
                .is_err()
        );
        assert_eq!(
            server.read(&mut [0]).await.unwrap(),
            0,
            "no TLS before local validation"
        );
    }
    let dir = spool();
    let mut outbox = prepare_queue(Case::Success, &t, &dir).await;
    let policy = Arc::new(Mutex::new(pair.outbound.clone()));
    let intake = ResultIntake {
        outbox: &mut outbox,
        engine: &sender,
        owner: &owner,
        policy: policy.clone(),
    };
    let (client, server) = sockets().await;
    let (sent, ()) = tokio::join!(
        intake.present_worker(command, t.task, client, &mac, &to, pair.token.expose()),
        async {
            let (mut stream, _) = nas.accept(server, &from, &pair.links).await.unwrap();
            let mut prefix = [0; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            assert_eq!(&prefix, b"worker/1");
            policy.lock().unwrap().bot.pop();
            stream.write_all(&prefix).await.unwrap();
            stream.flush().await.unwrap();
            assert!(
                stream.read_u8().await.is_err(),
                "withhold digest and assignment"
            );
        }
    );
    assert!(sent.is_err());
    assert_eq!(outbox.confirmed(command).unwrap(), Some(t.task));
    assert_eq!(outbox.result_reservation(command).unwrap(), None);
    sender.shutdown().await;
    t.engine.shutdown().await;
}
