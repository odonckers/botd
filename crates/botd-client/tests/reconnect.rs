//! Protocol 1 reconnects over a disposable Unix socket.
use std::time::Duration;

use botd_client::{Client, ConnectOptions, Route, SyncState};
use botd_domain::{LogId, Sequence, ThreadId, ThreadStream};
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    ClientFrame, ErrorCode, ErrorFrame, PROTOCOL_VERSION, RequestBody, RequestFrame, Role,
    ServerFrame, ServerHello, SnapshotBody, SnapshotFrame, ThreadSnapshot,
};
use tokio::net::{UnixListener, UnixStream};

fn hello(role: Role) -> ServerHello {
    ServerHello {
        protocol: PROTOCOL_VERSION,
        server: "home".into(),
        log_id: LogId::from_u128(1),
        high_water: Some(Sequence(7)),
        role,
        heartbeat_ms: 10000,
        paired: None,
    }
}

async fn accept(listener: &UnixListener, greeting: ServerHello) -> UnixStream {
    let (mut socket, _) = listener.accept().await.unwrap();
    assert!(matches!(
        codec::read::<ClientFrame>(&mut socket).await.unwrap(),
        Some(Decoded::Frame(ClientFrame::Hello(_)))
    ));
    codec::write(&mut socket, &ServerFrame::Hello(greeting))
        .await
        .unwrap();
    socket
}

async fn request(socket: &mut UnixStream) -> RequestFrame {
    let Some(Decoded::Frame(ClientFrame::Request(req))) =
        codec::read::<ClientFrame>(socket).await.unwrap()
    else {
        panic!("expected subscription")
    };
    req
}

async fn check(next: ServerHello, resume: bool, fallback: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let other = dir.path().join("other");
    let backup = UnixListener::bind(&other).unwrap();
    let options = ConnectOptions {
        routes: vec![Route::Socket(path), Route::Socket(other)],
        name: "test".into(),
        autostart: None,
    };
    let (connected, mut first) = tokio::join!(
        Client::connect(options),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    let thread = ThreadId::from_u128(2);
    let mut sub = client.subscribe_thread(thread);
    let RequestBody::Subscribe { subscription, .. } = request(&mut first).await.body else {
        panic!()
    };
    codec::read::<ClientFrame>(&mut first)
        .await
        .unwrap()
        .unwrap();
    codec::write(
        &mut first,
        &ServerFrame::Snapshot(SnapshotFrame {
            subscription,
            sequence: Some(Sequence(7)),
            body: SnapshotBody::Thread(Box::new(ThreadSnapshot {
                stream: ThreadStream::new(thread),
            })),
        }),
    )
    .await
    .unwrap();
    sub.reached(Some(Sequence(7))).await.unwrap();
    let listener = if fallback {
        drop(listener);
        backup
    } else {
        listener
    };
    drop(first);
    sub.wait_for(|v| v.sync == SyncState::Stale)
        .await
        .map(drop)
        .unwrap();
    assert!(sub.view().mirror.is_some());
    assert!(!client.management_shell());
    let role = next.role;
    let mut second = accept(&listener, next).await;
    let req = request(&mut second).await;
    let RequestBody::Subscribe { after, .. } = req.body else {
        panic!()
    };
    assert_eq!(client.role(), role);
    assert_eq!(after, resume.then_some(Sequence(7)));
    assert_eq!(sub.view().mirror.is_some(), resume);
    codec::write(
        &mut second,
        &ServerFrame::Error(ErrorFrame {
            id: Some(req.id),
            code: ErrorCode::Forbidden,
            message: "denied".into(),
        }),
    )
    .await
    .unwrap();
    let failed = sub
        .wait_for(|v| matches!(v.sync, SyncState::Failed(_)))
        .await
        .unwrap();
    assert!(failed.mirror.is_none());
}

#[tokio::test]
async fn a_changed_role_cannot_resume_the_operators_thread() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Observer), false, false),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_refused_resume_removes_the_old_view() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Operator), true, false),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_changed_server_log_or_truncated_history_requires_a_new_snapshot() {
    let original = hello(Role::Operator);
    for next in [
        ServerHello {
            server: "another".into(),
            ..original.clone()
        },
        ServerHello {
            log_id: LogId::from_u128(9),
            ..original.clone()
        },
        ServerHello {
            high_water: None,
            ..original
        },
    ] {
        tokio::time::timeout(Duration::from_secs(5), check(next, false, false))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn switching_routes_requires_a_snapshot_even_when_the_hello_matches() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Operator), false, true),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_command_issued_during_a_new_handshake_is_never_queued_for_that_peer() {
    use botd_client::CommandError;
    use botd_domain::DeviceName;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let options = ConnectOptions {
        routes: vec![Route::Socket(path)],
        name: "test".into(),
        autostart: None,
    };
    let (connected, first) = tokio::join!(
        Client::connect(options),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    drop(first);
    let (mut second, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        codec::read::<ClientFrame>(&mut second).await.unwrap(),
        Some(Decoded::Frame(ClientFrame::Hello(_)))
    ));
    let result = tokio::time::timeout(
        Duration::from_millis(500),
        client.revoke_device(DeviceName::new("desk").unwrap()),
    )
    .await;
    assert!(matches!(result, Ok(Err(CommandError::NotConnected))));
    codec::write(&mut second, &ServerFrame::Hello(hello(Role::Operator)))
        .await
        .unwrap();
    let _sub = client.subscribe_shell();
    assert!(matches!(
        request(&mut second).await.body,
        RequestBody::Subscribe { .. }
    ));
}
