//! Scoped access through the HTTP server on a real Unix socket.
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_memory_server::body::{EditBody, ImportBody, RememberBody};
use botd_memory_server::curation::{Exported, Imported, ListQuery, Page};
use botd_memory_server::memory::{Memory, Mind};
use botd_memory_server::priming::{Layers, PrimeRequest};
use botd_memory_server::{ApiError, Call, Server, ServerInfo, Socket, serve};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REMEMBER: &str = r#"{"kind":"fact","content":"private note"}"#;

fn grant(agent: &str, token: &str, calls: &[&str]) -> Value {
    json!({
        "agent": agent, "token_sha256": format!("{:x}", Sha256::digest(token.as_bytes())),
        "expires": i64::MAX, "calls": calls
    })
}

fn policy(calls: &[&str]) -> Value {
    json!({"version":1,"grants":[grant("chief", TOKEN, calls), grant("other", OTHER, &["list"])]})
}

fn replace(path: &Path, bytes: &[u8]) {
    let temp = path.with_extension("next");
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .unwrap()
        .write_all(bytes)
        .unwrap();
    fs::rename(temp, path).unwrap();
}

#[test]
fn invalid_or_shared_policy_never_binds_an_unrestricted_socket() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("policy.json");
    let socket = root.path().join("memory.sock");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _entered = rt.enter();
    let reject = || {
        assert!(Socket::bind_scoped(&socket, &path).is_err());
        assert!(!socket.exists());
    };
    reject();
    for raw in [
        "",
        "{",
        "[1,[]]",
        r#"{"version":1,"version":1,"grants":[]}"#,
    ] {
        replace(&path, raw.as_bytes());
        reject();
    }
    let valid = policy(&["list"]);
    let positional = json!({
        "version": 1,
        "grants": [["chief", valid["grants"][0]["token_sha256"], i64::MAX, ["list"]]]
    });
    replace(&path, positional.to_string().as_bytes());
    reject();
    for (key, value) in [
        ("agent", json!("person")),
        ("agent", json!("other")),
        ("token_sha256", valid["grants"][1]["token_sha256"].clone()),
        ("token_sha256", json!("A".repeat(64))),
        ("token_sha256", json!("abc")),
        ("calls", json!(["list", "list"])),
        ("calls", json!(["prime"])),
        ("extra", json!(true)),
        ("expires", Value::Null),
    ] {
        let mut bad = valid.clone();
        bad["grants"][0][key] = value;
        replace(&path, bad.to_string().as_bytes());
        reject();
    }
    replace(&path, valid.to_string().as_bytes());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    reject();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let copy = path.with_extension("copy");
    fs::hard_link(&path, &copy).unwrap();
    reject();
    fs::remove_file(&path).unwrap();
    symlink(&copy, &path).unwrap();
    reject();
    replace(&path, valid.to_string().as_bytes());
    drop(Socket::bind_scoped(&socket, &path).unwrap());
}

