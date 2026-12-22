//! Mutual peer authentication over loopback with disposable keys.
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::time::Duration;

use botd_domain::{DaemonName, federation::Authority};
use botd_server::links::transport::{Endpoint, Remote, fingerprint};
use botd_server::links::{Registry, Session};
use rustls::ProtocolVersion;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

struct Peer {
    authority: Authority,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Peer {
    fn new(name: &str, issuer: u128) -> Self {
        let pair = rcgen::generate_simple_self_signed(vec![name.to_owned()]).unwrap();
        let cert = pair.cert.der().clone();
        let authority = Authority {
            issuer: Uuid::from_u128(issuer),
            name: DaemonName::new(name).unwrap(),
            key_fingerprint: fingerprint(&cert).unwrap(),
        };
        Self {
            authority,
            cert,
            key: PrivatePkcs8KeyDer::from(pair.signing_key).into(),
        }
    }

    fn endpoint(&self) -> Endpoint {
        Endpoint::new(
            self.authority.clone(),
            self.cert.clone(),
            self.key.clone_key(),
        )
        .unwrap()
    }

    fn remote(&self) -> Remote {
        Remote::new(self.authority.clone(), self.cert.clone()).unwrap()
    }
}

fn registry(dir: &tempfile::TempDir, receiver: &Peer) -> Mutex<Registry> {
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    Mutex::new(Registry::open(dir.path(), &receiver.authority).unwrap())
}

async fn exchange(
    sender: &Endpoint,
    receiver: &Endpoint,
    expected_sender: &Remote,
    expected_receiver: &Remote,
    registry: &Mutex<Registry>,
    token: &[u8; 32],
) -> Option<Session> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (server, _)) =
        tokio::try_join!(TcpStream::connect(address), listener.accept()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::join!(
            sender.connect(client, expected_receiver, token),
            receiver.accept(server, expected_sender, registry)
        )
    })
    .await
    .unwrap();
    match result {
        (Ok(outbound), Ok((inbound, session))) => {
            let (_, client) = outbound.get_ref();
            let (_, server) = inbound.get_ref();
            assert_eq!(client.protocol_version(), Some(ProtocolVersion::TLSv1_3));
            assert_eq!(server.protocol_version(), Some(ProtocolVersion::TLSv1_3));
            assert_eq!(client.alpn_protocol(), Some(b"botd-peer/1".as_slice()));
            assert_eq!(server.alpn_protocol(), Some(b"botd-peer/1".as_slice()));
            assert!(registry.lock().unwrap().current(&session));
            Some(session)
        }
        (Err(_), Err(_)) => None,
        _ => panic!("peer endpoints disagreed about authentication"),
    }
}

#[tokio::test]
async fn a_pinned_link_requires_a_current_token_even_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mac = Peer::new("mac", 1);
    let nas = Peer::new("nas", 2);
    let sender = mac.endpoint();
    let receiver = nas.endpoint();
    let from = mac.remote();
    let to = nas.remote();
    let first = registry(&dir, &nas);
    let token = first.lock().unwrap().enroll(&mac.authority).unwrap();
    let old = exchange(&sender, &receiver, &from, &to, &first, token.expose())
        .await
        .unwrap();
    drop(first);

    let reopened = registry(&dir, &nas);
    assert!(!reopened.lock().unwrap().current(&old));
    let mut wrong = *token.expose();
    wrong[0] ^= 1;
    assert!(
        exchange(&sender, &receiver, &from, &to, &reopened, &wrong)
            .await
            .is_none()
    );
    let current = exchange(&sender, &receiver, &from, &to, &reopened, token.expose())
        .await
        .unwrap();
    {
        let mut links = reopened.lock().unwrap();
        let version = links.version(&mac.authority).unwrap();
        links.revoke(&mac.authority, version).unwrap();
        assert!(!links.current(&current));
    }
    assert!(
        exchange(&sender, &receiver, &from, &to, &reopened, token.expose())
            .await
            .is_none()
    );
}

#[tokio::test]
async fn neither_a_valid_token_nor_matching_names_can_replace_mutual_pins() {
    let dir = tempfile::tempdir().unwrap();
    let mut mac = Peer::new("mac", 1);
    let mut nas = Peer::new("nas", 2);
    let links = registry(&dir, &nas);
    let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
    let sender = mac.endpoint();
    let receiver = nas.endpoint();
    let from = mac.remote();
    let to = nas.remote();
    let check = async |client: &Endpoint, server: &Endpoint| {
        exchange(client, server, &from, &to, &links, token.expose()).await
    };
    assert!(check(&sender, &receiver).await.is_some());
    assert!(
        check(&Peer::new("mac", 1).endpoint(), &receiver)
            .await
            .is_none()
    );
    assert!(
        check(&sender, &Peer::new("nas", 2).endpoint())
            .await
            .is_none()
    );

    mac.authority.name = DaemonName::new("other").unwrap();
    assert!(check(&mac.endpoint(), &receiver).await.is_none());
    mac.authority.name = DaemonName::new("mac").unwrap();
    mac.authority.issuer = Uuid::from_u128(3);
    nas.authority.issuer = Uuid::from_u128(4);
    assert!(check(&mac.endpoint(), &receiver).await.is_none());
    assert!(check(&sender, &nas.endpoint()).await.is_none());
    // Both peers agree on the new receiver, but its registry belongs to the old issuer.
    assert!(
        exchange(
            &sender,
            &nas.endpoint(),
            &from,
            &nas.remote(),
            &links,
            token.expose()
        )
        .await
        .is_none()
    );
}

