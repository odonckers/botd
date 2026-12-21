//! Run through docker/test-routing.sh. Pairing codes arrive on stdin.
use botd_client::domain::{BotId, ThreadId};
use botd_client::protocol::{PairingCode, Role, pairing::Fingerprint};
use botd_client::{Client, ConnectError, ConnectOptions, Route, TcpRoute, pair};

fn options(route: TcpRoute) -> ConnectOptions {
    ConnectOptions {
        routes: vec![Route::Tcp(route)],
        autostart: None,
        name: "docker-routing".into(),
    }
}

async fn open_chief(name: &str, address: String, code: PairingCode) -> (TcpRoute, BotId, ThreadId) {
    let socket: std::net::SocketAddr = address.parse().unwrap();
    assert!(socket.ip().is_loopback());
    let pin = Fingerprint::parse(&code.fingerprint).expect("missing pin");
    let paired = pair(
        &address,
        &code.code,
        Some(pin),
        Some("lab"),
        "docker-routing",
    )
    .await
    .unwrap_or_else(|_| panic!("pairing failed for {name}"));
    assert_eq!(paired.server, name);
    let route = TcpRoute {
        address,
        fingerprint: paired.credential.fingerprint,
        token: paired.credential.token,
    };
    let client = Client::connect(options(route.clone()))
        .await
        .unwrap_or_else(|_| panic!("pinned reconnect failed for {name}"));
    assert_eq!(client.role(), Role::Observer);
    assert_eq!(client.describe_server().await.unwrap().name, name);
    let mut shell = client.subscribe_shell();
    shell.reached(None).await.unwrap();

    let (id, thread) = {
        let view = shell.view();
        let bots = &view.mirror.as_ref().unwrap().shell.bots;
        let bot = bots
            .iter()
            .find(|bot| bot.name == "chief")
            .expect("missing chief");
        (
            bot.id,
            bot.standing_thread.expect("missing standing thread"),
        )
    };
    let mut opened = client.subscribe_thread(thread);
    opened.reached(None).await.unwrap();
    let snapshot = opened.view();
    let stream = &snapshot.mirror.as_ref().unwrap().stream;
    assert_eq!(stream.thread().expect("empty thread").id(), thread);
    println!("Opened chief@{name} on {}", route.address);
    (route, id, thread)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut codes =
        serde_json::Deserializer::from_reader(std::io::stdin()).into_iter::<PairingCode>();
    let mut addresses = std::env::args().skip(1);
    let mut open = |name| {
        let address = addresses.next().expect("missing loopback endpoint");
        let code = codes
            .next()
            .expect("missing pairing code")
            .expect("invalid pairing JSON");
        open_chief(name, address, code)
    };
    let (mut nas, nas_bot, nas_thread) = open("lab-nas").await;
    let (local, local_bot, local_thread) = open("lab-local").await;
    assert_ne!(nas_bot, local_bot);
    assert_ne!(nas_thread, local_thread);
    nas.address = local.address;
    assert!(matches!(
        Client::connect(options(nas)).await,
        Err(ConnectError::CertificateChanged(_))
    ));
    println!("Rejected the other daemon with the original pin");
}
