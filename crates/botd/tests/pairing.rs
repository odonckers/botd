//! `bot pair`, `bot host add`, `bot devices` and `bot --host` over TCP:
//! one home runs a server that listens on loopback, another pairs with it
//! and connects to it with the token and the pinned certificate.

use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Output};

use botd_config::{Location, Sources};
use botd_server::Server;
use support::Home;
use tokio::sync::oneshot;

mod support;

impl Home {
    fn bot(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bot"))
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path())
            .output()
            .expect("run bot")
    }
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn ok(output: &Output) -> String {
    let (out, err) = text(output);
    assert!(output.status.success(), "{out}\n{err}");
    out
}

type Served = (oneshot::Sender<()>, tokio::task::JoinHandle<()>);

/// A server in this process, with no harness, listening where the home's
/// config says.
async fn serve(home: &Home) -> Served {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
        key_names: None,
    })
    .unwrap()
    .config;
    let server = Server::start(&paths, &config, |_| Vec::new())
        .await
        .unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

async fn stop(served: Served) {
    let _ = served.0.send(());
    served.1.await.unwrap();
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `bot pair --json` on the server's home: the pairing URI.
fn pairing_uri(server: &Home) -> String {
    let out = ok(&server.bot(&["pair", "--json"]));
    let code: serde_json::Value = serde_json::from_str(&out).unwrap();
    code["uri"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_pairs_with_a_daemon_and_reaches_it_over_tcp_until_revoked() {
    let server = Home::new();
    let port = free_port();
    server.write_config(&format!("[server]\nlisten = [\"127.0.0.1:{port}\"]\n"));
    let running = serve(&server).await;
    let client = Home::new();

    let uri = pairing_uri(&server);
    assert!(
        uri.starts_with(&format!("botd-pair://127.0.0.1:{port}?code=")),
        "{uri}"
    );
    let added = ok(&client.bot(&["host", "add", "nas", &uri, "--device", "laptop"]));
    assert!(added.contains("`laptop`"), "{added}");

    // The token and the pin are in an owner-only file, not in config.toml,
    // which has the route.
    let credentials = client.paths().path(Location::ClientCredentials);
    let mode = std::fs::metadata(&credentials)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let config = std::fs::read_to_string(client.paths().path(Location::ConfigFile)).unwrap();
    assert!(config.contains(&format!("127.0.0.1:{port}")), "{config}");
    assert!(!config.contains("bdt_"), "{config}");

    // A pairing URI works once.
    let again = client.bot(&["host", "add", "nas2", &uri]);
    assert!(!again.status.success());
    assert!(text(&again).1.contains("pairing"), "{:?}", text(&again));

    let listed = ok(&client.bot(&["--host", "nas", "devices", "--json"]));
    let devices: serde_json::Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(devices[0]["device"], "laptop");
    assert_eq!(devices[0]["role"], "operator");
    assert_eq!(devices[0]["connections"], 1);

    ok(&server.bot(&["devices", "revoke", "laptop"]));
    let refused = client.bot(&["--host", "nas", "devices"]);
    assert!(!refused.status.success());
    let (_, err) = text(&refused);
    assert!(err.contains("Pair again"), "{err}");
    stop(running).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_refuses_a_server_whose_certificate_changed() {
    let server = Home::new();
    let port = free_port();
    server.write_config(&format!("[server]\nlisten = [\"127.0.0.1:{port}\"]\n"));
    let running = serve(&server).await;
    let client = Home::new();
    ok(&client.bot(&["host", "add", "nas", &pairing_uri(&server)]));
    ok(&client.bot(&["--host", "nas", "devices"]));
    stop(running).await;

    // A new key and certificate, as an impostor on the same address would
    // present.
    let tls = server.paths().path(Location::ServerTls);
    std::fs::remove_file(tls.join("key.pem")).unwrap();
    std::fs::remove_file(tls.join("cert.pem")).unwrap();
    let running = serve(&server).await;
    let refused = client.bot(&["--host", "nas", "devices"]);
    assert!(!refused.status.success());
    let (_, err) = text(&refused);
    assert!(err.contains("certificate changed"), "{err}");
    stop(running).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pairing_uri_whose_fingerprint_is_not_the_servers_pairs_nothing() {
    let server = Home::new();
    let port = free_port();
    server.write_config(&format!("[server]\nlisten = [\"127.0.0.1:{port}\"]\n"));
    let running = serve(&server).await;
    let client = Home::new();
    let uri = pairing_uri(&server);
    let (head, _) = uri.split_once("&fp=").unwrap();
    let forged = format!("{head}&fp={}", "ab".repeat(32));
    let refused = client.bot(&["host", "add", "nas", &forged]);
    assert!(!refused.status.success());
    let (_, err) = text(&refused);
    assert!(err.contains("nothing was sent"), "{err}");
    // The code was never presented, so it still pairs.
    ok(&client.bot(&["host", "add", "nas", &uri]));
    stop(running).await;
}

#[test]
fn host_add_with_ssh_adds_a_bridge_route_after_the_ones_there() {
    let client = Home::new();
    client.write_config("[hosts.nas]\nroutes = [{ kind = \"tcp\", address = \"nas:7443\" }]\n");
    ok(&client.bot(&["host", "add", "nas", "--ssh", "nas.lan"]));
    ok(&client.bot(&["host", "add", "nas", "--ssh", "nas.lan"]));
    let config = std::fs::read_to_string(client.paths().path(Location::ConfigFile)).unwrap();
    assert_eq!(config.matches("nas.lan").count(), 1, "{config}");
    let tcp = config.find("nas:7443").unwrap();
    let bridge = config
        .find(r#"["ssh", "nas.lan", "bot", "bridge"]"#)
        .unwrap();
    assert!(tcp < bridge, "{config}");
    let neither = client.bot(&["host", "add", "nas"]);
    assert!(!neither.status.success());
}
