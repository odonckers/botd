//! Replay the public corpus without opening the service's store.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::Duration;

use botd_memory_server::{PRIMING_VERSION, PROTOCOL_VERSION, body, priming, times};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Corpus {
    version: u32,
    protocol: String,
    priming: String,
    agent: String,
    calls: Vec<String>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    name: String,
    owner: String,
    method: String,
    path: String,
    body: Option<Value>,
    raw: Option<String>,
    #[serde(default)]
    revoke: bool,
    #[serde(default)]
    omit_token: bool,
    expect: Reply,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Reply {
    status: u16,
    body: Value,
}

impl Step {
    fn bytes(&self) -> Vec<u8> {
        match (&self.raw, &self.body) {
            (Some(raw), None) => raw.as_bytes().to_vec(),
            (None, Some(body)) => serde_json::to_vec(body).unwrap(),
            (None, None) => vec![],
            _ => panic!("ambiguous request in {}", self.name),
        }
    }
}

fn corpus() -> Corpus {
    serde_json::from_str(include_str!(
        "../../../docs/specs/fixtures/memory/v1/exchanges.json"
    ))
    .unwrap()
}

#[test]
fn published_answers_match_the_protocol() {
    let data = corpus();
    assert_eq!(data.version, 1);
    assert_eq!(data.protocol, PROTOCOL_VERSION);
    assert_eq!(data.priming, PRIMING_VERSION);
    assert_eq!(data.steps.len(), 24);
    let mut names = HashSet::new();
    let mut bindings = Bindings::default();
    for step in &data.steps {
        assert!(names.insert(step.name.as_str()));
        let bytes = step.bytes();
        let valid = match (step.method.as_str(), step.path.as_str()) {
            ("POST", "/v1/prime") => body::parse::<body::PrimeBody>(&bytes).is_ok(),
            ("POST", "/v1/memories") => body::parse::<body::RememberBody>(&bytes).is_ok(),
            ("PATCH", _) => body::parse::<body::EditBody>(&bytes).is_ok(),
            ("GET" | "DELETE", _) => {
                assert_eq!(bytes, b"");
                true
            }
            _ => panic!("unexpected request in {}", step.name),
        };
        assert_eq!(
            valid,
            step.expect.status != 400 || bytes.is_empty(),
            "{}",
            step.name
        );
        bindings.check(step, &step.expect);
    }
    let answer = |name| {
        &data
            .steps
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .expect
            .body
    };
    assert_eq!(answer("discover")["protocol"], data.protocol);
    assert_eq!(answer("discover")["priming"], data.priming);
    assert_eq!(answer("read")["id"], answer("edit")["id"]);
    assert_eq!(answer("read")["recorded_at"], answer("edit")["recorded_at"]);
    assert_ne!(answer("read")["updated_at"], answer("edit")["updated_at"]);
    assert_eq!(
        answer("newest-first")["memories"][0]["id"],
        answer("second")["id"]
    );
    assert_eq!(
        answer("recall")["cued"]["items"][0]["content"],
        answer("edit")["content"]
    );
    assert_eq!(answer("other-owner-recall")["cued"]["items"], json!([]));
    assert_eq!(answer("revoked")["error"]["code"], "forbidden");
}

// Bind generated values on first appearance. Every later use, including
// paths, edited records and the Priming source, must refer to the same value.
#[derive(Default)]
struct Bindings {
    ids: HashMap<String, Uuid>,
    recorded_at: HashMap<Uuid, String>,
    decisions: HashSet<Uuid>,
    updated_at: HashMap<Uuid, String>,
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}

impl Bindings {
    fn path(&self, path: &str) -> String {
        self.ids.iter().fold(path.to_owned(), |path, (old, new)| {
            path.replace(old, &new.to_string())
        })
    }

    fn record(&mut self, expected: &mut Value, actual: &Value) {
        let id = self.ids[string(&expected["id"])];
        expected["id"] = json!(id);
        // Equal clock readings in the capture do not link fields or records.
        for (key, dates) in [
            ("recorded_at", &mut self.recorded_at),
            ("updated_at", &mut self.updated_at),
        ] {
            let date = string(&actual[key]);
            assert!(date.ends_with('Z') && times::parse(date).is_some());
            expected[key] = json!(dates.entry(id).or_insert_with(|| date.to_owned()));
        }
    }

    fn prime(&mut self, expected: &mut Value, actual: &Value) {
        let decision = Uuid::parse_str(string(&actual["decision_id"])).unwrap();
        assert!(self.decisions.insert(decision));
        expected["decision_id"] = json!(decision);
        // Only the recall case has a non-empty layer in this corpus.
        if let Some(item) = expected.pointer_mut("/cued/items/0") {
            let id = self.ids[string(&item["id"])];
            let ids: Vec<_> = self.ids.values().copied().collect();
            let reference = &priming::refs(&ids)[&id];
            let recorded = &self.recorded_at[&id];
            let block = priming::Item {
                id,
                reference: reference.clone(),
                kind: serde_json::from_value(item["kind"].clone()).unwrap(),
                content: string(&item["content"]).to_owned(),
                why: "matches_event",
                source_type: serde_json::from_value(item["source"]["source_type"].clone()).unwrap(),
                written_by: serde_json::from_value(item["source"]["written_by"].clone()).unwrap(),
                recorded_at: times::parse(recorded).unwrap(),
                mind: botd_memory_server::memory::Mind::parse(string(
                    &item["source"]["mind"]["id"],
                ))
                .unwrap(),
                valid_to: None,
                overdue: false,
            };
            let layer = priming::fit(priming::Layer::Cued, vec![block], 200);
            item["id"] = json!(id);
            item["ref"] = json!(reference);
            item["source"]["recorded_at"] = json!(recorded);
            item["tokens"] = json!(layer.items[0].1);
            expected["cued"]["text"] = json!(layer.text);
        }
        expected["standing"]["hash"] = json!(priming::sha256_hex(""));
        expected["context_hash"] = json!(priming::context_hash(
            "",
            string(&expected["cued"]["text"]),
            ""
        ));
    }

    fn check(&mut self, step: &Step, actual: &Reply) {
        assert_eq!(step.expect.status, actual.status, "{}", step.name);
        let mut expected = step.expect.body.clone();
        let body = &actual.body;
        match actual.status {
            201 => {
                let id = Uuid::parse_str(string(&body["id"])).unwrap();
                assert!(!self.ids.values().any(|seen| *seen == id));
                assert!(
                    self.ids
                        .insert(string(&expected["id"]).to_owned(), id)
                        .is_none()
                );
                expected["id"] = json!(id);
            }
            200 if step.path == "/v1/prime" => self.prime(&mut expected, body),
            200 if expected.get("memories").is_some() => {
                for (i, memory) in expected["memories"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .enumerate()
                {
                    self.record(memory, &body["memories"][i]);
                    if i > 0 {
                        assert!(
                            times::parse(string(&body["memories"][i - 1]["recorded_at"])).unwrap()
                                > times::parse(string(&body["memories"][i]["recorded_at"]))
                                    .unwrap()
                        );
                    }
                }
            }
            200 if expected.get("id").is_some() => {
                let id = Uuid::parse_str(string(&body["id"])).unwrap();
                assert_eq!(self.path(&step.path), format!("/v1/memories/{id}"));
                if step.method == "PATCH" {
                    let previous = self.updated_at.remove(&id).unwrap();
                    assert_ne!(previous, string(&body["updated_at"]));
                }
                self.record(&mut expected, body);
            }
            _ => {}
        }
        assert_eq!(&expected, body, "{}", step.name);
    }
}

struct Owner {
    home: tempfile::TempDir,
    child: Child,
    token: String,
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn policy(home: &Path, grants: &Value) {
    let temp = home.join("policy.new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .unwrap();
    serde_json::to_writer(&mut file, &json!({"version":1, "grants":grants})).unwrap();
    fs::rename(temp, home.join("policy")).unwrap();
}

impl Owner {
    fn start(data: &Corpus, label: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let token = label.repeat(64);
        policy(
            home.path(),
            &json!([{
                "agent":data.agent, "calls":data.calls, "expires":4_102_444_800_000_u64,
                "token_sha256":format!("{:x}", Sha256::digest(token.as_bytes()))
            }]),
        );
        let child = Command::new(
            std::env::var_os("BOTD_MEM_BIN").expect("set BOTD_MEM_BIN to the reference executable"),
        )
        .arg("serve")
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_RUNTIME_DIR", home.path())
        .env("BOTD_MEM_ACCESS_FILE", home.path().join("policy"))
        .spawn()
        .unwrap();
        let mut owner = Self { home, child, token };
        for _ in 0..500 {
            assert!(owner.child.try_wait().unwrap().is_none());
            if owner.socket().exists() {
                return owner;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("socket did not appear");
    }

    fn socket(&self) -> std::path::PathBuf {
        self.home.path().join("botd-mem/memory.sock")
    }

    fn request(&self, agent: &str, step: &Step, path: &str) -> Reply {
        if step.revoke {
            policy(self.home.path(), &json!([]));
        }
        let mut stream = UnixStream::connect(self.socket()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let bytes = step.bytes();
        write!(
            stream,
            "{} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n",
            step.method
        )
        .unwrap();
        if path != "/v1/capabilities" {
            write!(stream, "Memory-Agent: {agent}\r\n").unwrap();
            if !step.omit_token {
                write!(stream, "Authorization: Bearer {}\r\n", self.token).unwrap();
            }
        }
        write!(
            stream,
            "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            bytes.len()
        )
        .unwrap();
        stream.write_all(&bytes).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = if status == 204 {
            assert_eq!(body, "");
            Value::Null
        } else {
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("content-type: application/json")
            );
            serde_json::from_str(body).unwrap()
        };
        Reply { status, body }
    }
}

#[test]
#[ignore = "requires the pinned botd-mem executable in BOTD_MEM_BIN"]
fn replay_scoped_service() {
    let data = corpus();
    let owners = HashMap::from([
        ("a", Owner::start(&data, "a")),
        ("b", Owner::start(&data, "b")),
    ]);
    let mut bindings = Bindings::default();
    for step in &data.steps {
        // Records have millisecond precision. Avoid ties when testing order.
        if step.method == "PATCH" || step.name == "second" {
            sleep(Duration::from_millis(10));
        }
        let reply =
            owners[step.owner.as_str()].request(&data.agent, step, &bindings.path(&step.path));
        bindings.check(step, &reply);
    }
}

#[test]
fn coincident_example_times_are_independent() {
    let data = corpus();
    let mut bindings = Bindings::default();
    for step in &data.steps {
        let mut reply = Reply {
            status: step.expect.status,
            body: step.expect.body.clone(),
        };
        if step.name == "other-owner-still-active" {
            let memory = &mut reply.body["memories"][0];
            memory["recorded_at"] = json!("2026-12-24T20:03:04.479Z");
            memory["updated_at"] = json!("2026-12-24T20:03:04.480Z");
        }
        bindings.check(step, &reply);
    }
}

#[test]
fn agent_names_require_an_exact_match() {
    use botd_memory_server::memory::Mind;
    assert!(Mind::parse("scout").is_some());
    for suffix in ["\n", "\r", "\r\n", "\u{2028}", "\u{2029}"] {
        assert!(Mind::parse(&format!("scout{suffix}")).is_none());
    }
}
