//! The TCP listener: TLS with the server's own certificate, pairing with a
//! one-time code, device tokens, roles and revocation, spoken to frame by
//! frame over a real TLS connection on loopback.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use botd_config::Location;
use botd_domain::DeviceName;
use botd_engine::testing::TestDatabase;
use botd_protocol::codec::{self, Decoded};
use botd_protocol::pairing::{self, Fingerprint, Side};
use botd_protocol::{
    ClientFrame, ClientHello, DeviceRole, DeviceToken, ErrorCode, PROTOCOL_VERSION, PairRequest,
    PairingCode, RequestBody, ResponseBody, Role, ServerFrame, ServerHello,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use support::{Running, recv, request, send, setup};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// Accepts any certificate and records the one it saw, as a client that is
/// pairing does.
#[derive(Debug, Default)]
struct Seen(Mutex<Option<Fingerprint>>);

impl ServerCertVerifier for Seen {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().unwrap() = Some(Fingerprint::of(end_entity));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A TLS connection to the server's first TCP address, and the
/// fingerprint of the certificate it presented.
async fn tls(running: &Running) -> (Box<dyn Stream>, Fingerprint) {
    let seen = Arc::new(Seen::default());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(Arc::clone(&seen) as Arc<dyn ServerCertVerifier>)
    .with_no_client_auth();
    let tcp = TcpStream::connect(address(running)).await.unwrap();
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("botd").unwrap(), tcp)
        .await
        .unwrap();
    let fingerprint = seen.0.lock().unwrap().unwrap();
    (Box::new(stream), fingerprint)
}

/// The address the runtime record says the listener is bound to.
fn address(running: &Running) -> String {
    let record = std::fs::read_to_string(running.paths.path(Location::RuntimeRecord)).unwrap();
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    record["tcp"][0].as_str().unwrap().to_owned()
}

async fn listening() -> Running {
    let db = TestDatabase::new();
    let flags = [r#"server.listen=["127.0.0.1:0"]"#.to_owned()];
    let (dir, paths, config) = setup(Some(&db), &flags);
    Running::boot(dir, Some(db), paths, &config, support::Harness::None).await
}

fn hello(token: Option<DeviceToken>, pair: Option<PairRequest>) -> ClientFrame {
    ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        client: "tcp test".to_owned(),
        token,
        pair,
    })
}

