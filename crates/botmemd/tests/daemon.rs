//! botmemd as a client sees it: every call goes through the real socket.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use botd_config::XdgPaths;
use botmemd::{Daemon, Layout, Settings, StartError};
use serde_json::{Value, json};
use tokio::sync::oneshot;

struct Botmemd {
    _home: tempfile::TempDir,
    layout: Layout,
    settings: Settings,
    runtime: tokio::runtime::Runtime,
    stop: Option<oneshot::Sender<()>>,
}

impl Botmemd {
    fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(home.path(), |_| None).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let config = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
            key_names: None,
        })
        .unwrap();
        let mut botmemd = Self {
            _home: home,
            layout: Layout::new(&paths),
            settings: Settings::from(&config.config.botmemd),
            runtime,
            stop: None,
        };
        botmemd.restart();
        botmemd
    }

    fn restart(&mut self) {
        self.stop();
        let daemon = {
            let _guard = self.runtime.enter();
            Daemon::start(&self.layout, self.settings.clone()).unwrap()
        };
        let (stop, stopped) = oneshot::channel();
        self.runtime.spawn(daemon.run(async {
            let _ = stopped.await;
        }));
        self.stop = Some(stop);
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            while self.layout.socket.exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// One request; the status and the JSON body, `Null` for none.
    fn call(
        &self,
        method: &str,
        path: &str,
        agent: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, Value) {
        let mut stream = botd_os::endpoint::connect_blocking(&self.layout.socket).unwrap();
        let body = body.map(Value::to_string).unwrap_or_default();
        let agent = agent
            .map(|a| format!("memory-agent: {a}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{agent}\
             content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head[9..12].parse().unwrap();
        let body = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(body).unwrap()
        };
        (status, body)
    }

    fn ok(&self, method: &str, path: &str, agent: &str, body: Option<&Value>) -> Value {
        let (status, answer) = self.call(method, path, Some(agent), body);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {answer}"
        );
        answer
    }

    fn remember(&self, agent: &str, body: &Value) -> String {
        let (status, answer) = self.call("POST", "/v1/memories", Some(agent), Some(body));
        assert_eq!(status, 201, "{answer}");
        answer["id"].as_str().unwrap().to_owned()
    }

    fn prime(&self, agent: &str, request: &Value) -> Value {
        self.ok("POST", "/v1/prime", agent, Some(request))
    }

    fn mind(&self, mind: &str) -> PathBuf {
        self.layout.minds.join(mind)
    }
}

impl Drop for Botmemd {
    fn drop(&mut self) {
        self.stop();
    }
}

