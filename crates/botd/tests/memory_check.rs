//! `bot memory check` as a process, against botmemd, a minimal server built
//! on botd-memory-server, and servers that break one rule each.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use botd_config::{Location, XdgPaths};
use botd_memory_server::body::RememberBody;
use botd_memory_server::memory::{Kind, Mind, SourceType, WrittenBy};
use botd_memory_server::priming::{Item, Layers, PrimeRequest, refs};
use botd_memory_server::{ApiError, Call, Server, ServerInfo, Socket, serve};
use botmemd::{Daemon, Layout, Settings};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Every XDG directory under one temporary folder.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn vars(&self) -> Vec<(&'static str, PathBuf)> {
        let home = self.dir.path();
        vec![
            ("HOME", home.to_owned()),
            ("XDG_CONFIG_HOME", home.join("config")),
            ("XDG_DATA_HOME", home.join("data")),
            ("XDG_STATE_HOME", home.join("state")),
            ("XDG_CACHE_HOME", home.join("cache")),
            ("XDG_RUNTIME_DIR", home.join("run")),
        ]
    }

    fn paths(&self) -> XdgPaths {
        let vars = self.vars();
        XdgPaths::resolve(self.dir.path(), |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone().into_os_string())
        })
        .unwrap()
    }

    /// `bot memory check` with `args`.
    fn check(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bot"))
            .args(["memory", "check"])
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .output()
            .unwrap()
    }

    /// The report `bot memory check --json` prints for the server at
    /// `socket`, and whether it exited 0.
    fn report(&self, socket: &Path) -> (bool, Value) {
        let output = self.check(&[socket.to_str().unwrap(), "--json"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let report = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("{e}: {stdout}{}", String::from_utf8_lossy(&output.stderr)));
        (output.status.success(), report)
    }
}

/// Each rule's outcome in `report`, by name.
fn outcomes(report: &Value) -> Vec<(String, String)> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule"].as_str().unwrap().to_owned(),
                f["outcome"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn outcome<'a>(outcomes: &'a [(String, String)], rule: &str) -> &'a str {
    &outcomes.iter().find(|(r, _)| r == rule).unwrap().1
}

/// The rules that failed.
fn failed(report: &Value) -> Vec<String> {
    outcomes(report)
        .into_iter()
        .filter(|(_, o)| o == "fail")
        .map(|(r, _)| r)
        .collect()
}

/// A server built on the package, served on a runtime of its own until
/// it is dropped.
struct Running {
    socket: PathBuf,
    _runtime: tokio::runtime::Runtime,
    _stop: oneshot::Sender<()>,
}

impl Running {
    fn start(server: impl Server, socket: PathBuf) -> Self {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let bound = {
            let _guard = runtime.enter();
            Socket::bind(&socket).unwrap()
        };
        let (stop, stopped) = oneshot::channel();
        let info = ServerInfo {
            name: "notes",
            version: "1.0.0",
            policy_version: "notes.v1",
        };
        runtime.spawn(serve(server, info, bound, async {
            let _ = stopped.await;
        }));
        Self {
            socket,
            _runtime: runtime,
            _stop: stop,
        }
    }
}

/// Remembers every memory in a list and cues each of the agent's. It
/// offers no curation call.
#[derive(Default)]
struct Notes {
    memories: Mutex<Vec<(Mind, Uuid, Kind, String)>>,
}

impl Server for Notes {
    fn prime(&self, agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        let memories = self.memories.lock().unwrap();
        let mine: Vec<_> = memories.iter().filter(|(mind, ..)| mind == agent).collect();
        let ids: Vec<Uuid> = mine.iter().map(|(_, id, ..)| *id).collect();
        let refs = refs(&ids);
        let cued = mine
            .into_iter()
            .map(|(mind, id, kind, content)| Item {
                id: *id,
                reference: refs[id].clone(),
                kind: *kind,
                content: content.clone(),
                why: "matches_event",
                source_type: SourceType::Conversation,
                written_by: WrittenBy::Agent,
                recorded_at: OffsetDateTime::UNIX_EPOCH,
                mind: mind.clone(),
                valid_to: None,
                overdue: false,
            })
            .collect();
        Ok(Layers::fit(request.budget, Vec::new(), cued, Vec::new()))
    }

    fn remember(&self, agent: &Mind, body: RememberBody) -> Result<Uuid, ApiError> {
        let id = Uuid::now_v7();
        self.memories
            .lock()
            .unwrap()
            .push((agent.clone(), id, body.kind.0, body.content.0));
        Ok(id)
    }
}

/// Lists `read` among its calls and never answers it.
struct ListsReadOnly(Notes);

impl Server for ListsReadOnly {
    const CALLS: &'static [Call] = &[Call::Read];

    fn prime(&self, agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        self.0.prime(agent, request)
    }