// Record which method and mind the service actually reached. Return a
// distinct store response so a refusal cannot masquerade as a successful call.
type Calls = Vec<(&'static str, String)>;

#[derive(Default, Clone)]
struct Store(Arc<Mutex<Calls>>);

impl Store {
    fn called<T>(&self, operation: &'static str, mind: &Mind) -> Result<T, ApiError> {
        self.0
            .lock()
            .unwrap()
            .push((operation, mind.as_str().to_owned()));
        Err(ApiError::not_found())
    }
}

impl Server for Store {
    const CALLS: &'static [Call] = &Call::ALL;
    fn prime(&self, mind: &Mind, _: &PrimeRequest) -> Result<Layers, ApiError> {
        self.called("prime_with_person", mind)
    }
    fn remember(&self, mind: &Mind, _: RememberBody) -> Result<Uuid, ApiError> {
        self.called("remember", mind)
    }
    fn list(&self, mind: &Mind, _: &ListQuery) -> Result<Page, ApiError> {
        self.called("list", mind)
    }
    fn read(&self, mind: &Mind, _: Uuid) -> Result<Memory, ApiError> {
        self.called("read", mind)
    }
    fn edit(&self, mind: &Mind, _: Uuid, _: EditBody) -> Result<Memory, ApiError> {
        self.called("edit", mind)
    }
    fn forget(&self, mind: &Mind, _: Uuid) -> Result<(), ApiError> {
        self.called("forget", mind)
    }
    fn pin(&self, mind: &Mind, _: Uuid, _: bool) -> Result<Memory, ApiError> {
        self.called("pin", mind)
    }
    fn export(&self, mind: &Mind) -> Result<Exported, ApiError> {
        self.called("export", mind)
    }
    fn import(&self, mind: &Mind, _: ImportBody) -> Result<Imported, ApiError> {
        self.called("import", mind)
    }
}

struct Client {
    stream: BufReader<UnixStream>,
    store: Store,
    path: PathBuf,
    _runtime: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

fn headers(agent: &str, token: &str) -> String {
    format!("Memory-Agent: {agent}\r\nAuthorization: Bearer {token}\r\n")
}

impl Client {
    fn start(calls: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("policy.json");
        replace(&path, policy(calls).to_string().as_bytes());
        let socket = root.path().join("memory.sock");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let bound = {
            let _entered = runtime.enter();
            Socket::bind_scoped(&socket, &path).unwrap()
        };
        let store = Store::default();
        let info = ServerInfo {
            name: "scoped",
            version: "1",
            policy_version: "1",
        };
        runtime.spawn(serve(store.clone(), info, bound, std::future::pending()));
        let stream = UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        Self {
            stream: BufReader::new(stream),
            store,
            path,
            _runtime: runtime,
            _root: root,
        }
    }

    fn reply(&mut self, status: u16) -> String {
        let mut line = String::new();
        self.stream.read_line(&mut line).unwrap();
        assert!(line.starts_with(&format!("HTTP/1.1 {status} ")), "{line}");
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(self.stream.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        if status == 100 {
            return String::new();
        }
        let mut body = vec![0; length.unwrap()];
        self.stream.read_exact(&mut body).unwrap();
        String::from_utf8(body).unwrap()
    }

    fn call(
        &mut self,
        method: &str,
        url: &str,
        credentials: &str,
        body: &str,
        status: u16,
    ) -> String {
        write!(self.stream.get_mut(),
            "{method} {url} HTTP/1.1\r\nHost: localhost\r\n{credentials}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.reply(status)
    }
}

#[test]
fn each_data_route_requires_its_own_grant_on_a_persistent_connection() {
    let mut client = Client::start(&["list"]);
    let auth = headers("chief", TOKEN);
    let item = format!("/v1/memories/{}", Uuid::now_v7());
    let pin = format!("{item}/pin");
    for (op, method, url, body) in [
        ("list", "GET", "/v1/memories", ""),
        ("read", "GET", item.as_str(), ""),
        ("edit", "PATCH", item.as_str(), r#"{"content":"changed"}"#),
        ("forget", "DELETE", item.as_str(), ""),
        ("pin", "PUT", pin.as_str(), ""),
        ("pin", "DELETE", pin.as_str(), ""),
        ("export", "GET", "/v1/export", ""),
        ("import", "POST", "/v1/import", r#"{"files":[]}"#),
        ("remember", "POST", "/v1/memories", REMEMBER),
        (
            "prime_with_person",
            "POST",
            "/v1/prime",
            r#"{"event":{"text":"gate"}}"#,
        ),
    ] {
        let denied = if op == "list" { "remember" } else { "list" };
        replace(&client.path, policy(&[denied]).to_string().as_bytes());
        client.call(method, url, &auth, body, 403);
        replace(&client.path, policy(&[op]).to_string().as_bytes());
        client.call(method, url, &auth, body, 404);
        assert_eq!(
            client.store.0.lock().unwrap().drain(..).collect::<Vec<_>>(),
            [(op, "chief".to_owned())]
        );
    }
}

#[test]
fn credentials_are_unambiguous_and_never_authorize_direct_person_access() {
    let mut client = Client::start(&["list", "prime_with_person"]);
    client.call("GET", "/v1/capabilities", "", "", 200);
    let auth = headers("chief", TOKEN);
    let url = "/v1/memories";
    let refused = client.call("GET", url, "", "", 403);
    for bad in [
        "Memory-Agent: chief\r\n".into(),
        format!("Authorization: Bearer {TOKEN}\r\n"),
        headers("other", TOKEN),
        headers("chief", OTHER),
        headers("person", TOKEN),
        format!("{auth}memory-agent: chief\r\n"),
        format!("{auth}MEMORY-AGENT: other\r\n"),
        format!("{auth}authorization: Bearer {TOKEN}\r\n"),
        format!("{auth}Authorization: Bearer {OTHER}\r\n"),
    ] {
        assert_eq!(client.call("GET", url, &bad, "", 403), refused);
    }
    for mind in ["person", "other", "person&mind=chief", "chief&mind=chief"] {
        client.call("GET", &format!("{url}?mind={mind}"), &auth, "", 403);
    }
    assert!(client.store.0.lock().unwrap().is_empty());
    client.call("GET", url, &headers("other", OTHER), "", 404);
    assert_eq!(
        *client.store.0.lock().unwrap(),
        [("list", "other".to_owned())]
    );
}

#[test]
fn policy_replacement_while_waiting_for_a_body_prevents_the_write() {
    let mut client = Client::start(&["remember"]);
    let auth = headers("chief", TOKEN);
    // Hyper emits 100 only after the handler starts polling the body.
    write!(client.stream.get_mut(),
        "POST /v1/memories HTTP/1.1\r\nHost: localhost\r\n{auth}Expect: 100-continue\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", REMEMBER.len()).unwrap();
    client.reply(100);
    replace(&client.path, br#"{"version":1,"grants":[]}"#);
    client
        .stream
        .get_mut()
        .write_all(REMEMBER.as_bytes())
        .unwrap();
    client.reply(403);
    let mut expired = policy(&["list"]);
    expired["grants"][0]["expires"] = json!(1);
    replace(&client.path, expired.to_string().as_bytes());
    client.call("GET", "/v1/memories", &auth, "", 403);
    replace(&client.path, b"{");
    client.call("GET", "/v1/memories", &auth, "", 403);
    fs::remove_file(&client.path).unwrap();
    client.call("GET", "/v1/memories", &auth, "", 403);
    assert!(client.store.0.lock().unwrap().is_empty());
}