fn ids(layer: &Value) -> Vec<String> {
    layer["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

fn event(text: &str) -> Value {
    json!({"event": {"text": text}})
}

#[test]
fn the_socket_is_the_owners_alone_and_a_second_botmemd_is_refused() {
    let botmemd = Botmemd::start();
    let socket = &botmemd.layout.socket;
    assert_mode(socket, 0o600);
    let dir = socket.parent().unwrap();
    assert_mode(dir, 0o700);

    let _guard = botmemd.runtime.enter();
    let second = Daemon::start(&botmemd.layout, botmemd.settings.clone());
    assert!(matches!(second, Err(StartError::AlreadyRunning { .. })));
    assert!(botd_os::endpoint::answers(socket));
}

#[test]
fn capabilities_list_every_call_and_need_no_agent() {
    let botmemd = Botmemd::start();
    let (status, caps) = botmemd.call("GET", "/v1/capabilities", None, None);
    assert_eq!(status, 200);
    assert_eq!(caps["protocol"], "0.1");
    assert_eq!(caps["priming"], "0.6-draft");
    assert_eq!(caps["server"]["name"], "botmemd");
    assert_eq!(
        caps["calls"],
        json!([
            "prime", "remember", "list", "read", "edit", "pin", "forget", "export", "import"
        ])
    );
}

#[test]
fn the_person_gets_no_priming_and_a_call_needs_a_valid_agent() {
    let botmemd = Botmemd::start();
    let (status, answer) = botmemd.call(
        "POST",
        "/v1/prime",
        Some("person"),
        Some(&event("hello there")),
    );
    assert_eq!(status, 403);
    assert_eq!(answer["error"]["code"], "forbidden");
    let (status, _) = botmemd.call(
        "POST",
        "/v1/memories",
        Some("person"),
        Some(&json!({"content": "x", "kind": "fact"})),
    );
    assert_eq!(status, 403);

    let (status, answer) = botmemd.call("GET", "/v1/memories", None, None);
    assert_eq!(
        (status, answer["error"]["code"].as_str()),
        (400, Some("bad_request"))
    );
    let (status, _) = botmemd.call("GET", "/v1/memories", Some("Scout"), None);
    assert_eq!(status, 400);
    let (status, _) = botmemd.call("GET", "/v1/memories?mind=other", Some("scout"), None);
    assert_eq!(status, 403);
    let (status, answer) = botmemd.call("GET", "/v1/nothing", Some("scout"), None);
    assert_eq!(
        (status, answer["error"]["code"].as_str()),
        (404, Some("not_found"))
    );
    let (status, _) = botmemd.call(
        "POST",
        "/v1/memories",
        Some("scout"),
        Some(&json!({"content": "x", "kind": "fact", "source_type": "rumour"})),
    );
    assert_eq!(status, 400);
}

#[test]
fn remember_writes_a_file_that_is_indexed_before_it_returns() {
    let botmemd = Botmemd::start();
    let id = botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact", "subject_ids": ["9d2f4a6b-8c0e-4b1d-a3f5-7e9c1b3d5f70"]}),
    );
    let file = botmemd.mind("scout").join(format!("{id}.md"));
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with(&format!("+++\nid = \"{id}\"\nkind = \"fact\"\n")),
        "{text}"
    );
    assert!(text.ends_with("+++\nThe orchard gate sticks.\n"), "{text}");
    assert!(
        text.contains("written_by = \"agent\"\nsource_type = \"inferred\"\n"),
        "{text}"
    );
    assert_mode(&file, 0o600);

    let priming = botmemd.prime("scout", &event("Is the orchard gate fixed?"));
    assert_eq!(ids(&priming["cued"]), std::slice::from_ref(&id));
    let memory = botmemd.ok("GET", &format!("/v1/memories/{id}"), "scout", None);
    assert_eq!(memory["content"], "The orchard gate sticks.");
    assert_eq!(memory["mind"], "scout");
    assert_eq!(memory["written_by"], "agent");
}

#[test]
fn a_hand_edit_is_what_the_next_priming_shows() {
    let botmemd = Botmemd::start();
    let id = botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact"}),
    );
    let file = botmemd.mind("scout").join(format!("{id}.md"));
    let text = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        text.replace("The orchard gate sticks.", "The orchard gate was oiled."),
    )
    .unwrap();

    let priming = botmemd.prime("scout", &event("orchard"));
    let item = &priming["cued"]["items"][0];
    assert_eq!(item["id"], id.as_str());
    assert_eq!(item["content"], "The orchard gate was oiled.");

    // A file of the person's own, with no id, and one that does not parse.
    fs::write(
        botmemd.mind("person").join("gate.md"),
        "+++\nkind = \"fact\"\npinned = true\n+++\nThe orchard key hangs by the door.\n",
    )
    .unwrap();
    fs::write(botmemd.mind("person").join("broken.md"), "no front matter").unwrap();
    let priming = botmemd.prime("scout", &event("anything"));
    let standing = &priming["standing"]["items"][0];
    assert_eq!(standing["content"], "The orchard key hangs by the door.");
    assert_eq!(standing["source"]["source_type"], "user_stated");
    assert_eq!(standing["source"]["mind"], json!({"kind": "person"}));
    let again = botmemd.prime("scout", &event("anything"));
    assert_eq!(
        again["standing"]["items"][0]["id"], standing["id"],
        "the derived id is stable"
    );

    fs::remove_file(&file).unwrap();
    let priming = botmemd.prime("scout", &event("orchard"));
    assert!(!ids(&priming["cued"]).contains(&id));
}