/// A code made on the local socket.
async fn code(running: &Running, role: Option<DeviceRole>) -> PairingCode {
    let mut local = running.connect().await;
    send(
        &mut local,
        &request(1, RequestBody::CreatePairingCode { role, label: None }),
    )
    .await;
    match recv(&mut local).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::PairingCode(code) => code,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// Pairs over TLS with `code`, and answers the server's hello.
async fn pair(running: &Running, code: &str) -> ServerHello {
    let (mut stream, seen) = tls(running).await;
    let normal = pairing::normalize_code(code).unwrap();
    let proof = pairing::proof(&normal, &seen, Side::Client);
    let name = Some("Test Phone".to_owned());
    send_on(&mut stream, &hello(None, Some(PairRequest { proof, name }))).await;
    let ServerFrame::Hello(hello) = recv(&mut stream).await else {
        panic!("no hello")
    };
    let paired = hello.paired.clone().unwrap();
    assert!(pairing::verify(&normal, &seen, Side::Server, &paired.proof));
    hello
}

async fn send_on(stream: &mut Box<dyn Stream>, frame: &ClientFrame) {
    codec::write(stream, frame).await.unwrap();
}

/// A connection that said hello with `token`.
async fn with_token(running: &Running, token: &DeviceToken) -> (Box<dyn Stream>, ServerHello) {
    let (mut stream, _) = tls(running).await;
    send_on(&mut stream, &hello(Some(token.clone()), None)).await;
    match recv(&mut stream).await {
        ServerFrame::Hello(hello) => (stream, hello),
        other => panic!("{other:?}"),
    }
}

/// The connection-level error a refused hello gets, and how long it took.
async fn refused(running: &Running, frame: &ClientFrame) -> (ErrorCode, Duration) {
    let (mut stream, _) = tls(running).await;
    let started = Instant::now();
    send_on(&mut stream, frame).await;
    match recv(&mut stream).await {
        ServerFrame::Error(e) if e.id.is_none() => (e.code, started.elapsed()),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_device_pairs_over_tls_and_connects_with_its_token_from_then_on() {
    let running = listening().await;
    let code = code(&running, None).await;
    assert_eq!(code.addresses, [address(&running)]);
    assert_eq!(code.role, DeviceRole::Operator);
    assert!(code.notice.contains("Pair it only for"), "{}", code.notice);
    let paired = pair(&running, &code.code).await;
    assert_eq!(paired.role, Role::Operator);
    let device = paired.paired.unwrap();
    assert_eq!(device.device.as_str(), "test-phone");

    // The fingerprint in the code is the certificate the server presents.
    let (_, seen) = tls(&running).await;
    assert_eq!(code.fingerprint, seen.to_string());

    let (mut stream, hello) = with_token(&running, &device.token).await;
    assert_eq!(hello.role, Role::Operator);
    assert_eq!(hello.paired, None);
    send_on(&mut stream, &request(2, RequestBody::ListDevices)).await;
    match recv(&mut stream).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Devices { devices } => {
                assert_eq!(devices.len(), 1);
                assert_eq!(devices[0].device, device.device);
                assert_eq!(devices[0].connections, 1);
                assert!(devices[0].last_seen.is_some());
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    running.stop().await;
}

#[tokio::test]
async fn a_code_works_once_and_a_wrong_one_is_refused_after_a_delay() {
    let running = listening().await;
    let code = code(&running, None).await;
    pair(&running, &code.code).await;

    let (mut stream, seen) = tls(&running).await;
    let normal = pairing::normalize_code(&code.code).unwrap();
    let again = PairRequest {
        proof: pairing::proof(&normal, &seen, Side::Client),
        name: None,
    };
    let started = Instant::now();
    send_on(&mut stream, &hello(None, Some(again))).await;
    match recv(&mut stream).await {
        ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::InvalidCode),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() >= Duration::from_millis(900));

    let other = code_for(&running).await;
    let wrong = PairRequest {
        proof: pairing::proof("0000000000000000", &seen, Side::Client),
        name: None,
    };
    let (code, waited) = refused(&running, &hello(None, Some(wrong))).await;
    assert_eq!(code, ErrorCode::InvalidCode);
    assert!(waited >= Duration::from_millis(900));
    // The open code still works after one wrong guess.
    pair(&running, &other).await;
    running.stop().await;
}

async fn code_for(running: &Running) -> String {
    code(running, None).await.code
}

#[tokio::test]
async fn a_hello_without_a_good_token_is_unauthenticated() {
    let running = listening().await;
    let unknown = DeviceToken(format!("bdt_{}", "0".repeat(64)));
    for frame in [hello(None, None), hello(Some(unknown), None)] {
        let (code, waited) = refused(&running, &frame).await;
        assert_eq!(code, ErrorCode::Unauthenticated);
        assert!(waited >= Duration::from_millis(900));
    }
    running.stop().await;
}

#[tokio::test]
async fn an_observer_device_reads_and_is_forbidden_to_change_anything() {
    let running = listening().await;
    let code = code(&running, Some(DeviceRole::Observer)).await;
    let paired = pair(&running, &code.code).await;
    assert_eq!(paired.role, Role::Observer);
    let token = paired.paired.unwrap().token;
    let (mut stream, hello) = with_token(&running, &token).await;
    assert_eq!(hello.role, Role::Observer);
    send_on(&mut stream, &request(2, RequestBody::ListDevices)).await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));
    for (id, body) in [
        (
            3,
            RequestBody::CreatePairingCode {
                role: None,
                label: None,
            },
        ),
        (
            4,
            RequestBody::Capture {
                command_id: support::command(1),
                text: "a thought".to_owned(),
                bot: None,
                project: None,
            },
        ),
        (
            5,
            RequestBody::RevokeDevice {
                device: DeviceName::new("test-phone").unwrap(),
            },
        ),
    ] {
        send_on(&mut stream, &request(id, body)).await;
        match recv(&mut stream).await {
            ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::Forbidden, "{id}"),
            other => panic!("{other:?}"),
        }
    }
    running.stop().await;
}

