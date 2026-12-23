//! Mutual peer authentication over loopback with disposable keys.
mod support;

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_domain::federation::{
    Action, Actor, Attempt, Authority, Delivery, Denial, Grant, Policy, Principal, Route, Scope,
    Subject,
};
use botd_domain::{Address, BotId, CommandId, DaemonName, Hops, TaskId, Timestamp};
use botd_server::links::transport::{Endpoint, Handoff, Remote, fingerprint};
use botd_server::links::{Registry, Session, Version};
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

async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, (server, _)) =
        tokio::try_join!(TcpStream::connect(address), listener.accept()).unwrap();
    (client, server)
}

async fn exchange(
    sender: &Endpoint,
    receiver: &Endpoint,
    expected_sender: &Remote,
    expected_receiver: &Remote,
    registry: &Mutex<Registry>,
    token: &[u8; 32],
) -> Option<Session> {
    let (client, server) = sockets().await;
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

fn handoff_scope(route: &Route) -> Scope {
    let actor = |authority: &Authority, name: &str, subject| Actor {
        principal: Principal {
            issuer: authority.issuer,
            subject,
        },
        address: Address::new(name, &authority.name).unwrap(),
    };
    Scope {
        person: actor(&route.from, "ana", Subject::Person(Uuid::from_u128(3))),
        bots: vec![actor(
            &route.from,
            "chief",
            Subject::Bot(BotId::from_u128(4)),
        )],
        recipient: actor(&route.to, "builder", Subject::Bot(BotId::from_u128(5))),
        action: Action::HandOff,
    }
}

fn handoff_policy(route: &Route, grant: Grant, version: Version) -> Policy {
    let scope = &grant.scope;
    Policy {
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
    }
}

#[tokio::test]
async fn an_open_tls_session_cannot_reuse_a_revoked_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mac = Peer::new("mac", 1);
    let nas = Peer::new("nas", 2);
    let links = registry(&dir, &nas);
    let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
    let (client, server) = sockets().await;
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
    let scope = handoff_scope(&route);
    let grant = Grant {
        scope: scope.clone(),
        expires: Timestamp(20),
    };
    let mut state = links.lock().unwrap();
    let initial = state.version(&route.from).unwrap();
    let version = state
        .replace_grants(&route.from, initial, vec![grant.clone()])
        .unwrap();
    let policy = handoff_policy(&route, grant, version);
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

fn install_grant(links: &Mutex<Registry>, route: &Route, grant: &Grant) -> Version {
    let mut state = links.lock().unwrap();
    let initial = state.version(&route.from).unwrap();
    state
        .replace_grants(&route.from, initial, vec![grant.clone()])
        .unwrap()
}

fn build_request() -> Handoff {
    Handoff {
        parent: Some(TaskId::from_u128(7)),
        title: "Check the build".into(),
        brief: "Run tests and report failures.".into(),
    }
}

#[tokio::test]
async fn handoffs_require_both_local_grants_and_fresh_receiver_authority() {
    let dir = tempfile::tempdir().unwrap();
    let mac = Peer::new("mac", 1);
    let nas = Peer::new("nas", 2);
    let links = registry(&dir, &nas);
    let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
    let route = Route {
        from: mac.authority.clone(),
        to: nas.authority.clone(),
    };
    let grant = Grant {
        scope: handoff_scope(&route),
        expires: Timestamp(i64::MAX),
    };
    let version = install_grant(&links, &route, &grant);
    let inbound = handoff_policy(&route, grant.clone(), version);
    let local = Version {
        enrollment: Uuid::now_v7(),
        revision: std::num::NonZeroU64::MIN,
    };
    let outbound = handoff_policy(&route, grant.clone(), local);
    assert_ne!(outbound.revision, inbound.revision);
    assert_ne!(outbound.generation, inbound.generation);
    let work = build_request();
    let (sender, receiver) = (mac.endpoint(), nas.endpoint());
    let (from, to) = (mac.remote(), nas.remote());
    let command = CommandId::from_u128(6);
    let offer = async |policy: &Policy, scope: &Scope| {
        let attempt = Attempt {
            route: &policy.route,
            scope,
            command,
            enrollment: policy.enrollment,
            revision: policy.revision,
            generation: policy.generation,
            now: Timestamp(10),
            hops: Hops::new(1),
        };
        let (client, server) = sockets().await;
        tokio::time::timeout(Duration::from_secs(12), async {
            tokio::join!(
                sender.send_handoff(client, &to, token.expose(), policy, &attempt, &work),
                receiver.read_handoff(server, &from, &links, inbound.generation)
            )
        })
        .await
        .unwrap()
    };

    let mut no_bot = outbound.clone();
    no_bot.bot.clear();
    let mut no_link = outbound.clone();
    no_link.link.clear();
    let mut expired = outbound.clone();
    expired.bot[0].expires = Timestamp(20);
    let mut misrouted = outbound.clone();
    misrouted.route.to.key_fingerprint[0] ^= 1;
    for denied in [no_bot, no_link, expired, misrouted] {
        let (sent, read) = offer(&denied, &grant.scope).await;
        assert!(sent.is_err() && read.is_err());
    }

    let mut other = grant.clone();
    other.scope.person.principal.subject = Subject::Person(Uuid::from_u128(8));
    let alternate = handoff_policy(&route, other.clone(), local);
    let (sent, read) = offer(&alternate, &other.scope).await;
    sent.unwrap();
    assert_eq!(
        read.unwrap().admit(&links.lock().unwrap(), &inbound),
        Err(Denial::LinkAccess)
    );

    let (sent, read) = offer(&outbound, &grant.scope).await;
    sent.unwrap();
    let pending = read.unwrap();
    let mut state = links.lock().unwrap();
    let delivery = Delivery {
        issuer: route.from.issuer,
        command,
    };
    assert_eq!(
        pending.admit(&state, &inbound),
        Ok((delivery, &grant.scope, &work))
    );
    let mut reloaded = inbound.clone();
    reloaded.generation = Uuid::now_v7();
    assert_eq!(pending.admit(&state, &reloaded), Err(Denial::ChangedPolicy));
    let revoked = state.replace_grants(&route.from, version, vec![]).unwrap();
    assert_eq!(pending.admit(&state, &inbound), Err(Denial::ChangedPolicy));
    let fresh = handoff_policy(&route, grant, revoked);
    assert_eq!(pending.admit(&state, &fresh), Err(Denial::ChangedPolicy));
}

fn builder_decl(root: &std::path::Path) -> botd_engine::BotDecl {
    use botd_domain::{BotName, ModelId, ModelSelection, PermissionMode, ProfileId};
    botd_engine::BotDecl {
        id: BotId::from_u128(5),
        name: BotName::new("builder").unwrap(),
        avatar: None,
        contact: botd_config::value::ContactMode::Private,
        internal_senders: vec![],
        description: "Builds projects".into(),
        instructions: "Check builds".into(),
        profile: ProfileId("fake".into()),
        model: ModelSelection {
            model: ModelId("fake-model".into()),
            options: std::collections::BTreeMap::new(),
        },
        permission_mode: PermissionMode::Auto,
        follows_defaults: false,
        soul: botd_config::bots::SoulSource::none(),
        home: root.join("builder"),
        access: botd_config::schema::Access::none(),
    }
}

#[test]
fn fake_harness() {
    support::fake_harness();
}

async fn boot_receiver(
    root: &std::path::Path,
    db: &botd_engine::testing::TestDatabase,
    receiver: &Authority,
) -> botd_engine::Engine {
    boot_peer(
        root,
        db,
        botd_engine::Identity::new(receiver.name.clone(), "owen"),
        builder_decl(root),
        None,
    )
    .await
}

async fn boot_peer(
    root: &std::path::Path,
    db: &botd_engine::testing::TestDatabase,
    identity: botd_engine::Identity,
    declaration: botd_engine::BotDecl,
    log: Option<std::path::PathBuf>,
) -> botd_engine::Engine {
    use botd_engine::{
        ActivityConfig, BotsConfig, Durability, Engine, EngineConfig, NoCheckpoints, ProcessLedger,
        ServerInstanceId,
    };

    let ledger = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(ledger) =
                ProcessLedger::open(&root.join("processes"), ServerInstanceId::random())
            {
                break ledger;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first engine released its process ledger");
    let (engine, boot) = Engine::start(EngineConfig {
        identity,
        database: db.target().clone(),
        legacy_database: None,
        durability: Durability::Normal,
        drivers: vec![support::fake_driver(&ledger, log)],
        ledger,
        checkpoints: Arc::new(NoCheckpoints),
        workdir: root.to_owned(),
        asks: root.join("asks"),
        interrupt_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        session_idle_timeout: Duration::from_secs(10),
        max_sessions: std::collections::BTreeMap::new(),
        memory: Err("no memory server".into()),
        bots: Some(BotsConfig {
            declared: vec![declaration],
            max_hops: Hops::new(1),
            ..BotsConfig::default()
        }),
        activity: ActivityConfig::new(root.join("attachments")),
        tool_endpoint: None,
    })
    .await
    .unwrap();
    assert!(
        boot.bots.is_empty() && boot.unrecovered.is_empty(),
        "{boot:?}"
    );
    engine
}

async fn wait_for_writer(sql: &botd_engine::testing::Session) {
    tokio::time::timeout(Duration::from_secs(3), async {
            while sql.scalar("SELECT count(*) FROM pg_locks WHERE relation='botd_write_lock'::regclass AND NOT granted") == "0" {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.expect("the database writer is waiting");
}

async fn revoke_while_blocked(
    db: &botd_engine::testing::TestDatabase,
    submit: impl Future<Output = Result<botd_engine::PeerAccepted, botd_engine::PeerError>>,
    revoke: impl FnOnce(),
    expected: Denial,
) {
    let sql = db.session();
    sql.execute("BEGIN; LOCK TABLE botd_write_lock IN EXCLUSIVE MODE");
    let change = async {
        wait_for_writer(&sql).await;
        revoke();
        sql.execute("COMMIT");
    };
    let (result, ()) = tokio::join!(submit, change);
    assert_eq!(result, Err(botd_engine::PeerError::Denied(expected)));
}

struct LinkPair {
    links: Arc<Mutex<Registry>>,
    token: botd_server::links::Token,
    policy: Arc<Mutex<Policy>>,
    outbound: Policy,
    version: Version,
    mac: Peer,
    nas: Peer,
}

impl LinkPair {
    fn new(dir: &tempfile::TempDir) -> Self {
        let mac = Peer::new("mac", 1);
        let nas = Peer::new("nas", 2);
        let links = Arc::new(registry(dir, &nas));
        let token = links.lock().unwrap().enroll(&mac.authority).unwrap();
        let route = Route {
            from: mac.authority.clone(),
            to: nas.authority.clone(),
        };
        let grant = Grant {
            scope: handoff_scope(&route),
            expires: Timestamp(i64::MAX),
        };
        let version = install_grant(&links, &route, &grant);
        let policy = Arc::new(Mutex::new(handoff_policy(&route, grant.clone(), version)));
        let outbound = handoff_policy(
            &route,
            grant.clone(),
            Version {
                enrollment: Uuid::now_v7(),
                revision: std::num::NonZeroU64::MIN,
            },
        );

        Self {
            links,
            token,
            policy,
            outbound,
            version,
            mac,
            nas,
        }
    }

    fn reopen(self, dir: &tempfile::TempDir) -> Self {
        drop(self.links);
        let links = Arc::new(registry(dir, &self.nas));
        self.policy.lock().unwrap().generation = Uuid::now_v7();
        Self { links, ..self }
    }

    async fn submit(
        &self,
        engine: &botd_engine::Engine,
        pending: botd_server::links::transport::Pending,
    ) -> Result<botd_engine::PeerAccepted, botd_engine::PeerError> {
        pending
            .commit(engine, Arc::clone(&self.links), Arc::clone(&self.policy))
            .await
    }

    fn attempt(&self) -> Attempt<'_> {
        let outbound = &self.outbound;
        Attempt {
            route: &outbound.route,
            scope: &outbound.link[0].scope,
            command: CommandId::from_u128(6),
            enrollment: outbound.enrollment,
            revision: outbound.revision,
            generation: outbound.generation,
            now: Timestamp(10),
            hops: Hops::new(1),
        }
    }

    async fn receive(&self, work: &Handoff) -> botd_server::links::transport::Pending {
        let Self {
            links,
            token,
            policy,
            outbound,
            mac,
            nas,
            ..
        } = self;
        let attempt = self.attempt();
        let (sender, receiver) = (mac.endpoint(), nas.endpoint());
        let (from, to) = (mac.remote(), nas.remote());

        let generation = policy.lock().unwrap().generation;
        let (client, server) = sockets().await;
        let ((), pending) = tokio::try_join!(
            sender.send_handoff(client, &to, token.expose(), outbound, &attempt, work),
            receiver.read_handoff(server, &from, links, generation)
        )
        .unwrap();
        pending
    }

    async fn request(
        &self,
        work: &Handoff,
        handle: impl AsyncFnOnce(botd_server::links::transport::Incoming),
    ) -> std::io::Result<TaskId> {
        let (client, server) = sockets().await;
        let (sender, receiver) = (self.mac.endpoint(), self.nas.endpoint());
        let (from, to) = (self.mac.remote(), self.nas.remote());
        let attempt = self.attempt();
        let (result, ()) = tokio::join!(
            sender.request_handoff(
                client,
                &to,
                self.token.expose(),
                &self.outbound,
                &attempt,
                work
            ),
            async {
                let incoming = receiver
                    .receive_handoff(
                        server,
                        &from,
                        Arc::clone(&self.links),
                        Arc::clone(&self.policy),
                    )
                    .await
                    .unwrap();
                handle(incoming).await;
            }
        );
        result
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_acknowledgement_requires_a_current_link_even_on_replay() {
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let work = build_request();

    // Commit durably but lose the reply. The TLS handshake alone cannot
    // tell the sender that the recipient accepted the task.
    let lost = pair
        .request(&work, async |incoming| {
            drop(incoming.commit(&engine).await.unwrap());
        })
        .await;
    assert!(lost.is_err(), "{lost:?}");
    let committed = db.session().scalar("SELECT task_id FROM peer_receipts");
    engine.shutdown().await;
    drop(engine);

    let pair = pair.reopen(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let task = pair
        .request(&work, async |incoming| {
            incoming
                .commit(&engine)
                .await
                .unwrap()
                .send()
                .await
                .unwrap();
        })
        .await
        .unwrap();
    assert_eq!(task.to_string(), committed);

    let mut changed = work.clone();
    changed.brief = "A different request under the same command".into();
    let conflict = pair
        .request(&changed, async |incoming| {
            assert!(matches!(
                incoming.commit(&engine).await,
                Err(botd_engine::PeerError::Conflict)
            ));
        })
        .await;
    assert!(conflict.is_err(), "{conflict:?}");

    let revoked = pair
        .request(&work, async |incoming| {
            let reply = incoming.commit(&engine).await.unwrap();
            pair.links
                .try_lock()
                .unwrap()
                .revoke(&pair.mac.authority, pair.version)
                .unwrap();
            assert!(reply.send().await.is_err());
        })
        .await;
    assert!(revoked.is_err(), "{revoked:?}");
    assert_one_queued_task(&engine, &db, task).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reviewing_a_queued_handoff_requires_a_durable_match_and_live_access() {
    use botd_engine::{Engine, PeerError, testing::TestDatabase};

    let db = TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let work = build_request();
    let review = async |pair: &LinkPair, engine: &Engine, work: &Handoff| {
        pair.receive(work)
            .await
            .review(engine, Arc::clone(&pair.links), Arc::clone(&pair.policy))
            .await
    };

    // An authenticated frame cannot create the receipt it asks to inspect.
    assert!(matches!(
        review(&pair, &engine, &work).await,
        Err(PeerError::Conflict | PeerError::Denied(_))
    ));
    assert_eq!(
        db.session().scalar("SELECT count(*) FROM peer_receipts"),
        "0"
    );
    let accepted = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap();
    assert!(!accepted.duplicate);
    engine.shutdown().await;
    drop(engine);

    let pair = pair.reopen(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let mut changed = work.clone();
    changed.brief = "A different task under the original command".into();
    assert!(matches!(
        review(&pair, &engine, &changed).await,
        Err(PeerError::Conflict | PeerError::Denied(_))
    ));
    let held = review(&pair, &engine, &work).await.unwrap();
    let request = held.request().unwrap();
    assert_eq!(request.task_id(), accepted.task);
    assert_eq!(request.scope, pair.outbound.link[0].scope);
    assert_eq!(request.parent, work.parent);
    assert_eq!(request.title, work.title);
    assert_eq!(request.brief, work.brief);
    pair.policy.lock().unwrap().generation = Uuid::now_v7();
    assert!(matches!(held.request(), Err(PeerError::Denied(_))));

    let renewed = review(&pair, &engine, &work).await.unwrap();
    assert_eq!(renewed.request().unwrap().task_id(), accepted.task);
    pair.links
        .lock()
        .unwrap()
        .revoke(&pair.mac.authority, pair.version)
        .unwrap();
    assert!(matches!(renewed.request(), Err(PeerError::Denied(_))));
    assert_one_queued_task(&engine, &db, accepted.task).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restoring_receiver_grants_or_reenrolling_cannot_replay_an_old_receipt() {
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let work = build_request();
    let task = pair
        .request(&work, async |incoming| {
            let reply = incoming.commit(&engine).await.unwrap();
            reply.send().await.unwrap();
        })
        .await
        .unwrap();
    let original = pair.version;
    let grant = &pair.outbound.link[0];
    let route = &pair.outbound.route;
    let expect_conflict = async |current: &LinkPair| {
        let result = current
            .request(&work, async |incoming| {
                assert!(matches!(
                    incoming.commit(&engine).await,
                    Err(botd_engine::PeerError::Conflict)
                ));
            })
            .await;
        assert!(
            result.is_err(),
            "sender received an old receipt: {result:?}"
        );
    };

    // The exact same grant is live again under a new revision.
    pair.links
        .lock()
        .unwrap()
        .replace_grants(&route.from, original, vec![])
        .unwrap();
    pair.version = install_grant(&pair.links, route, grant);
    assert_eq!(pair.version.enrollment, original.enrollment);
    assert_ne!(pair.version.revision, original.revision);
    *pair.policy.lock().unwrap() = handoff_policy(route, grant.clone(), pair.version);
    expect_conflict(&pair).await;

    // Enroll the same issuer and keys again. Even the revision now matches
    // the original, but this fresh authenticated link cannot claim its work.
    {
        let mut links = pair.links.lock().unwrap();
        links.revoke(&route.from, pair.version).unwrap();
        pair.token = links.enroll(&route.from).unwrap();
    }
    pair.version = install_grant(&pair.links, route, grant);
    assert_ne!(pair.version.enrollment, original.enrollment);
    assert_eq!(pair.version.revision, original.revision);
    *pair.policy.lock().unwrap() = handoff_policy(route, grant.clone(), pair.version);
    expect_conflict(&pair).await;
    assert_one_queued_task(&engine, &db, task).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reopened_sender_reauthorizes_only_the_original_handoff_after_a_lost_reply() {
    use botd_server::links::outbox::Outbox;

    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let spool = tempfile::tempdir().unwrap();
    std::fs::set_permissions(spool.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let reopen = || Outbox::open(spool.path(), &pair.mac.authority).unwrap();
    let work = build_request();
    let command = pair.attempt().command;
    let (sender, receiver) = (pair.mac.endpoint(), pair.nas.endpoint());
    let (from, to) = (pair.mac.remote(), pair.nas.remote());
    let token = pair.token.expose();
    let transmit = async |queue: &mut Outbox, policy: &Policy, reply: bool| {
        let (client, server) = sockets().await;
        let (result, ()) = tokio::join!(
            queue.send(command, &sender, client, &to, token, policy),
            async {
                let incoming = receiver
                    .receive_handoff(
                        server,
                        &from,
                        Arc::clone(&pair.links),
                        Arc::clone(&pair.policy),
                    )
                    .await
                    .unwrap();
                let prepared = incoming.commit(&engine).await.unwrap();
                if reply {
                    prepared.send().await.unwrap();
                }
            }
        );
        result
    };

    let mut queue = reopen();
    queue
        .enqueue(&pair.outbound, &pair.attempt(), &work)
        .unwrap();
    assert!(transmit(&mut queue, &pair.outbound, false).await.is_err());
    let committed = db.session().scalar("SELECT task_id FROM peer_receipts");
    drop(queue);

    let mut queue = reopen();
    assert_eq!(queue.pending().unwrap(), [command]);
    assert_eq!(queue.confirmed(command).unwrap(), None);
    let mut fresh = pair.outbound.clone();
    fresh.generation = Uuid::now_v7();
    let attempt = Attempt {
        generation: fresh.generation,
        ..pair.attempt()
    };
    // No bytes may leave the sender before explicit reauthorization.
    let (client, server) = sockets().await;
    let denied = tokio::time::timeout(
        Duration::from_secs(5),
        queue.send(command, &sender, client, &to, token, &fresh),
    )
    .await
    .expect("a stale grant must fail before the TLS handshake");
    assert!(denied.is_err(), "{denied:?}");
    assert_eq!(server.peek(&mut [0]).await.unwrap(), 0);

    let mut changed = work.clone();
    changed.brief = "Different work".into();
    assert!(queue.reauthorize(&fresh, &attempt, &changed).is_err());
    assert_eq!(queue.pending().unwrap(), [command]);
    queue.reauthorize(&fresh, &attempt, &work).unwrap();
    let task = transmit(&mut queue, &fresh, true).await.unwrap();
    assert_eq!(task.to_string(), committed);
    assert_eq!(queue.pending().unwrap(), [] as [CommandId; 0]);
    assert_eq!(queue.confirmed(command).unwrap(), Some(task));
    drop(queue);

    let queue = reopen();
    assert_eq!(queue.pending().unwrap(), [] as [CommandId; 0]);
    assert_eq!(queue.confirmed(command).unwrap(), Some(task));
    assert_one_queued_task(&engine, &db, task).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_after_lost_handoff_reply_and_engine_restart_keeps_one_queued_task() {
    use botd_engine::{PeerError, testing::TestDatabase};

    let db = TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let work = build_request();
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let mut events = engine.subscribe();
    revoke_while_blocked(
        &db,
        pair.submit(&engine, pair.receive(&work).await),
        || pair.policy.try_lock().unwrap().generation = Uuid::now_v7(),
        Denial::ChangedPolicy,
    )
    .await;
    assert_eq!(
        db.session().scalar("SELECT count(*) FROM peer_receipts"),
        "0"
    );
    let first = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap();
    assert!(!first.duplicate);
    let batch = events.try_recv().unwrap();
    assert_eq!(batch.len(), 1);
    assert!(
        batch[0]
            .origin
            .as_ref()
            .is_some_and(botd_domain::Origin::carries_foreign_work)
    );
    assert!(matches!(
        &batch[0].event,
        botd_domain::Event::Bot {
            event: botd_domain::BotEvent::TaskSubmitted { .. },
            ..
        }
    ));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    drop(events);
    // The sender received no acceptance and retains only its original command.
    engine.shutdown().await;
    drop(engine);
    let pair = pair.reopen(&dir);

    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let mut replay_events = engine.subscribe();
    let retry = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.task, first.task);
    let mut changed = work.clone();
    changed.brief = "Different work".into();
    assert!(matches!(
        pair.submit(&engine, pair.receive(&changed).await).await,
        Err(PeerError::Conflict)
    ));
    let stale = pair.receive(&work).await;
    {
        let mut current = pair.policy.lock().unwrap();
        current.generation = Uuid::now_v7();
        current.bot.clear();
    }
    assert!(matches!(
        pair.submit(&engine, stale).await,
        Err(PeerError::Denied(Denial::ChangedPolicy))
    ));
    assert!(matches!(
        pair.submit(&engine, pair.receive(&work).await).await,
        Err(PeerError::Denied(Denial::BotAccess))
    ));
    {
        let mut current = pair.policy.lock().unwrap();
        current.generation = Uuid::now_v7();
        current.bot.push(pair.outbound.link[0].clone());
    }
    revoke_while_blocked(
        &db,
        pair.submit(&engine, pair.receive(&work).await),
        || {
            pair.links
                .try_lock()
                .unwrap()
                .revoke(&pair.mac.authority, pair.version)
                .unwrap();
        },
        Denial::UnboundRoute,
    )
    .await;
    assert!(matches!(
        replay_events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_one_queued_task(&engine, &db, first.task).await;
    engine.shutdown().await;
}

async fn assert_one_queued_task(
    engine: &botd_engine::Engine,
    db: &botd_engine::testing::TestDatabase,
    expected: TaskId,
) {
    use botd_domain::{BotStream, TaskPhase};

    let sql = db.session();
    tokio::time::timeout(Duration::from_secs(10), async {
        while sql.scalar("SELECT count(*) FROM pending_effects") != "0" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the receiver drained its local effects");
    let state = engine
        .read(|r| r.load::<BotStream>(BotId::from_u128(5)))
        .await
        .unwrap();
    let bot = state.bot().unwrap();
    assert_eq!(bot.tasks().len(), 1);
    let task = bot.task(expected).unwrap();
    assert_eq!(task.phase(), TaskPhase::Queued);
    assert!(task.peer_command().is_some() && task.workers().is_empty());
    assert_single_submission(&sql);
}

fn assert_single_submission(sql: &botd_engine::testing::Session) {
    assert_eq!(sql.scalar("SELECT count(*) FROM peer_receipts"), "1");
    assert_eq!(
        sql.scalar("SELECT count(*) FROM events WHERE type = 'task_submitted'"),
        "1"
    );
    assert_eq!(
        sql.scalar(
            "SELECT count(*) FROM events
             WHERE type IN ('inbox_queued', 'turn_queued', 'task_started', 'worker_started',
                            'task_finished', 'task_cancelled')",
        ),
        "0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_valid_link_cannot_override_the_receivers_bot_directory() {
    use botd_engine::{BotsConfig, PeerError, testing::TestDatabase};
    let db = TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let builder = builder_decl(root.path());
    let mut internal = builder.clone();
    internal.contact = botd_config::value::ContactMode::Internal;
    let mut other = builder.clone();
    other.id = BotId::from_u128(99);
    let mut alias = builder.clone();
    alias.name = botd_domain::BotName::new("alias").unwrap();

    for (declared, broken, max_hops, expected) in [
        (vec![builder.clone()], vec![], 0, Denial::HopLimit),
        (vec![], vec![builder.name.clone()], 1, Denial::BotAccess),
        (vec![internal], vec![], 1, Denial::BotAccess),
        (vec![builder.clone(), alias], vec![], 1, Denial::BotAccess),
        (vec![builder, other], vec![], 1, Denial::BotAccess),
    ] {
        let _ = engine
            .set_bots(BotsConfig {
                declared,
                broken,
                max_hops: Hops::new(max_hops),
                ..BotsConfig::default()
            })
            .await;
        let pending = pair.receive(&build_request()).await;
        assert_eq!(
            pair.submit(&engine, pending).await,
            Err(PeerError::Denied(expected))
        );
    }
    let sql = db.session();
    assert_eq!(sql.scalar("SELECT count(*) FROM peer_receipts"), "0");
    assert_eq!(
        sql.scalar("SELECT count(*) FROM events WHERE type = 'task_submitted'"),
        "0"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_waiter_during_a_write_cannot_strand_the_publication() {
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let mut events = engine.subscribe();
    let work = build_request();
    let pending = pair.receive(&work).await;
    let sql = db.session();
    sql.execute("BEGIN; LOCK TABLE botd_write_lock IN EXCLUSIVE MODE");
    tokio::select! {
        result = pair.submit(&engine, pending) => panic!("commit returned before unlock: {result:?}"),
        () = wait_for_writer(&sql) => {}
    }
    sql.execute("COMMIT");
    let batch = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(batch.len(), 1);
    let retry = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap();
    assert!(retry.duplicate);
    assert_one_queued_task(&engine, &db, retry.task).await;
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prepared_reply_expires_on_policy_directory_or_engine_change() {
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let work = build_request();

    let changed = pair
        .request(&work, async |incoming| {
            let reply = incoming.commit(&engine).await.unwrap();
            pair.policy.try_lock().unwrap().generation = Uuid::now_v7();
            assert!(reply.send().await.is_err());
        })
        .await;
    assert!(changed.is_err());

    // Even an identical replacement may have removed and restored access.
    let reloaded = pair
        .request(&work, async |incoming| {
            let reply = incoming.commit(&engine).await.unwrap();
            let failures = engine
                .set_bots(botd_engine::BotsConfig {
                    declared: vec![builder_decl(root.path())],
                    max_hops: Hops::new(1),
                    ..botd_engine::BotsConfig::default()
                })
                .await;
            assert!(failures.is_empty());
            assert!(reply.send().await.is_err());
        })
        .await;
    assert!(reloaded.is_err());

    let stopped = pair
        .request(&work, async |incoming| {
            let reply = incoming.commit(&engine).await.unwrap();
            engine.shutdown().await;
            assert!(reply.send().await.is_err());
        })
        .await;
    assert!(stopped.is_err());
    assert_eq!(
        db.session().scalar("SELECT count(*) FROM peer_receipts"),
        "1"
    );
}

#[test]
fn outbox_requires_private_exclusive_storage_and_valid_receipts() {
    use botd_server::links::outbox::Outbox;
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let spool = tempfile::tempdir().unwrap();
    let path = spool.path();
    let open = || Outbox::open(path, &pair.mac.authority);
    fs::set_permissions(path, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(open().is_err());
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut queue = open().unwrap();
    assert!(open().is_err());
    let work = build_request();
    let a = pair.attempt();
    queue.enqueue(&pair.outbound, &a, &work).unwrap();
    assert!(queue.enqueue(&pair.outbound, &a, &work).is_err());
    drop(queue);
    assert!(Outbox::open(path, &pair.nas.authority).is_err());
    let mut queue = open().unwrap();
    assert_eq!(
        queue.review(a.command).unwrap(),
        Some((a.route.clone(), a.scope, &work))
    );
    assert!(queue.reauthorize(&pair.outbound, &a, &work).is_err());
    let mut replaced = pair.outbound.clone();
    replaced.enrollment = Uuid::now_v7();
    replaced.generation = Uuid::now_v7();
    let replacement = Attempt {
        enrollment: replaced.enrollment,
        generation: replaced.generation,
        ..a
    };
    assert!(queue.reauthorize(&replaced, &replacement, &work).is_err());
    drop(queue);
    let file = path.join("outbox.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    state["entries"][0]["confirmed"] = serde_json::json!(Uuid::now_v7());
    fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(open().is_err());
}

#[test]
fn failed_outbox_replacement_blocks_stale_reads_and_dispatch_approval() {
    use botd_server::links::outbox::Outbox;
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let spool = tempfile::tempdir().unwrap();
    let path = spool.path();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut queue = Outbox::open(path, &pair.mac.authority).unwrap();
    let a = pair.attempt();
    let work = build_request();
    fs::create_dir(path.join("outbox.json")).unwrap();
    assert!(queue.enqueue(&pair.outbound, &a, &work).is_err());
    fs::rename(path.join("outbox.json"), path.join("obstruction")).unwrap();
    assert!(queue.pending().is_err());
    assert!(queue.review(a.command).is_err());
    assert!(queue.confirmed(a.command).is_err());
    assert!(queue.enqueue(&pair.outbound, &a, &work).is_err());
    drop(queue);
    let mut queue = Outbox::open(path, &pair.mac.authority).unwrap();
    queue.enqueue(&pair.outbound, &a, &work).unwrap();
    assert_eq!(queue.pending().unwrap(), [a.command]);
}

#[path = "support/outbox_crash.rs"]
mod outbox_crash;

async fn recorded_approval(running: &support::Running, task: TaskId) -> (CommandId, Timestamp) {
    use botd_protocol::{RequestBody, ResponseBody, ServerFrame};

    let frame = support::ask(running, RequestBody::ReadPeerDecision { task }).await;
    let ServerFrame::Response(response) = frame else {
        panic!("expected a recorded decision, got {frame:?}");
    };
    let ResponseBody::PeerDecisionStatus {
        task: recorded,
        review,
        approved,
        at,
    } = response.body
    else {
        panic!("expected peer decision status");
    };
    assert_eq!(recorded, task);
    assert!(approved);
    assert!(!review.as_uuid().is_nil());
    assert!(at.0 > 0);
    (review, at)
}

async fn check_concurrent_prompts(running: &support::Running, task: TaskId) {
    use botd_protocol::{RequestBody, ResponseBody, ServerFrame};

    // Closing another local connection without deciding must leave this task available.
    let request = async || {
        let frame = support::ask(running, RequestBody::ReviewPeerTask { task }).await;
        let ServerFrame::Response(response) = frame else {
            panic!("expected a concurrent review, got {frame:?}");
        };
        let ResponseBody::PeerTaskReview {
            task: reviewed,
            review,
            ..
        } = response.body
        else {
            panic!("expected a task review");
        };
        assert_eq!(reviewed, task);
        review
    };
    let (a, b, c, d) = tokio::join!(request(), request(), request(), request());
    assert_eq!(std::collections::HashSet::from([a, b, c, d]).len(), 4);
}

async fn approve_on_original_connection(
    running: &support::Running,
    task: TaskId,
    scope: &Scope,
    work: &Handoff,
) {
    use botd_protocol::{ErrorCode, RequestBody, ResponseBody, ServerFrame};
    use support::{error_code, recv, request, send};

    let mut owner = running.connect().await;
    send(
        &mut owner,
        &request(1, RequestBody::ReviewPeerTask { task }),
    )
    .await;
    let frame = recv(&mut owner).await;
    let ServerFrame::Response(response) = frame else {
        panic!("expected a peer review, got {frame:?}");
    };
    let ResponseBody::PeerTaskReview {
        task: reviewed,
        review,
        from,
        recipient,
        parent,
        title,
        brief,
    } = response.body
    else {
        panic!("expected the queued handoff");
    };
    assert_eq!(reviewed, task);
    assert!(!review.as_uuid().is_nil());
    assert_eq!(
        from,
        std::iter::once(&scope.person)
            .chain(&scope.bots)
            .map(|actor| actor.address.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(recipient, scope.recipient.address);
    assert_eq!(parent, work.parent);
    assert_eq!(title, work.title);
    assert_eq!(brief, work.brief);

    // Reading before the first decision reveals nothing and leaves this
    // connection's single-use review intact.
    send(
        &mut owner,
        &request(2, RequestBody::ReadPeerDecision { task }),
    )
    .await;
    let missing = recv(&mut owner).await;
    assert!(matches!(
        missing,
        ServerFrame::Error(error) if error.code == ErrorCode::Forbidden
            && error.message == "peer review unavailable"
    ));

    let approve = || RequestBody::DecidePeerTask {
        task,
        review,
        approve: true,
    };
    // Even a second local operator must not spend or invalidate this review.
    let stolen = support::ask(running, approve()).await;
    assert_eq!(error_code(&stolen), ErrorCode::Forbidden);
    send(&mut owner, &request(3, approve())).await;
    match recv(&mut owner).await {
        ServerFrame::Response(answer) => assert_eq!(
            answer.body,
            ResponseBody::PeerTaskDecision {
                task,
                approved: true
            }
        ),
        other => panic!("expected an approval, got {other:?}"),
    }
    assert_eq!(recorded_approval(running, task).await.0, review);
    send(&mut owner, &request(4, approve())).await;
    assert_eq!(error_code(&recv(&mut owner).await), ErrorCode::Forbidden);
}

fn run_peer_server(
    server: botd_server::Server,
    root: tempfile::TempDir,
    paths: botd_config::XdgPaths,
) -> support::Running {
    let live = server.live_keys();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    support::Running {
        _dir: root,
        db: None,
        paths,
        stop: Some(stop),
        task: Some(task),
        live,
    }
}

async fn assert_acknowledged_retry(
    desk: &botd_server::links::PeerReviews,
    pair: &LinkPair,
    work: &Handoff,
    accepted: TaskId,
) {
    assert_eq!(
        pair.request(work, async |incoming| {
            let admission = desk.admit(incoming).await.unwrap();
            assert_eq!(admission.staged, Err(botd_engine::PeerError::Conflict));
            admission.reply.send().await.unwrap();
        })
        .await
        .unwrap(),
        accepted
    );
}

async fn assert_refused_admission(
    desk: &botd_server::links::PeerReviews,
    pair: &LinkPair,
    reason: botd_engine::PeerError,
) {
    let result = pair
        .request(&build_request(), async |incoming| {
            assert_eq!(desk.admit(incoming).await.err(), Some(reason));
        })
        .await;
    assert!(result.is_err());
}

fn write_builder(paths: &botd_config::XdgPaths) {
    use std::fs;

    let bots = paths.path(botd_config::Location::Bots);
    fs::create_dir_all(&bots).unwrap();
    fs::write(
        bots.join("builder.toml"),
        format!(
            "id = '{}'\ninstructions = 'Run checks.'\n",
            BotId::from_u128(5)
        ),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn ingress_accepts_retries_and_stops_while_another_handshake_stalls() {
    use botd_protocol::{RequestBody, ResponseBody, ServerFrame};
    use botd_server::links::{Ingress, decisions::Decisions};
    use tokio::time::timeout;

    let db = botd_engine::testing::TestDatabase::new();
    let (root, paths, config) = support::setup(Some(&db), &["server.name=nas".into()]);
    write_builder(&paths);
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let journal = tempfile::tempdir().unwrap();
    std::fs::set_permissions(journal.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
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
        Arc::clone(&pair.links),
        Arc::clone(&pair.policy),
        desk,
    )
    .await
    .unwrap();
    let addr = ingress.local_addr().unwrap();
    assert!(addr.ip().is_loopback());
    let running = run_peer_server(server, root, paths);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let listener = tokio::spawn(ingress.run(stopped));

    // This first client sends no TLS bytes. The valid sender must still
    // finish before the stalled connection's handshake deadline.
    let stalled = TcpStream::connect(addr).await.unwrap();
    let sender = pair.mac.endpoint();
    let receiver = pair.nas.remote();
    let work = build_request();
    let attempt = pair.attempt();
    let deliver = async || {
        let socket = TcpStream::connect(addr).await.unwrap();
        sender
            .request_handoff(
                socket,
                &receiver,
                pair.token.expose(),
                &pair.outbound,
                &attempt,
                &work,
            )
            .await
    };
    let task = timeout(Duration::from_secs(5), deliver())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(deliver().await.unwrap(), task);
    let frame = support::ask(&running, RequestBody::ReviewPeerTask { task }).await;
    assert!(matches!(frame, ServerFrame::Response(response)
        if matches!(response.body, ResponseBody::PeerTaskReview { task: staged, .. } if staged == task)));

    pair.links
        .lock()
        .unwrap()
        .revoke(&pair.mac.authority, pair.version)
        .unwrap();
    assert!(deliver().await.is_err());
    assert_eq!(
        stalled.try_read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    stop.send(()).unwrap();
    timeout(Duration::from_secs(3), listener)
        .await
        .expect("shutdown must cancel the outstanding handshake")
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(1), stalled.peek(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert!(TcpStream::connect(addr).await.is_err());
    running.stop().await;
    let sql = db.session();
    assert_eq!(
        sql.scalar("SELECT task_id FROM peer_receipts"),
        task.to_string()
    );
    assert_single_submission(&sql);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_peer_approval_is_connection_bound_durable_and_does_not_execute() {
    use botd_engine::testing::TestDatabase;
    use botd_server::Server;
    use botd_server::links::decisions::Decisions;
    use std::fs;

    let db = TestDatabase::new();
    let sql = db.session();
    let (root, paths, config) = support::setup(Some(&db), &["server.name=nas".into()]);
    write_builder(&paths);
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let journal = tempfile::tempdir().unwrap();
    fs::set_permissions(journal.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let local = pair.nas.authority.clone();
    let decisions = || Decisions::open(journal.path(), &local).unwrap();
    let history = |issuer, key| Decisions::open_history(journal.path(), &config, issuer, key);
    assert!(history(local.issuer, local.key_fingerprint).is_err());
    let mut server = Server::start(&paths, &config, |ledger| {
        vec![support::fake_driver(ledger, None)]
    })
    .await
    .unwrap();
    let desk = server.peer_reviews(decisions()).unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let other = LinkPair::new(&other_dir);
    assert_refused_admission(&desk, &other, botd_engine::PeerError::Conflict).await;
    assert_eq!(sql.scalar("SELECT count(*) FROM peer_receipts"), "0");
    let work = build_request();
    let accepted = pair
        .request(&work, async |incoming| {
            let admission = desk.admit(incoming).await.unwrap();
            let task = admission.staged.unwrap();
            assert_eq!(
                task.to_string(),
                sql.scalar("SELECT task_id FROM peer_receipts")
            );
            admission.reply.send().await.unwrap();
        })
        .await
        .unwrap();

    let running = run_peer_server(server, root, paths);
    check_concurrent_prompts(&running, accepted).await;
    approve_on_original_connection(&running, accepted, pair.attempt().scope, &work).await;
    let recorded = recorded_approval(&running, accepted).await;
    assert_acknowledged_retry(&desk, &pair, &work, accepted).await;
    let support::Running {
        _dir: root,
        paths,
        stop,
        task,
        live,
        ..
    } = running;
    stop.unwrap().send(()).unwrap();
    task.unwrap().await.unwrap();
    drop(live);
    drop(desk);
    drop(pair);
    assert_eq!(decisions().decision(accepted).unwrap(), Some(true));

    // Reopen only the journal. No link or staged handoff is available.
    let mut server = Server::start(&paths, &config, |ledger| {
        vec![support::fake_driver(ledger, None)]
    })
    .await
    .unwrap();
    assert!(history(Uuid::now_v7(), local.key_fingerprint).is_err());
    assert!(history(local.issuer, [21; 32]).is_err());
    let reader = server
        .peer_reviews(history(local.issuer, local.key_fingerprint).unwrap())
        .unwrap();
    assert_refused_admission(&reader, &other, botd_engine::PeerError::Unavailable).await;
    let restarted = run_peer_server(server, root, paths);
    assert_eq!(recorded_approval(&restarted, accepted).await, recorded);
    restarted.stop().await;
    assert_single_submission(&sql);
}

async fn queue_review(
    pair: &LinkPair,
    engine: &botd_engine::Engine,
    work: &Handoff,
) -> botd_server::links::transport::Review {
    pair.receive(work)
        .await
        .review(engine, Arc::clone(&pair.links), Arc::clone(&pair.policy))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn matching_an_approval_requires_live_work_and_cannot_release_it() {
    use botd_domain::DeviceName;
    use botd_engine::{PeerError, testing::TestDatabase};
    use botd_server::links::decisions::Decisions;

    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let journal = tempfile::tempdir().unwrap();
    std::fs::set_permissions(journal.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let db = TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let work = build_request();
    let task = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap()
        .task;
    let decision = CommandId::from_u128(11);
    let owner = engine.identity().local_origin();
    let mut journal_writer = Decisions::open(journal.path(), &pair.nas.authority).unwrap();
    let staged = queue_review(&pair, &engine, &work).await;
    journal_writer
        .record(
            &staged,
            owner.author(),
            decision,
            true,
            std::time::Instant::now() + Duration::from_secs(60),
        )
        .unwrap();
    drop(journal_writer);
    drop(staged);
    engine.shutdown().await;
    drop(engine);

    let pair = pair.reopen(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let log = Decisions::open(journal.path(), &pair.nas.authority).unwrap();
    let check = async |by, id, nonce| {
        log.check_approval(
            &engine,
            &by,
            id,
            nonce,
            queue_review(&pair, &engine, &work).await,
        )
        .await
    };
    assert_eq!(check(owner.clone(), task, decision).await, Ok(()));
    assert_eq!(
        check(owner.clone(), task, CommandId::from_u128(12)).await,
        Err(PeerError::Conflict)
    );
    assert_eq!(
        check(owner.clone(), TaskId::from_u128(13), decision).await,
        Err(PeerError::Conflict)
    );
    let phone = engine
        .identity()
        .device_origin(DeviceName::new("phone").unwrap());
    assert_eq!(
        check(phone, task, decision).await,
        Err(PeerError::Denied(Denial::InvalidOrigin))
    );
    let stale = queue_review(&pair, &engine, &work).await;
    pair.policy.lock().unwrap().generation = Uuid::now_v7();
    assert!(matches!(
        log.check_approval(&engine, &owner, task, decision, stale)
            .await,
        Err(PeerError::Denied(_))
    ));
    assert_eq!(log.decision(task).unwrap(), Some(true));
    assert_one_queued_task(&engine, &db, task).await;
    engine.shutdown().await;
    drop(engine);
    drop(db);

    // Independent disposable queues can have the same issuer and command.
    // A valid live review of the other queue cannot inherit this approval.
    let mut changed = work.clone();
    changed.brief.push_str(" Also build the docs.");
    let mut moved = work;
    moved.parent = Some(TaskId::from_u128(21));
    for other in [changed, moved] {
        let db = TestDatabase::new();
        let root = tempfile::tempdir().unwrap();
        let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
        let accepted = pair
            .submit(&engine, pair.receive(&other).await)
            .await
            .unwrap();
        assert_eq!(accepted.task, task);
        let review = queue_review(&pair, &engine, &other).await;
        assert_eq!(
            log.check_approval(&engine, &owner, task, decision, review)
                .await,
            Err(PeerError::Conflict)
        );
        assert_one_queued_task(&engine, &db, task).await;
        engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denial_survives_reopen_and_cannot_be_replaced_or_disclose_the_prompt() {
    use botd_server::links::decisions::Decisions;
    use std::fs;
    let db = botd_engine::testing::TestDatabase::new();
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let engine = boot_receiver(root.path(), &db, &pair.nas.authority).await;
    let mut work = build_request();
    work.brief = "A private test prompt that must never appear in the journal".into();
    let task = pair
        .submit(&engine, pair.receive(&work).await)
        .await
        .unwrap()
        .task;
    let review = pair
        .receive(&work)
        .await
        .review(&engine, Arc::clone(&pair.links), Arc::clone(&pair.policy))
        .await
        .unwrap();
    let journal = tempfile::tempdir().unwrap();
    let path = journal.path();
    let open = || Decisions::open(path, &pair.nas.authority);
    fs::set_permissions(path, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(open().is_err());
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut decisions = open().unwrap();
    assert!(open().is_err());
    let owner = engine.identity().owner();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    assert!(
        decisions
            .record(
                &review,
                owner,
                CommandId::from_u128(8),
                true,
                std::time::Instant::now()
            )
            .is_err()
    );
    assert_eq!(decisions.decision(task).unwrap(), None);
    decisions
        .record(&review, owner, CommandId::from_u128(9), false, deadline)
        .unwrap();
    drop(decisions);
    assert!(Decisions::open(path, &pair.mac.authority).is_err());
    let mut decisions = open().unwrap();
    assert_eq!(decisions.decision(task).unwrap(), Some(false));
    assert!(
        decisions
            .record(&review, owner, CommandId::from_u128(10), true, deadline)
            .is_err()
    );
    assert_eq!(decisions.decision(task).unwrap(), Some(false));
    assert_eq!(
        decisions
            .check_approval(
                &engine,
                &engine.identity().local_origin(),
                task,
                CommandId::from_u128(9),
                review
            )
            .await,
        Err(botd_engine::PeerError::Conflict)
    );
    let body = fs::read_to_string(path.join("decisions.json")).unwrap();
    assert!(!body.contains(&work.brief));
    assert_one_queued_task(&engine, &db, task).await;
    engine.shutdown().await;
}

async fn guarded_receiver(
    db: &botd_engine::testing::TestDatabase,
    local: &Authority,
) -> (support::Running, botd_server::links::PeerReviews) {
    use botd_server::links::decisions::Decisions;

    let (root, paths, config) = support::setup(Some(db), &["server.name=nas".into()]);
    write_builder(&paths);
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut server = botd_server::Server::start(&paths, &config, |ledger| {
        vec![support::fake_driver(ledger, None)]
    })
    .await
    .unwrap();
    let desk = server
        .peer_reviews(Decisions::open(&journal, local).unwrap())
        .unwrap();
    (run_peer_server(server, root, paths), desk)
}

async fn guarded_bind(
    addr: std::net::SocketAddr,
    pair: &LinkPair,
    desk: &botd_server::links::PeerReviews,
) -> std::io::Result<botd_server::links::Ingress> {
    botd_server::links::Ingress::bind(
        addr,
        pair.nas.endpoint(),
        pair.mac.remote(),
        Arc::clone(&pair.links),
        Arc::clone(&pair.policy),
        desk.clone(),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn guarded_ingress_rejects_wildcards_and_a_different_receiver_with_the_same_name() {
    let db = botd_engine::testing::TestDatabase::new();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let (running, desk) = guarded_receiver(&db, &pair.nas.authority).await;
    for addr in ["0.0.0.0:0", "[::]:0"] {
        assert!(
            guarded_bind(addr.parse().unwrap(), &pair, &desk)
                .await
                .is_err()
        );
    }
    let other_dir = tempfile::tempdir().unwrap();
    let other = LinkPair::new(&other_dir);
    // The second link agrees on the daemon name and issuer but has a different key.
    assert_ne!(
        pair.nas.authority.key_fingerprint,
        other.nas.authority.key_fingerprint
    );
    assert!(
        guarded_bind(([127, 0, 0, 1], 0).into(), &other, &desk)
            .await
            .is_err()
    );
    drop(desk);
    running.stop().await;
}

async fn guarded_delayed_write(stop_while_waiting: bool) {
    use tokio::time::timeout;

    let db = botd_engine::testing::TestDatabase::new();
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    let (running, desk) = guarded_receiver(&db, &pair.nas.authority).await;
    let ingress = guarded_bind(([127, 0, 0, 1], 0).into(), &pair, &desk)
        .await
        .unwrap();
    let addr = ingress.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let listener = tokio::spawn(ingress.run(stopped));
    let sql = db.session();
    sql.execute("BEGIN; LOCK TABLE botd_write_lock IN EXCLUSIVE MODE");
    let socket = TcpStream::connect(addr).await.unwrap();
    let generation = pair.policy.lock().unwrap().generation;
    let sender = pair.mac.endpoint();
    let receiver = pair.nas.remote();
    let work = build_request();
    let attempt = pair.attempt();
    let deliver = sender.request_handoff(
        socket,
        &receiver,
        pair.token.expose(),
        &pair.outbound,
        &attempt,
        &work,
    );
    let retire = async {
        // The request has authenticated and is waiting inside the store.
        wait_for_writer(&sql).await;
        if stop_while_waiting {
            stop.send(()).unwrap();
            timeout(Duration::from_secs(3), async {
                while pair.policy.lock().unwrap().generation == generation {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("stop must retire the generation before draining the writer");
            sql.execute("COMMIT");
            None
        } else {
            pair.policy.lock().unwrap().generation = Uuid::now_v7();
            sql.execute("COMMIT");
            Some(stop)
        }
    };
    let (reply, stop) = tokio::join!(deliver, retire);
    assert!(reply.is_err());
    if let Some(stop) = stop {
        stop.send(()).unwrap();
    }
    timeout(Duration::from_secs(3), listener)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(desk);
    running.stop().await;
    assert_eq!(sql.scalar("SELECT count(*) FROM peer_receipts"), "0");
    assert_eq!(
        sql.scalar("SELECT count(*) FROM events WHERE type = 'task_submitted'"),
        "0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn guarded_live_handoff_cannot_commit_under_a_new_generation() {
    guarded_delayed_write(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn guarded_stop_retires_a_handoff_waiting_for_the_store() {
    guarded_delayed_write(true).await;
}

fn write_profile(dir: &tempfile::TempDir, pair: &LinkPair) {
    use std::fs::{DirBuilder, OpenOptions};
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};

    let write = |name: &str, bytes: &[u8]| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.path().join(name))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    let binding = |a: &Authority| {
        serde_json::json!({
            "issuer": a.issuer,
            "name": a.name,
            "key": a.key_fingerprint,
        })
    };
    let policy = pair.policy.lock().unwrap().clone();
    let profile = serde_json::json!({
        "version": 1,
        "listen": "127.0.0.1:0",
        "local": binding(&pair.nas.authority),
        "sender": binding(&pair.mac.authority),
        "enrollment": policy.enrollment,
        "revision": policy.revision,
        "max_hops": policy.max_hops.get(),
        "eligible": policy.eligible,
        "bot": policy.bot,
    });
    write("receiver.json", &serde_json::to_vec(&profile).unwrap());
    write("receiver.der", pair.nas.cert.as_ref());
    write("receiver.pk8", pair.nas.key.secret_der());
    write("sender.der", pair.mac.cert.as_ref());
    DirBuilder::new()
        .mode(0o700)
        .create(dir.path().join("decisions"))
        .unwrap();
}

#[test]
fn receiver_profile_requires_private_files_current_grants_and_matching_identity() {
    use botd_server::links::profile::ReceiverProfile;
    use std::fs;

    let (_root, paths, config) = support::setup(None, &["server.name=nas".into()]);
    write_builder(&paths);
    let dir = tempfile::tempdir().unwrap();
    let pair = LinkPair::new(&dir);
    write_profile(&dir, &pair);
    drop(pair.links);
    let open = || ReceiverProfile::open(dir.path(), &config);
    drop(open().unwrap());

    let path = dir.path().join("receiver.json");
    let bytes = fs::read(&path).unwrap();
    let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let stale = pair.version.revision.get() - 1;
    assert_ne!(stale, 0);
    for (field, value) in [
        ("listen", serde_json::json!("0.0.0.0:0")),
        ("revision", serde_json::json!(stale)),
        ("unexpected", serde_json::json!(true)),
    ] {
        let mut changed = original.clone();
        changed[field] = value;
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(open().is_err(), "accepted invalid {field}");
    }
    let mut wrong_pin = original;
    wrong_pin["local"]["key"][0] = serde_json::json!(pair.nas.authority.key_fingerprint[0] ^ 1);
    fs::write(&path, serde_json::to_vec(&wrong_pin).unwrap()).unwrap();
    assert!(open().is_err(), "accepted the wrong local key fingerprint");
    fs::write(&path, &bytes).unwrap();
    drop(open().unwrap());

    // Keep both pinned certificates intact and substitute a valid but unrelated key.
    let key = dir.path().join("receiver.pk8");
    fs::write(&key, pair.mac.key.secret_der()).unwrap();
    assert!(open().is_err(), "accepted a mismatched private key");
    fs::write(&key, pair.nas.key.secret_der()).unwrap();
    drop(open().unwrap());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(open().is_err(), "accepted a group-readable private key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    drop(open().unwrap());
}

#[path = "peer_tls/worker.rs"]
mod worker;
