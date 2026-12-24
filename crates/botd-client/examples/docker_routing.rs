//! Run through docker/test-routing.sh. Pairing codes arrive only on stdin.
use botd_client::domain::{BotId, ThreadId};
use botd_client::protocol::{PairingCode, Role, pairing::Fingerprint};
use botd_client::{Client, ConnectError, ConnectOptions, Route, TcpRoute, pair};
use std::io::Write;

fn options(route: TcpRoute) -> ConnectOptions {
    ConnectOptions {
        routes: vec![Route::Tcp(route)],
        autostart: None,
        name: "docker-routing".into(),
    }
}

fn loopback(address: String) -> String {
    let socket: std::net::SocketAddr = address.parse().unwrap();
    assert!(socket.ip().is_loopback());
    assert_eq!(socket.to_string(), address);
    address
}

async fn enroll(name: &str, address: String, code: PairingCode) -> TcpRoute {
    let address = loopback(address);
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
    assert!(
        paired.credential.fingerprint == pin,
        "unexpected pairing pin"
    );
    TcpRoute {
        address,
        fingerprint: pin,
        token: paired.credential.token,
    }
}

async fn open_chief(name: &str, route: &TcpRoute) -> (BotId, ThreadId) {
    let client = Client::connect(options(route.clone()))
        .await
        .unwrap_or_else(|_| panic!("pinned reconnect failed for {name}"));
    assert_eq!(client.role(), Role::Observer);
    assert_eq!(client.describe_server().await.unwrap().name, name);
    let address = format!("chief@{name}");
    let contact = client
        .add_contact(address.parse().unwrap())
        .await
        .expect("resolve exact chief address");
    assert_eq!(contact.address.to_string(), address);
    assert!(
        contact.key.fingerprint == route.fingerprint,
        "unexpected contact pin"
    );
    let mut opened = client.subscribe_contact(&contact).await.unwrap();
    opened.reached(None).await.unwrap();
    let snapshot = opened.view();
    let stream = &snapshot.mirror.as_ref().unwrap().stream;
    let thread = stream.thread().expect("empty thread").id();
    println!("Opened {address} on {}", route.address);
    (contact.key.bot, thread)
}

async fn reject_other(original: &TcpRoute, other: &TcpRoute) {
    let mut wrong = original.clone();
    wrong.address.clone_from(&other.address);
    assert!(matches!(
        Client::connect(options(wrong)).await,
        Err(ConnectError::CertificateChanged(_))
    ));
    println!("Rejected the other daemon with the original pin");
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut addresses = std::env::args().skip(1);
    let mut codes =
        serde_json::Deserializer::from_reader(std::io::stdin()).into_iter::<PairingCode>();
    let mut connect = |name| {
        let address = addresses.next().expect("missing loopback endpoint");
        let code = codes
            .next()
            .and_then(Result::ok)
            .expect("missing pairing code");
        enroll(name, address, code)
    };
    let mut nas = connect("lab-nas").await;
    let mut local = connect("lab-local").await;
    let first = open_chief("lab-nas", &nas).await;
    let second = open_chief("lab-local", &local).await;
    assert_ne!(first.0, second.0);
    assert_ne!(first.1, second.1);
    reject_other(&nas, &local).await;

    // Only the published ports can change. Keep the original tokens and pins
    // in this process while Compose replaces both stacks.
    println!("Ready for container replacement");
    std::io::stdout().flush().unwrap();
    let mut endpoints =
        serde_json::Deserializer::from_reader(std::io::stdin()).into_iter::<String>();
    for route in [&mut nas, &mut local] {
        route.address = loopback(
            endpoints
                .next()
                .and_then(Result::ok)
                .expect("missing replacement endpoint"),
        );
    }
    assert_eq!(open_chief("lab-nas", &nas).await, first);
    assert_eq!(open_chief("lab-local", &local).await, second);
    reject_other(&local, &nas).await;
    println!("Both pairings, bot identities and standing threads survived container replacement");
}