#[tokio::test]
async fn revoking_a_device_closes_its_connections_and_voids_its_token() {
    let running = listening().await;
    let code = code(&running, None).await;
    let device = pair(&running, &code.code).await.paired.unwrap();
    let (mut stream, _) = with_token(&running, &device.token).await;

    let mut local = running.connect().await;
    send(
        &mut local,
        &request(
            1,
            RequestBody::RevokeDevice {
                device: device.device.clone(),
            },
        ),
    )
    .await;
    match recv(&mut local).await {
        ServerFrame::Response(r) => assert_eq!(
            r.body,
            ResponseBody::DeviceRevoked {
                device: device.device.clone(),
                closed: 1
            }
        ),
        other => panic!("{other:?}"),
    }
    // The open connection ends, with nothing more read from it.
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match codec::read::<ServerFrame>(&mut stream).await {
                Ok(Some(Decoded::Frame(ServerFrame::Heartbeat))) => {}
                Ok(None) | Err(_) => return,
                Ok(other) => panic!("{other:?}"),
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the revoked device's connection stayed open");
    let (code, _) = refused(&running, &hello(Some(device.token), None)).await;
    assert_eq!(code, ErrorCode::Unauthenticated);

    send(
        &mut local,
        &request(
            2,
            RequestBody::RevokeDevice {
                device: device.device,
            },
        ),
    )
    .await;
    match recv(&mut local).await {
        ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::NoSuchDevice),
        other => panic!("{other:?}"),
    }
    running.stop().await;
}

#[tokio::test]
async fn a_server_with_no_listen_address_opens_no_port_and_makes_no_code() {
    let running = Running::start().await;
    let record = std::fs::read_to_string(running.paths.path(Location::RuntimeRecord)).unwrap();
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["tcp"], serde_json::json!([]));
    assert!(!running.paths.path(Location::ServerTls).exists());
    let mut local = running.connect().await;
    send(
        &mut local,
        &request(
            1,
            RequestBody::CreatePairingCode {
                role: None,
                label: None,
            },
        ),
    )
    .await;
    match recv(&mut local).await {
        ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::NotListening),
        other => panic!("{other:?}"),
    }
    running.stop().await;
}

#[tokio::test]
async fn the_certificate_is_made_once_and_kept_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let running = listening().await;
    let (_, first) = tls(&running).await;
    let dir = running.paths.path(Location::ServerTls);
    let key = std::fs::metadata(dir.join("key.pem")).unwrap();
    assert_eq!(key.permissions().mode() & 0o777, 0o600);
    let running = running
        .restart_with(&[r#"server.listen=["127.0.0.1:0"]"#.to_owned()])
        .await;
    let (_, second) = tls(&running).await;
    assert_eq!(first, second);
    running.stop().await;
}

#[tokio::test]
async fn what_an_operator_device_changes_names_the_device_as_its_origin() {
    let running = listening().await;
    let code = code(&running, None).await;
    let device = pair(&running, &code.code).await.paired.unwrap();
    let (mut stream, _) = with_token(&running, &device.token).await;
    let create = request(
        2,
        RequestBody::ProjectCommand {
            project: support::PROJECT,
            command_id: support::command(1),
            command: botd_domain::ProjectCommand::Create {
                title: "demo".to_owned(),
                root: "/srv/demo".to_owned(),
            },
        },
    );
    send_on(&mut stream, &create).await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));
    let query = request(
        3,
        RequestBody::QueryActivity {
            query: botd_protocol::ActivityQuery::Filter(Box::new(botd_protocol::ActivityFilter {
                kind: vec!["event.*".to_owned()],
                ..botd_protocol::ActivityFilter::default()
            })),
        },
    );
    send_on(&mut stream, &query).await;
    assert!(
        matches!(recv(&mut stream).await, ServerFrame::Error(e) if e.code == ErrorCode::Forbidden)
    );
    let mut local = running.connect().await;
    send(&mut local, &query).await;
    let rows = match recv(&mut local).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Activity {
                answer: botd_protocol::ActivityAnswer::Rows { rows, .. },
            } => rows,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(rows.len(), 1, "{rows:?}");
    let origin = &rows[0].origin;
    assert_eq!(origin["via"]["type"], "device", "{origin}");
    assert_eq!(origin["via"]["device"], "test-phone", "{origin}");
    running.stop().await;
}