/// Unix only: Windows does not let a file botmemd holds open be deleted.
#[cfg(unix)]
#[test]
fn a_deleted_index_is_rebuilt_from_the_files() {
    let mut botmemd = Botmemd::start();
    let id = botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact"}),
    );

    fs::remove_file(&botmemd.layout.index).unwrap();
    let priming = botmemd.prime("scout", &event("orchard"));
    assert_eq!(
        ids(&priming["cued"]),
        std::slice::from_ref(&id),
        "deleted while running"
    );
    assert!(botmemd.layout.index.exists());

    botmemd.stop();
    fs::remove_file(&botmemd.layout.index).unwrap();
    botmemd.restart();
    let priming = botmemd.prime("scout", &event("orchard"));
    assert_eq!(ids(&priming["cued"]), [id], "deleted while stopped");
}

#[test]
fn forget_moves_the_file_to_forgotten() {
    let botmemd = Botmemd::start();
    let id = botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact"}),
    );
    let (status, body) = botmemd.call("DELETE", &format!("/v1/memories/{id}"), Some("scout"), None);
    assert_eq!((status, body), (204, Value::Null));
    assert!(!botmemd.mind("scout").join(format!("{id}.md")).exists());
    assert!(
        botmemd
            .mind("scout")
            .join(format!("forgotten/{id}.md"))
            .exists()
    );

    let (status, answer) = botmemd.call("GET", &format!("/v1/memories/{id}"), Some("scout"), None);
    assert_eq!(
        (status, answer["error"]["code"].as_str()),
        (404, Some("not_found"))
    );
    let list = botmemd.ok("GET", "/v1/memories", "scout", None);
    assert_eq!(list["memories"], json!([]));
    assert_eq!(
        ids(&botmemd.prime("scout", &event("orchard"))["cued"]),
        Vec::<String>::new()
    );
}

#[test]
fn edit_and_pin_change_the_file_and_keep_what_they_do_not_touch() {
    let botmemd = Botmemd::start();
    let id = botmemd.remember("scout", &json!({"content": "Old text.", "kind": "fact"}));
    let file = botmemd.mind("scout").join(format!("{id}.md"));
    let text = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        text.replacen("+++\n", "+++\nmood = \"calm\" # mine\n", 1),
    )
    .unwrap();

    let edited = botmemd.ok(
        "PATCH",
        &format!("/v1/memories/{id}"),
        "scout",
        Some(
            &json!({"content": "New text.", "kind": "intent", "valid_to": "2030-01-01T00:00:00Z"}),
        ),
    );
    assert_eq!(edited["content"], "New text.");
    assert_eq!(edited["kind"], "intent");
    assert_eq!(edited["valid_to"], "2030-01-01T00:00:00Z");
    let pinned = botmemd.ok("PUT", &format!("/v1/memories/{id}/pin"), "scout", None);
    assert_eq!(pinned["pinned"], true);
    let again = botmemd.ok("PUT", &format!("/v1/memories/{id}/pin"), "scout", None);
    assert_eq!(
        again["updated_at"], pinned["updated_at"],
        "pinning twice changes nothing"
    );
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("mood = \"calm\" # mine\n"), "{text}");
    assert!(text.ends_with("+++\nNew text.\n"), "{text}");

    let cleared = botmemd.ok(
        "PATCH",
        &format!("/v1/memories/{id}"),
        "scout",
        Some(&json!({"valid_to": null})),
    );
    assert_eq!(cleared["valid_to"], Value::Null);
    let unpinned = botmemd.ok("DELETE", &format!("/v1/memories/{id}/pin"), "scout", None);
    assert_eq!(unpinned["pinned"], false);
    let (status, _) = botmemd.call(
        "PATCH",
        &format!("/v1/memories/{id}"),
        Some("scout"),
        Some(&json!({"pinned": true})),
    );
    assert_eq!(status, 400);
}