#[test]
fn inconsistent_authority_pins_are_rejected_before_dialing() {
    let peer = Peer::new("mac", 1);
    let other = Peer::new("mac", 1);
    assert!(Remote::new(peer.authority.clone(), other.cert.clone()).is_err());
    assert!(Endpoint::new(peer.authority, other.cert, other.key).is_err());
}

#[tokio::test]
async fn an_open_tls_session_cannot_reuse_a_revoked_grant() {
    use botd_domain::federation::{
        Action, Actor, Attempt, Denial, Grant, Policy, Principal, Route, Scope, Subject,
    };
    use botd_domain::{Address, BotId, CommandId, Hops, Timestamp};
    let dir = tempfile::tempdir().unwrap();
    let mac = Peer::new("mac", 1);
    let nas = Peer::new("nas", 2);
    let links = registry(&dir, &nas);
    let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (client, (server, _)) = tokio::try_join!(
        TcpStream::connect(listener.local_addr().unwrap()),
        listener.accept()
    )
    .unwrap();
    let (sender, receiver) = (mac.endpoint(), nas.endpoint());
    let (from, to) = (mac.remote(), nas.remote());
    let (_outbound, (_inbound, session)) = tokio::try_join!(
        sender.connect(client, &to, token.expose()),
        receiver.accept(server, &from, &links)
    )
    .unwrap();
    let route = Route {
        from: mac.authority,
        to: nas.authority,
    };
    let actor = |authority: &Authority, name: &str, subject| Actor {
        principal: Principal {
            issuer: authority.issuer,
            subject,
        },
        address: Address::new(name, &authority.name).unwrap(),
    };
    let scope = Scope {
        person: actor(&route.from, "ana", Subject::Person(Uuid::from_u128(3))),
        bots: vec![actor(
            &route.from,
            "chief",
            Subject::Bot(BotId::from_u128(4)),
        )],
        recipient: actor(&route.to, "builder", Subject::Bot(BotId::from_u128(5))),
        action: Action::HandOff,
    };
    let grant = Grant {
        scope: scope.clone(),
        expires: Timestamp(20),
    };
    let mut state = links.lock().unwrap();
    let initial = state.version(&route.from).unwrap();
    let version = state
        .replace_grants(&route.from, initial, vec![grant.clone()])
        .unwrap();
    let policy = Policy {
        route: route.clone(),
        enrollment: version.enrollment,
        revision: version.revision,
        generation: Uuid::now_v7(),
        max_hops: Hops::new(1),
        eligible: vec![
            scope.person.clone(),
            scope.bots[0].clone(),
            scope.recipient.clone(),
        ],
        link: vec![grant.clone()],
        bot: vec![grant],
    };
    let attempt = Attempt {
        route: &route,
        scope: &scope,
        command: CommandId::from_u128(6),
        enrollment: version.enrollment,
        revision: version.revision,
        generation: policy.generation,
        now: Timestamp(10),
        hops: Hops::new(1),
    };
    assert!(state.receive(&session, &policy, &attempt).is_ok());
    let revoked = state.replace_grants(&route.from, version, vec![]).unwrap();
    assert_eq!(
        state.receive(&session, &policy, &attempt),
        Err(Denial::ChangedPolicy)
    );
    state.revoke(&route.from, revoked).unwrap();
    assert_eq!(
        state.receive(&session, &policy, &attempt),
        Err(Denial::UnboundRoute)
    );
}

#[tokio::test]
async fn a_silent_socket_cannot_hold_either_handshake_open() {
    let dir = tempfile::tempdir().unwrap();
    let mac = Peer::new("mac", 1);
    let nas = Peer::new("nas", 2);
    let links = registry(&dir, &nas);
    let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (_silent_server, _)) =
        tokio::try_join!(TcpStream::connect(address), listener.accept()).unwrap();
    let (_silent_client, (server, _)) =
        tokio::try_join!(TcpStream::connect(address), listener.accept()).unwrap();
    let (sender, receiver) = (mac.endpoint(), nas.endpoint());
    let (from, to) = (mac.remote(), nas.remote());
    let (a, b) = tokio::time::timeout(Duration::from_secs(14), async {
        tokio::join!(
            sender.connect(client, &to, token.expose()),
            receiver.accept(server, &from, &links)
        )
    })
    .await
    .unwrap();
    assert_eq!(a.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
    assert_eq!(b.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
}