#[tokio::test]
async fn nothing_but_a_refusal_answers_a_peer_before_it_authenticates() {
    let running = listening().await;
    // A first frame that is not a hello.
    let (code, waited) = refused(&running, &ClientFrame::Heartbeat).await;
    assert_eq!(code, ErrorCode::Unauthenticated);
    assert!(waited >= Duration::from_millis(900));
    // Another protocol, with a token the server does not know.
    let unknown = DeviceToken(format!("bdt_{}", "0".repeat(64)));
    let older = ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION + 1,
        client: "tcp test".to_owned(),
        token: Some(unknown),
        pair: None,
    });
    let (code, _) = refused(&running, &older).await;
    assert_eq!(code, ErrorCode::Unauthenticated);
    // The same, with a good token, is told the versions.
    let code = code_for(&running).await;
    let token = pair(&running, &code).await.paired.unwrap().token;
    let newer = ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION + 1,
        client: "tcp test".to_owned(),
        token: Some(token),
        pair: None,
    });
    let (code, _) = refused(&running, &newer).await;
    assert_eq!(code, ErrorCode::VersionMismatch);
    running.stop().await;
}

#[tokio::test]
async fn a_hello_too_large_to_be_one_is_closed_unanswered() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let running = listening().await;
    let (mut stream, _) = tls(&running).await;
    stream
        .write_all(&(64 * 1024u32).to_be_bytes())
        .await
        .unwrap();
    stream.write_all(&[b' '; 1024]).await.unwrap();
    stream.flush().await.unwrap();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest)).await;
    assert!(read.is_ok(), "the connection stayed open");
    assert!(rest.is_empty(), "{rest:?}");
    running.stop().await;
}

#[tokio::test]
async fn connections_that_have_not_authenticated_are_capped() {
    let running = listening().await;
    let mut held = Vec::new();
    for _ in 0..64 {
        held.push(TcpStream::connect(address(&running)).await.unwrap());
    }
    // Let the server accept every one of them.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(Seen::default()) as Arc<dyn ServerCertVerifier>)
    .with_no_client_auth();
    let tcp = TcpStream::connect(address(&running)).await.unwrap();
    let over = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("botd").unwrap(), tcp)
        .await;
    assert!(over.is_err(), "a connection past the cap was served");
    drop(held);
    // The places come back as the held connections close.
    let served = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (mut stream, _) = tls(&running).await;
            send_on(&mut stream, &hello(None, None)).await;
            if let Ok(Ok(Some(_))) = tokio::time::timeout(
                Duration::from_secs(2),
                codec::read::<ServerFrame>(&mut stream),
            )
            .await
            {
                return;
            }
        }
    })
    .await;
    assert!(served.is_ok(), "the cap did not free up");
    running.stop().await;
}

