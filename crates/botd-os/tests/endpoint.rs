//! The local endpoint, on whatever system the tests run on.

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[tokio::test]
async fn a_client_reaches_the_listener_and_the_peer_is_this_process() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    assert!(!botd_os::endpoint::answers(&path));

    let mut listener = botd_os::endpoint::Listener::bind(&path).unwrap();
    let client = tokio::spawn({
        let path = path.clone();
        async move {
            let mut stream = botd_os::endpoint::connect(&path).await.unwrap();
            stream.write_all(b"ping").await.unwrap();
            let mut answer = [0; 4];
            stream.read_exact(&mut answer).await.unwrap();
            answer
        }
    });
    let (mut stream, peer) = listener.accept().await.unwrap();
    assert_eq!(peer, Some(std::process::id()));
    let mut asked = [0; 4];
    stream.read_exact(&mut asked).await.unwrap();
    assert_eq!(&asked, b"ping");
    stream.write_all(b"pong").await.unwrap();
    assert_eq!(&client.await.unwrap(), b"pong");

    // A second client is served by the next instance.
    let second = tokio::spawn({
        let path = path.clone();
        async move { botd_os::endpoint::connect(&path).await.map(|_| ()) }
    });
    listener.accept().await.unwrap();
    second.await.unwrap().unwrap();
}

#[tokio::test]
async fn nobody_listening_is_not_found_or_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    let Err(e) = botd_os::endpoint::connect(&path).await else {
        panic!("connected to nothing");
    };
    assert!(
        matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
        ),
        "{e:?}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_second_listener_on_the_same_pipe_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    let _first = botd_os::endpoint::Listener::bind(&path).unwrap();
    assert!(botd_os::endpoint::answers(&path));
    let Err(e) = botd_os::endpoint::Listener::bind(&path) else {
        panic!("two servers on one pipe");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::AddrInUse);
}

#[cfg(unix)]
#[test]
fn the_socket_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    let _listener = botd_os::endpoint::Listener::bind(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