    fn remember(&self, agent: &Mind, body: RememberBody) -> Result<Uuid, ApiError> {
        self.0.remember(agent, body)
    }
}

#[test]
fn botmemd_passes_every_rule_and_keeps_no_memory_of_the_check() {
    let home = Home::new();
    let paths = home.paths();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let layout = Layout::new(&paths);
    let config = botd_config::load(&botd_config::Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
        key_names: None,
    })
    .unwrap();
    let daemon = {
        let _guard = runtime.enter();
        Daemon::start(&layout, Settings::from(&config.config.botmemd)).unwrap()
    };
    let (_stop, stopped) = oneshot::channel::<()>();
    runtime.spawn(daemon.run(async {
        let _ = stopped.await;
    }));

    // With no server named, the check goes to the one `memory.server`
    // names: botmemd's socket.
    let output = home.check(&[]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.starts_with("botmemd "), "{text}");
    assert!(text.contains("12 passed, 0 failed, 1 skipped."), "{text}");

    let (passed, report) = home.report(&paths.path(Location::MemorySocket));
    assert!(passed, "{report}");
    let outcomes = outcomes(&report);
    for (rule, outcome) in &outcomes {
        let expected = if rule == "unlisted-calls" {
            "skip"
        } else {
            "pass"
        };
        assert_eq!(outcome, expected, "{rule}: {report}");
    }
    assert_eq!(report["cleanup"]["state"], "forgot", "{report}");

    // The person's mind is untouched, and the check's own holds nothing
    // it did not forget.
    let minds = paths.path(Location::MemoryMinds);
    for mind in ["person", "botd-check"] {
        let left: Vec<_> = std::fs::read_dir(minds.join(mind))
            .map(|dir| {
                dir.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(left.is_empty(), "{mind} holds {left:?}");
    }
}

#[test]
fn a_server_with_no_curation_passes_and_says_what_it_does_not_offer() {
    let home = Home::new();
    let server = Running::start(Notes::default(), home.dir.path().join("run/notes.sock"));

    let (passed, report) = home.report(&server.socket);
    assert!(passed, "{report}");
    let outcomes = outcomes(&report);
    assert_eq!(outcome(&outcomes, "listed-calls"), "skip");
    assert_eq!(outcome(&outcomes, "unlisted-calls"), "pass");
    assert_eq!(outcome(&outcomes, "remembered-is-found"), "pass");
    assert_eq!(report["offered"], serde_json::json!(["prime", "remember"]));
    assert_eq!(report["cleanup"]["state"], "left", "{report}");

    let output = home.check(&[server.socket.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("does not offer: list, read, edit, pin, forget, export, import"),
        "{text}"
    );
    assert!(
        text.contains("Could not clean up, because the server does not offer forget"),
        "{text}"
    );
}

#[test]
fn a_server_that_lists_a_call_it_does_not_answer_fails_listed_calls() {
    let home = Home::new();
    let server = Running::start(
        ListsReadOnly(Notes::default()),
        home.dir.path().join("run/notes.sock"),
    );

    let (passed, report) = home.report(&server.socket);
    assert!(!passed, "{report}");
    assert_eq!(failed(&report), ["listed-calls"], "{report}");
    let finding = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["rule"] == "listed-calls")
        .unwrap();
    assert!(
        finding["why"]
            .as_str()
            .unwrap()
            .contains("read answered 501"),
        "{finding}"
    );

    let output = home.check(&[server.socket.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn a_server_that_primes_the_person_fails_person_refused() {
    let home = Home::new();
    let server = Running::start(Notes::default(), home.dir.path().join("run/notes.sock"));
    let front = home.dir.path().join("run/front.sock");
    // Passes every call through, as `botd-check` when it names the person.
    proxy(&front, server.socket.clone(), |head| {
        head.replace("memory-agent: person\r\n", "memory-agent: botd-check\r\n")
    });

    let (passed, report) = home.report(&front);
    assert!(!passed, "{report}");
    assert_eq!(failed(&report), ["person-refused"], "{report}");
}

/// Listens on `front` and passes each request to the server on `back`,
/// its head changed by `rewrite`. Every connection carries one call.
fn proxy(front: &Path, back: PathBuf, rewrite: fn(&str) -> String) {
    let listener = UnixListener::bind(front).unwrap();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { continue };
            let back = back.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(client);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap() == 0 {
                        return;
                    }
                }
                let length = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                // hyper writes header names in lower case.
                let head = rewrite(&head).replacen("\r\n", "\r\nconnection: close\r\n", 1);
                let mut server = UnixStream::connect(&back).unwrap();
                server.write_all(head.as_bytes()).unwrap();
                server.write_all(&body).unwrap();
                let mut client = reader.into_inner();
                std::io::copy(&mut server, &mut client).unwrap();
            });
        }
    });
}