#[tokio::test]
async fn a_missing_certificate_is_made_again_from_the_key() {
    let running = listening().await;
    let dir = running.paths.path(Location::ServerTls);
    let key = std::fs::read(dir.join("key.pem")).unwrap();
    std::fs::remove_file(dir.join("cert.pem")).unwrap();
    let running = running
        .restart_with(&[r#"server.listen=["127.0.0.1:0"]"#.to_owned()])
        .await;
    assert_eq!(std::fs::read(dir.join("key.pem")).unwrap(), key);
    let code = code(&running, None).await;
    let (_, seen) = tls(&running).await;
    assert_eq!(code.fingerprint, seen.to_string());
    running.stop().await;
}

#[tokio::test]
async fn paired_operators_never_inherit_local_database_owner_access() {
    use botd_domain::{ActivityBound, ActivityQuery};
    let running = listening().await;
    let code = code(&running, Some(DeviceRole::Operator)).await;
    let device = pair(&running, &code.code).await.paired.unwrap();
    let (mut stream, _) = with_token(&running, &device.token).await;
    for body in [
        RequestBody::QueryActivity {
            query: ActivityQuery::Sql {
                statement: "SELECT count(*) FROM peer_receipts".into(),
                limit: None,
            },
        },
        RequestBody::QueryActivity {
            query: ActivityQuery::Show {
                id: "deadbeef".into(),
            },
        },
        RequestBody::PruneActivity {
            before: ActivityBound::Ago(3600),
        },
    ] {
        send_on(&mut stream, &request(11, body)).await;
        assert!(
            matches!(recv(&mut stream).await, ServerFrame::Error(e) if e.code == ErrorCode::Forbidden)
        );
    }
    send_on(
        &mut stream,
        &request(12, RequestBody::DescribeServer { project: None }),
    )
    .await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));
    running.stop().await;
}

fn peer_requests() -> [(u64, RequestBody); 11] {
    let task = botd_domain::TaskId::from_u128(101);
    let review = support::command(102);
    [
        (1, RequestBody::ReviewPeerTask { task }),
        (
            2,
            RequestBody::DecidePeerTask {
                task,
                review,
                approve: true,
            },
        ),
        (
            3,
            RequestBody::DecidePeerTask {
                task,
                review,
                approve: false,
            },
        ),
        (4, RequestBody::ReadPeerDecision { task }),
        (
            10,
            RequestBody::ReviewPeerWorker {
                parent: task,
                task,
                command: support::command(103),
                action: botd_protocol::PeerWorkerAction::Present,
            },
        ),
        (
            11,
            RequestBody::ConfirmPeerWorker {
                parent: task,
                task,
                command: support::command(103),
                action: botd_protocol::PeerWorkerAction::Receive,
                review,
            },
        ),
        (
            8,
            RequestBody::ReviewPeerRestage {
                parent: task,
                command: support::command(103),
                task,
            },
        ),
        (
            9,
            RequestBody::RestagePeerTask {
                parent: task,
                command: support::command(103),
                task,
                review,
            },
        ),
        (
            7,
            RequestBody::RevokePeerLink {
                receiver_name: "nas".into(),
                receiver_issuer: review.to_string(),
                receiver_key: [1; 32],
                sender_name: "mac".into(),
                sender_issuer: task.to_string(),
                sender_key: [2; 32],
                enrollment: support::command(104).to_string(),
                revision: 1,
            },
        ),
        (
            5,
            RequestBody::ReviewPeerSend {
                parent: task,
                command: support::command(103),
            },
        ),
        (
            6,
            RequestBody::SendPeerTask {
                parent: task,
                command: support::command(103),
                review,
            },
        ),
    ]
}

async fn refused_peer_review(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    expected: Option<&str>,
) {
    for (id, body) in peer_requests() {
        codec::write(stream, &request(id, body)).await.unwrap();
        let frame = recv(stream).await;
        let ServerFrame::Error(error) = frame else {
            panic!("expected a refusal for request {id}, got {frame:?}");
        };
        assert_eq!(error.id, Some(botd_protocol::CallId(id)));
        assert_eq!(error.code, ErrorCode::Forbidden);
        if matches!(id, 5 | 6 | 8..=11) && expected == Some("peer review unavailable") {
            assert_eq!(error.message, "peer dispatch unavailable");
        } else if let Some(message) = expected {
            assert_eq!(error.message, message);
        } else {
            assert_ne!(error.message, "peer review unavailable");
            assert_ne!(error.message, "peer dispatch unavailable");
        }
    }
}

