//! Local operator authority and contention on the peer outbox.
use std::process::Command;

#[test]
fn agent_is_refused_before_profile_access() {
    let dir = tempfile::tempdir().unwrap();
    let receiver_key = "ab".repeat(32);
    let sender_key = "cd".repeat(32);
    for args in [
        &[
            "peer-admin",
            "init",
            ".",
            "--name",
            "example",
            "--role",
            "sender",
        ][..],
        &["peer-send", ".", "00000000-0000-0000-0000-000000000001"],
        &[
            "peer-revoke",
            "--receiver-name",
            "nas",
            "--receiver-issuer",
            "00000000-0000-0000-0000-000000000001",
            "--receiver-key",
            &receiver_key,
            "--sender-name",
            "mac",
            "--sender-issuer",
            "00000000-0000-0000-0000-000000000002",
            "--sender-key",
            &sender_key,
            "--enrollment",
            "00000000-0000-0000-0000-000000000003",
            "--revision",
            "7",
        ],
        &["serve", "--peer-receiver", "."],
        &["serve", "--peer-sender", "."],
        &[
            "peer-dispatch",
            "00000000-0000-0000-0000-000000000001",
            "00000000-0000-0000-0000-000000000002",
        ],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_botd"))
            .current_dir(dir.path())
            .arg(args[0])
            .args(&args[1..])
            .env("HOME", dir.path())
            .env(botd_engine::AGENT_MARKER, "1")
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("outside an agent process")
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[path = "support/held.rs"]
mod held;
mod support;

#[test]
fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

fn sender_profile(home: &support::Home, endpoint: std::net::SocketAddr) -> std::path::PathBuf {
    use botd_client::domain::Identity;
    use botd_server::links::enrollment::{Role, initialize};
    use serde_json::{Value, json};
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use uuid::Uuid;

    home.write_config("[server]\nname='mac'");
    let chief = Uuid::now_v7();
    let bots = home.path().join("config/botd/bots");
    fs::create_dir_all(&bots).unwrap();
    fs::write(
        bots.join("chief.toml"),
        format!("id = '{chief}'\ninstructions = 'Check builds.'\n"),
    )
    .unwrap();

    let sender = home.path().join("sender");
    let receiver = home.path().join("receiver");
    for path in [&sender, &receiver] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let from = initialize(&sender, "mac".parse().unwrap(), Role::Sender).unwrap();
    let to = initialize(&receiver, "nas".parse().unwrap(), Role::Receiver).unwrap();
    let owner = ["USER", "LOGNAME"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let local = Identity::new(from.name, &owner);
    let person = json!({
        "principal": {"issuer": from.issuer, "subject": {"Person": Uuid::now_v7()}},
        "address": local.owner()
    });
    let origin = json!({
        "principal": {"issuer": from.issuer, "subject": {"Bot": chief}},
        "address": "chief@mac"
    });
    let target = json!({
        "principal": {"issuer": to.issuer, "subject": {"Bot": Uuid::now_v7()}},
        "address": "builder@nas"
    });
    let grant = json!({
        "scope": {"person": person, "bots": [origin], "recipient": target, "action": "HandOff"},
        "expires": i64::MAX
    });
    let binding = |dir: &std::path::Path| {
        serde_json::from_slice::<Value>(&fs::read(dir.join("identity.json")).unwrap()).unwrap()
    };
    let profile = json!({
        "version": 1, "local": binding(&sender), "receiver": binding(&receiver),
        "connect": endpoint, "enrollment": Uuid::now_v7(), "revision": 1,
        "eligible": [person, origin, target], "link": grant, "bot": grant
    });
    let work = json!({"title": "Check build", "brief": "Report results."});
    for (name, data) in [
        ("sender.json", profile.to_string().into_bytes()),
        ("work.json", work.to_string().into_bytes()),
        (
            "receiver.der",
            fs::read(receiver.join("receiver.der")).unwrap(),
        ),
        ("transfer.token", vec![1; 32]),
    ] {
        let path = sender.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    sender
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_connection_can_review_when_an_in_flight_send_releases_the_outbox() {
    use botd_client::domain::CommandId;
    use botd_client::{Client, ConnectOptions, PeerSend, Route};
    use botd_config::Location;
    use std::time::Duration;
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    use uuid::Uuid;

    let home = support::Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sender = sender_profile(&home, listener.local_addr().unwrap());
    let served = held::serve_with(&home, |server, config| {
        server.peer_sender(&sender, config).unwrap();
    })
    .await;
    let parent = held::run(&home, &["--bot", "chief", "Check this build."]);
    let connect = || {
        Client::connect(ConnectOptions {
            routes: vec![Route::Socket(home.paths().path(Location::Socket))],
            autostart: None,
            name: "test".into(),
        })
    };
    let first = connect().await.unwrap();
    let second = connect().await.unwrap();
    let a = CommandId::from_uuid(Uuid::now_v7());
    let b = CommandId::from_uuid(Uuid::now_v7());
    let PeerSend::Review(review) = first.review_peer_send(parent, a).await.unwrap() else {
        panic!("unexpected confirmation")
    };
    let sending = review.send();
    tokio::pin!(sending);
    let (socket, _) = tokio::select! {
        result = &mut sending => panic!("delivery ended before the listener accepted: {result:?}"),
        incoming = timeout(held::PATIENCE, listener.accept()) => incoming.unwrap().unwrap()
    };
    // Keep the first handshake pending while a second connection requests a review.
    let waiting = second.review_peer_send(parent, b);
    tokio::pin!(waiting);
    assert!(
        timeout(Duration::from_millis(200), &mut waiting)
            .await
            .is_err()
    );
    drop(socket);
    assert!(timeout(held::PATIENCE, sending).await.unwrap().is_err());
    let PeerSend::Review(fresh) = timeout(held::PATIENCE, waiting).await.unwrap().unwrap() else {
        panic!("wrong receipt")
    };
    assert!(fresh.summary().contains(&b.to_string()));
    assert!(!fresh.summary().contains(&a.to_string()));
    held::stop(served).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_pins_the_reviewed_receiver_before_connecting_and_refuses_a_changed_retry() {
    use botd_client::domain::CommandId;
    use botd_client::{Client, ConnectOptions, PeerSend, Route};
    use botd_config::Location;
    use serde_json::{Value, json};
    use std::fs;
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    use uuid::Uuid;

    let home = support::Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sender = sender_profile(&home, listener.local_addr().unwrap());
    let path = sender.join("sender.json");
    let plain: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut grants = plain["link"].clone();
    grants["scope"]["action"] = json!("AcceptResult");
    let receiver = Uuid::now_v7();
    let mut profile = plain.clone();
    profile["version"] = json!(2);
    profile["result"] = json!({
        "enrollment": receiver, "revision": 7, "link": grants, "bot": grants
    });
    let write = |value: &Value| fs::write(&path, value.to_string()).unwrap();
    write(&profile);
    let served = held::serve_with(&home, |server, config| {
        server.peer_sender(&sender, config).unwrap();
    })
    .await;
    let parent = held::run(&home, &["--bot", "chief", "Check this build."]);
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
        autostart: None,
        name: "test".into(),
    })
    .await
    .unwrap();
    let command = CommandId::from_uuid(Uuid::now_v7());
    let review = async || {
        let PeerSend::Review(review) = client.review_peer_send(parent, command).await.unwrap()
        else {
            panic!("unexpected receipt")
        };
        assert!(review.summary().contains(&format!(
            "AcceptResult: receiver enrollment {receiver} revision 7"
        )));
        review
    };
    let mut wrong_version = profile.clone();
    wrong_version["version"] = json!(1);
    let mut missing = plain.clone();
    missing["version"] = json!(2);
    let mut wrong_route = profile.clone();
    wrong_route["result"]["bot"]["scope"]["bots"] = json!([]);
    for invalid in [wrong_version, missing, wrong_route] {
        write(&invalid);
        assert!(client.review_peer_send(parent, command).await.is_err());
    }
    write(&profile);
    let stale = review().await;
    let mut changed = profile.clone();
    changed["result"]["revision"] = json!(8);
    write(&changed);
    assert!(stale.send().await.is_err());
    let journal = sender.join("outbox/outbox.json");
    assert!(!journal.exists());
    for field in ["link", "bot"] {
        let mut expired = profile.clone();
        expired["result"][field]["expires"] = json!(1);
        write(&expired);
        assert!(client.review_peer_send(parent, command).await.is_err());
    }
    write(&profile);
    let sending = review().await.send();
    tokio::pin!(sending);
    let (socket, _) = tokio::select! {
        result = &mut sending => panic!("delivery ended before connection: {result:?}"),
        incoming = timeout(held::PATIENCE, listener.accept()) => incoming.unwrap().unwrap()
    };
    let bytes = fs::read(&journal).unwrap();
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        saved["entries"][0]["return_path"],
        json!({
            "enrollment": receiver, "revision": 7, "reservation": null
        })
    );
    drop(socket);
    assert!(timeout(held::PATIENCE, sending).await.unwrap().is_err());
    let mut local_change = profile.clone();
    local_change["revision"] = json!(2);
    let mut rebound = profile.clone();
    rebound["result"]["enrollment"] = json!(Uuid::now_v7());
    for refused in [&changed, &plain, &local_change, &rebound] {
        write(refused);
        assert!(client.review_peer_send(parent, command).await.is_err());
    }
    write(&profile);
    assert!(review().await.summary().contains("Reauthorize"));
    assert_eq!(bytes, fs::read(&journal).unwrap());
    held::stop(served).await;
}