#[test]
fn list_pages_newest_first_and_searches_best_match_first() {
    let botmemd = Botmemd::start();
    let a = botmemd.remember(
        "scout",
        &json!({"content": "Seed list one.", "kind": "fact"}),
    );
    let b = botmemd.remember(
        "scout",
        &json!({"content": "Orchard notes.", "kind": "episode"}),
    );
    let c = botmemd.remember(
        "scout",
        &json!({"content": "Seed seed seed list.", "kind": "fact"}),
    );
    let page = botmemd.ok("GET", "/v1/memories?limit=2", "scout", None);
    let listed: Vec<&str> = page["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, [c.as_str(), b.as_str()]);
    let next = page["next"].as_str().unwrap();
    let rest = botmemd.ok(
        "GET",
        &format!("/v1/memories?limit=2&cursor={next}"),
        "scout",
        None,
    );
    assert_eq!(rest["memories"][0]["id"], a.as_str());
    assert_eq!(rest["next"], Value::Null);

    let facts = botmemd.ok("GET", "/v1/memories?kind=episode", "scout", None);
    assert_eq!(facts["memories"].as_array().unwrap().len(), 1);
    let found = botmemd.ok("GET", "/v1/memories?q=seed+list", "scout", None);
    let found: Vec<&str> = found["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(found, [c.as_str(), a.as_str()]);
}

#[test]
fn export_then_import_into_another_mind_is_idempotent() {
    let botmemd = Botmemd::start();
    botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact"}),
    );
    botmemd.remember(
        "scout",
        &json!({"content": "Met Alice.", "kind": "episode", "payload": {"note": {"n": 1}}}),
    );
    fs::write(
        botmemd.mind("scout").join("mine.md"),
        "+++\nkind = \"trait\"\n+++\nPatient.\n",
    )
    .unwrap();

    let mut export = botmemd.ok("GET", "/v1/export", "scout", None);
    let files = export["files"].as_array_mut().unwrap();
    assert_eq!(files.len(), 3);
    files.push(json!({"path": "notes/draft.md", "content": "not a memory"}));

    let first = botmemd.ok("POST", "/v1/import", "pip", Some(&export));
    assert_eq!(first["imported"], 3);
    assert_eq!(first["refused"][0]["path"], "notes/draft.md");
    let pip = botmemd.mind("pip");
    let snapshot = |dir: &Path| {
        let mut files: Vec<(String, String)> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .map(|p| {
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    fs::read_to_string(&p).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let after_first = snapshot(&pip);
    assert_eq!(after_first.len(), 3);
    let second = botmemd.ok("POST", "/v1/import", "pip", Some(&export));
    assert_eq!(second["imported"], 3);
    assert_eq!(
        snapshot(&pip),
        after_first,
        "a second import changes nothing"
    );

    let mind_ids = |agent: &str| {
        let mut ids: Vec<String> = botmemd.ok("GET", "/v1/memories", agent, None)["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    // The export names every id, the trait's derived one too, so each
    // memory keeps its id in the other mind.
    assert_eq!(mind_ids("pip"), mind_ids("scout"));

    let twice = json!({"files": [
        {"path": "a.md", "content": "+++\nid = \"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f\"\nkind = \"fact\"\n+++\nA\n"},
        {"path": "b.md", "content": "+++\nid = \"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f\"\nkind = \"fact\"\n+++\nB\n"},
    ]});
    let (status, answer) =
        botmemd.call("POST", "/v1/import?mind=person", Some("pip"), Some(&twice));
    assert_eq!(
        (status, answer["error"]["code"].as_str()),
        (409, Some("conflict"))
    );
    assert_eq!(
        fs::read_dir(botmemd.mind("person")).unwrap().count(),
        0,
        "nothing was written"
    );
}

#[test]
fn standing_is_the_same_whatever_the_event_and_unchanged_when_its_hash_is_sent() {
    let botmemd = Botmemd::start();
    botmemd.remember(
        "scout",
        &json!({"content": "Speaks plainly.", "kind": "trait"}),
    );
    botmemd.remember(
        "scout",
        &json!({"content": "The orchard gate sticks.", "kind": "fact"}),
    );
    let one = botmemd.prime("scout", &event("orchard gate"));
    let two = botmemd.prime("scout", &event("something else entirely"));
    let text = one["standing"]["text"].as_str().unwrap();
    assert!(text.contains("Speaks plainly."));
    assert_eq!(one["standing"]["text"], two["standing"]["text"]);
    assert_eq!(one["standing"]["hash"], two["standing"]["hash"]);
    assert_eq!(one["standing"]["hash"], botmemd::priming::sha256_hex(text));
    assert_ne!(one["decision_id"], two["decision_id"]);
    let context = serde_json::to_string(&json!({
        "cued": one["cued"]["text"], "recent": one["recent"]["text"], "standing": text,
    }))
    .unwrap();
    assert_eq!(one["context_hash"], botmemd::priming::sha256_hex(&context));
    assert_eq!(one["policy_version"], "botmemd.one-reader.v1");
    assert_eq!(one["token_estimate"], "characters / 4, rounded up");

    let cached = botmemd.prime(
        "scout",
        &json!({"event": {"text": "orchard"}, "standing_hash": one["standing"]["hash"]}),
    );
    assert_eq!(
        cached["standing"],
        json!({"hash": one["standing"]["hash"], "unchanged": true})
    );
    let stale = botmemd.prime(
        "scout",
        &json!({"event": {"text": "orchard"}, "standing_hash": "old"}),
    );
    assert_eq!(stale["standing"]["text"], text);
    assert_eq!(stale["standing"]["unchanged"], false);

    // The priming log holds the decision and its items, not the event.
    let log = fs::read_to_string(&botmemd.layout.log).unwrap();
    assert_eq!(log.lines().count(), 4);
    assert!(log.contains(one["decision_id"].as_str().unwrap()));
    assert!(!log.contains("something else entirely"));
}

/// The tokens of these items' blocks together.
fn tokens(items: &[&Value]) -> u64 {
    items.iter().map(|i| i["tokens"].as_u64().unwrap()).sum()
}

fn item<'a>(layer: &'a Value, id: &str) -> &'a Value {
    layer["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap()
}

#[test]
fn budgets_leave_out_whole_memories() {
    let botmemd = Botmemd::start();
    let long = "word ".repeat(200);
    let ana = "9d2f4a6b-8c0e-4b1d-a3f5-7e9c1b3d5f70";

    // Standing: pinned oldest first, stopping at the first that does not fit.
    let pin = |content: &str| {
        let id = botmemd.remember("scout", &json!({"content": content, "kind": "fact"}));
        botmemd.ok("PUT", &format!("/v1/memories/{id}/pin"), "scout", None);
        id
    };
    let (s1, s2, s3) = (pin("Small one."), pin(&long), pin("Small two."));
    // Cued: about Ana, newest first, skipping what does not fit.
    let about = |content: &str| {
        botmemd.remember(
            "scout",
            &json!({"content": content, "kind": "fact", "subject_ids": [ana]}),
        )
    };
    let (c1, c2, c3) = (
        about("Ana likes figs."),
        about(&long),
        about("Ana owns the orchard."),
    );
    // Recent: the agent's episodes, newest first, skipping what does not fit.
    let episode =
        |content: &str| botmemd.remember("scout", &json!({"content": content, "kind": "episode"}));
    let (r1, r2, r3) = (
        episode("Spoke to Bo."),
        episode(&long),
        episode("Sent the list."),
    );

    let all = botmemd.prime("scout", &json!({"event": {"text": "can you", "subject_ids": [ana]}, "budget": {"standing": 20000, "cued": 20000, "recent": 20000}}));
    let st = &all["standing"];
    let budget = json!({
        "standing": tokens(&[item(st, &s1), item(st, &s3)]),
        "cued": tokens(&[item(&all["cued"], &c1), item(&all["cued"], &c3)]),
        "recent": tokens(&[item(&all["recent"], &r1), item(&all["recent"], &r3)]),
    });
    let priming = botmemd.prime(
        "scout",
        &json!({"event": {"text": "can you", "subject_ids": [ana]}, "budget": budget}),
    );
    assert_eq!(
        ids(&priming["standing"]),
        std::slice::from_ref(&s1),
        "standing stops at {s2}"
    );
    assert_eq!(
        ids(&priming["cued"]),
        [c3.clone(), c1.clone()],
        "cued skips {c2}"
    );
    assert_eq!(
        ids(&priming["recent"]),
        [r3.clone(), r1.clone()],
        "recent skips {r2}"
    );
    assert_eq!(
        priming["left_out"],
        json!({"standing": 2, "cued": 1, "recent": 1})
    );
    for layer in ["standing", "cued", "recent"] {
        let items: Vec<&Value> = priming[layer]["items"].as_array().unwrap().iter().collect();
        assert!(tokens(&items) <= budget[layer].as_u64().unwrap());
        for shown in items {
            assert_eq!(
                shown["content"],
                item(&all[layer], shown["id"].as_str().unwrap())["content"],
                "never shortened"
            );
        }
    }
    assert_eq!(item(&priming["cued"], &c3)["why"], "about_these_people");

    let none = botmemd.prime(
        "scout",
        &json!({"event": {"text": "can you"}, "budget": {"standing": 0, "cued": 0, "recent": 0}}),
    );
    assert_eq!(none["standing"]["text"], "");
    assert_eq!(none["left_out"]["standing"], 3);
}

#[test]
fn an_overdue_intent_stays_and_is_marked() {
    let botmemd = Botmemd::start();
    let due = botmemd.remember(
        "scout",
        &json!({"content": "Send Alice the seed list.", "kind": "intent", "valid_to": "2020-01-01T00:00:00Z"}),
    );
    botmemd.remember(
        "scout",
        &json!({"content": "The gate was locked.", "kind": "fact", "valid_to": "2020-01-01T00:00:00Z"}),
    );
    let priming = botmemd.prime("scout", &event("gate"));
    assert_eq!(
        ids(&priming["cued"]),
        Vec::<String>::new(),
        "an expired fact is shown nowhere"
    );
    let intent = item(&priming["recent"], &due);
    assert_eq!(intent["overdue"], true);
    assert!(
        priming["recent"]["text"]
            .as_str()
            .unwrap()
            .contains("due=\"2020-01-01\" overdue=\"true\"")
    );
}

#[test]
fn a_cited_memory_outranks_an_equal_uncited_one() {
    let botmemd = Botmemd::start();
    let older = botmemd.remember(
        "scout",
        &json!({"content": "orchard gate alpha", "kind": "fact"}),
    );
    let newer = botmemd.remember(
        "scout",
        &json!({"content": "orchard gate bravo", "kind": "fact"}),
    );
    let before = botmemd.prime("scout", &event("orchard"));
    assert_eq!(
        ids(&before["cued"]),
        [newer.clone(), older.clone()],
        "equal text: newest first"
    );

    let reference = item(&before["cued"], &older)["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let episode = botmemd.remember(
        "scout",
        &json!({
            "content": "Answered about the gate.",
            "kind": "episode",
            "source_type": "conversation",
            "payload": {"prime": before["decision_id"], "cited": [reference]},
        }),
    );
    let text = fs::read_to_string(botmemd.mind("scout").join(format!("{episode}.md"))).unwrap();
    assert!(
        text.contains(&format!("cited_ids = [\"{older}\"]")),
        "{text}"
    );

    let after = botmemd.prime("scout", &event("orchard"));
    assert_eq!(ids(&after["cued"]), [older, newer]);
}

fn memories(botmemd: &Botmemd, path: &str) -> Vec<Value> {
    botmemd.ok("GET", path, "scout", None)["memories"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn pin_and_edit_keep_the_recorded_time_of_a_file_that_does_not_set_it() {
    let botmemd = Botmemd::start();
    fs::write(
        botmemd.mind("person").join("gate.md"),
        "+++\nkind = \"fact\"\n+++\nThe orchard key hangs by the door.\n",
    )
    .unwrap();
    let listed = memories(&botmemd, "/v1/memories?mind=person");
    let id = listed[0]["id"].as_str().unwrap();
    let recorded = listed[0]["recorded_at"].clone();

    std::thread::sleep(std::time::Duration::from_millis(20));
    let pinned = botmemd.ok(
        "PUT",
        &format!("/v1/memories/{id}/pin?mind=person"),
        "scout",
        None,
    );
    assert_eq!(pinned["recorded_at"], recorded);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let edited = botmemd.ok(
        "PATCH",
        &format!("/v1/memories/{id}?mind=person"),
        "scout",
        Some(&json!({"content": "The key moved."})),
    );
    assert_eq!(edited["recorded_at"], recorded);
    assert_eq!(edited["id"], id);
}

#[test]
fn importing_a_file_with_no_id_never_replaces_a_hand_written_file_of_that_name() {
    let botmemd = Botmemd::start();
    fs::create_dir_all(botmemd.mind("scout")).unwrap();
    let mine = botmemd.mind("scout").join("mine.md");
    let text = "+++\nkind = \"trait\"\n+++\nPatient.\n";
    fs::write(&mine, text).unwrap();
    let import =
        json!({"files": [{"path": "mine.md", "content": "+++\nkind = \"trait\"\n+++\nHasty.\n"}]});

    let first = botmemd.ok("POST", "/v1/import", "scout", Some(&import));
    assert_eq!(first["imported"], 1);
    assert_eq!(fs::read_to_string(&mine).unwrap(), text);
    let mut contents: Vec<String> = memories(&botmemd, "/v1/memories")
        .iter()
        .map(|m| m["content"].as_str().unwrap().to_owned())
        .collect();
    contents.sort();
    assert_eq!(contents, ["Hasty.", "Patient."]);

    let second = botmemd.ok("POST", "/v1/import", "scout", Some(&import));
    assert_eq!(second["imported"], 1);
    assert_eq!(memories(&botmemd, "/v1/memories").len(), 2, "idempotent");
}

#[test]
fn import_refuses_a_file_whose_name_another_file_holds() {
    let botmemd = Botmemd::start();
    let dir = botmemd.mind("scout");
    fs::create_dir_all(&dir).unwrap();
    let broken = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f";
    fs::write(dir.join(format!("{broken}.md")), "not a memory").unwrap();
    let other = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e90";
    let held = "+++\nid = \"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e91\"\nkind = \"fact\"\n+++\nKept.\n";
    fs::write(dir.join(format!("{other}.md")), held).unwrap();

    let file = |id: &str| json!({"path": format!("{id}.md"), "content": format!("+++\nid = \"{id}\"\nkind = \"fact\"\n+++\nNew.\n")});
    let answer = botmemd.ok(
        "POST",
        "/v1/import",
        "scout",
        Some(&json!({"files": [file(broken), file(other)]})),
    );
    assert_eq!(answer["imported"], 0, "{answer}");
    let refused: Vec<&str> = answer["refused"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    assert_eq!(refused, [format!("{broken}.md"), format!("{other}.md")]);
    assert_eq!(
        fs::read_to_string(dir.join(format!("{broken}.md"))).unwrap(),
        "not a memory"
    );
    assert_eq!(
        fs::read_to_string(dir.join(format!("{other}.md"))).unwrap(),
        held
    );
}

#[test]
fn a_duplicate_shows_on_the_call_after_its_conflict_is_resolved() {
    let botmemd = Botmemd::start();
    let dir = botmemd.mind("scout");
    fs::create_dir_all(&dir).unwrap();
    let file = |id: &str, text: &str| format!("+++\nid = \"{id}\"\nkind = \"fact\"\n+++\n{text}\n");
    let shared = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f";
    fs::write(dir.join("c.md"), file(shared, "First.")).unwrap();
    assert_eq!(memories(&botmemd, "/v1/memories").len(), 1);
    fs::write(dir.join("a.md"), file(shared, "Second.")).unwrap();
    assert_eq!(
        memories(&botmemd, "/v1/memories").len(),
        1,
        "a.md is hidden"
    );

    fs::write(
        dir.join("c.md"),
        file("01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e90", "First, moved."),
    )
    .unwrap();
    assert_eq!(memories(&botmemd, "/v1/memories").len(), 2);
}

#[test]
fn an_id_in_both_minds_is_cued_by_the_agents_copy_alone() {
    let botmemd = Botmemd::start();
    let id = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f";
    let file = |text: &str| format!("+++\nid = \"{id}\"\nkind = \"fact\"\n+++\n{text}\n");
    fs::create_dir_all(botmemd.mind("scout")).unwrap();
    fs::write(botmemd.mind("scout").join("a.md"), file("Nothing to see.")).unwrap();
    fs::write(
        botmemd.mind("person").join("p.md"),
        file("The orchard gate sticks."),
    )
    .unwrap();

    let priming = botmemd.prime("scout", &event("orchard"));
    assert_eq!(ids(&priming["cued"]), Vec::<String>::new(), "{priming}");
}

#[test]
fn a_payload_toml_cannot_hold_is_refused() {
    let botmemd = Botmemd::start();
    for payload in [
        json!({"gone": null}),
        json!({"list": [1, null]}),
        json!({"deep": {"gone": null}}),
        json!({"big": 18_446_744_073_709_551_615_u64}),
    ] {
        let (status, answer) = botmemd.call(
            "POST",
            "/v1/memories",
            Some("scout"),
            Some(&json!({"content": "x", "kind": "fact", "payload": payload})),
        );
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("bad_request")),
            "{payload}"
        );
    }
    let id = botmemd.remember(
        "scout",
        &json!({"content": "x", "kind": "fact", "payload": {"n": -9_223_372_036_854_775_808_i64, "f": 1.5}}),
    );
    let read = botmemd.ok("GET", &format!("/v1/memories/{id}"), "scout", None);
    assert_eq!(
        read["payload"],
        json!({"n": -9_223_372_036_854_775_808_i64, "f": 1.5})
    );
}

#[test]
fn a_file_changed_far_in_the_future_is_still_read() {
    let botmemd = Botmemd::start();
    let path = botmemd.mind("person").join("future.md");
    fs::write(&path, "+++\nkind = \"fact\"\n+++\nLater.\n").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_hours(400 * 365 * 24);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(far)
        .unwrap();
    let listed = memories(&botmemd, "/v1/memories?mind=person");
    assert_eq!(listed[0]["content"], "Later.");
}

#[test]
fn a_change_to_the_kept_copy_of_a_duplicate_keeps_it() {
    let botmemd = Botmemd::start();
    let dir = botmemd.mind("scout");
    fs::create_dir_all(&dir).unwrap();
    let id = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f";
    let file = |text: &str| format!("+++\nid = \"{id}\"\nkind = \"fact\"\n+++\n{text}\n");
    fs::write(dir.join("c.md"), file("First.")).unwrap();
    assert_eq!(memories(&botmemd, "/v1/memories")[0]["content"], "First.");
    fs::write(dir.join("a.md"), file("Second.")).unwrap();
    assert_eq!(memories(&botmemd, "/v1/memories")[0]["content"], "First.");

    let path = format!("/v1/memories/{id}");
    let edited = botmemd.ok(
        "PATCH",
        &path,
        "scout",
        Some(&json!({"content": "Edited."})),
    );
    assert_eq!(edited["content"], "Edited.");
    assert_eq!(
        botmemd.ok("GET", &path, "scout", None)["content"],
        "Edited."
    );
}

#[test]
fn a_body_that_is_not_an_object_is_refused() {
    let botmemd = Botmemd::start();
    let id = botmemd.remember("scout", &json!({"content": "Kept.", "kind": "fact"}));
    let path = format!("/v1/memories/{id}");
    for (method, path, body) in [
        ("PATCH", path.as_str(), json!(["rewritten by array"])),
        ("PATCH", path.as_str(), json!([])),
        ("POST", "/v1/memories", json!(["x", "fact"])),
        ("POST", "/v1/prime", json!([null, {"text": "a"}])),
        ("POST", "/v1/import", json!([[["a.md", "x"]]])),
    ] {
        let (status, answer) = botmemd.call(method, path, Some("scout"), Some(&body));
        assert_eq!(status, 400, "{method} {path} {body}: {answer}");
        assert_eq!(
            answer["error"]["message"],
            "The body must be a JSON object."
        );
    }
    assert_eq!(botmemd.ok("GET", &path, "scout", None)["content"], "Kept.");
}

#[test]
fn exporting_and_importing_back_into_the_same_mind_adds_no_copy() {
    let botmemd = Botmemd::start();
    fs::write(
        botmemd.mind("person").join("gate.md"),
        "+++\nkind = \"fact\"\n+++\nThe gate sticks.\n",
    )
    .unwrap();
    let before = memories(&botmemd, "/v1/memories?mind=person");
    assert_eq!(before.len(), 1);

    let export = botmemd.ok("GET", "/v1/export?mind=person", "scout", None);
    botmemd.ok("POST", "/v1/import?mind=person", "scout", Some(&export));
    botmemd.ok("POST", "/v1/import?mind=person", "scout", Some(&export));

    let after = memories(&botmemd, "/v1/memories?mind=person");
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0]["id"], before[0]["id"]);
    assert_eq!(after[0]["recorded_at"], before[0]["recorded_at"]);
}

/// Checks a file's mode, on systems that have modes. On Windows the file
/// has its folder's access list.
fn assert_mode(path: &std::path::Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}