#[tokio::test]
async fn peer_review_requires_a_local_operator_and_a_staged_task() {
    let running = listening().await;
    let mut local = running.connect().await;
    refused_peer_review(&mut local, Some("peer review unavailable")).await;

    for (device, role) in [
        (DeviceRole::Operator, Role::Operator),
        (DeviceRole::Observer, Role::Observer),
    ] {
        let code = code(&running, Some(device)).await;
        let paired = pair(&running, &code.code).await.paired.unwrap();
        let (mut stream, hello) = with_token(&running, &paired.token).await;
        assert_eq!(hello.role, role);
        refused_peer_review(&mut stream, Some("peer review requires a local operator")).await;
    }
    drop(local);
    running.stop().await;
}

/// The held profile starts this test in the harness process group. Check
/// its actual socket role before allowing the fake to start the turn.
#[tokio::test]
async fn fake_harness() {
    use std::os::unix::ffi::OsStrExt;

    if !botd_engine::fake::is_child() {
        return;
    }
    let log = std::path::PathBuf::from(std::env::var_os(botd_engine::fake::LOG_ENV).unwrap());
    let socket = std::fs::read(log.with_extension("socket")).unwrap();
    let mut stream = tokio::net::UnixStream::connect(std::ffi::OsStr::from_bytes(&socket))
        .await
        .unwrap();
    send(&mut stream, &support::hello(PROTOCOL_VERSION)).await;
    assert!(
        matches!(recv(&mut stream).await, ServerFrame::Hello(hello) if hello.role == Role::Agent)
    );
    refused_peer_review(&mut stream, None).await;
    drop(stream);
    std::fs::write(log.with_extension("checked"), b"agent").unwrap();
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_harness_cannot_review_or_decide_peer_tasks_on_the_local_socket() {
    use std::os::unix::ffi::OsStrExt;

    let running = Running::start_with_held_sessions().await;
    let log = support::fake_log(&running.paths);
    std::fs::write(
        log.with_extension("socket"),
        running.paths.path(Location::Socket).as_os_str().as_bytes(),
    )
    .unwrap();
    let _ = support::held_task(&running).await;
    assert_eq!(
        std::fs::read(log.with_extension("checked")).unwrap(),
        b"agent"
    );
    running.stop().await;
}

#[tokio::test]
async fn scoped_memory_refuses_both_paired_roles_before_contacting_memory() {
    use botd_domain::{BotName, MemoryCall, Mind};
    const CHILD: &str = "BOTD_TEST_SCOPED_MEMORY";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scoped_memory_refuses_both_paired_roles_before_contacting_memory",
            ])
            .env(CHILD, "1")
            .env("BOTD_MEM_SOCKET_CREDENTIALS", "/missing/credentials.json")
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    let running = listening().await;
    for role in [DeviceRole::Operator, DeviceRole::Observer] {
        let invitation = code(&running, Some(role)).await;
        let device = pair(&running, &invitation.code).await.paired.unwrap();
        let (mut stream, _) = with_token(&running, &device.token).await;
        for (id, call) in [
            (1, MemoryCall::Capabilities),
            (2, MemoryCall::List(botd_domain::MemoryQuery::default())),
            (3, MemoryCall::Import { files: vec![] }),
        ] {
            let body = RequestBody::CurateMemory {
                bot: BotName::new("chief").unwrap(),
                mind: Mind::Bot,
                call,
            };
            codec::write(&mut stream, &request(id, body)).await.unwrap();
            let ServerFrame::Error(error) = recv(&mut stream).await else {
                panic!("paired device reached scoped memory");
            };
            assert_eq!(error.id, Some(botd_protocol::CallId(id)));
            assert_eq!(error.code, ErrorCode::Forbidden);
            assert_eq!(error.message, "memory access denied");
        }
    }
    running.stop().await;
}
