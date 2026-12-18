//! The client against the fake memory server on a temporary socket.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    BotName, MemoryAnswer, MemoryCall, MemoryChange, MemoryExport, MemoryFile, MemoryImport,
    MemoryPage, MemoryQuery, MemoryRefusal, Mind,
};

use crate::fake::{ALL_CALLS, FakeMemoryServer};
use crate::{
    Client, Deadlines, Error, Observation, Observer, PrimeEvent, PrimeRequest, Remember, Target,
};

const DEADLINE: Deadlines = Deadlines {
    call: Duration::from_secs(5),
    bulk: Duration::from_secs(5),
};

fn scout() -> BotName {
    BotName::new("scout").unwrap()
}

fn client(socket: &Path) -> Client {
    Client::new(Target::Socket(socket.to_owned()), DEADLINE).unwrap()
}

async fn curate(client: &Client, mind: Mind, call: MemoryCall) -> MemoryAnswer {
    client.curate(&scout(), mind, call).await.unwrap()
}

fn page(answer: MemoryAnswer) -> Vec<String> {
    match answer {
        MemoryAnswer::Page(MemoryPage { memories, .. }) => {
            memories.into_iter().map(|m| m.content).collect()
        }
        other => panic!("not a page: {other:?}"),
    }
}

#[expect(clippy::too_many_lines, reason = "one mind through every call")]
#[tokio::test]
async fn every_curation_call_reaches_the_bots_mind_as_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, ALL_CALLS);
    let seed = fake.insert(
        "scout",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    fake.insert("scout", "episode", "Sent Alice the list.");
    fake.insert("person", "fact", "I prefer short replies.");
    fake.insert("other", "fact", "Not scout's.");
    let client = client(&socket);

    let all = page(curate(&client, Mind::Bot, MemoryCall::List(MemoryQuery::default())).await);
    assert_eq!(
        all,
        [
            "Sent Alice the list.",
            "Owen keeps the seed list in the shared drive."
        ]
    );
    let facts = MemoryQuery {
        kinds: vec!["fact".to_owned()],
        ..MemoryQuery::default()
    };
    assert_eq!(
        page(curate(&client, Mind::Bot, MemoryCall::List(facts)).await).len(),
        1
    );
    let search = MemoryQuery {
        text: Some("Seed list drive".to_owned()),
        ..MemoryQuery::default()
    };
    assert_eq!(
        page(curate(&client, Mind::Bot, MemoryCall::List(search)).await),
        ["Owen keeps the seed list in the shared drive."]
    );
    assert_eq!(
        page(
            curate(
                &client,
                Mind::Person,
                MemoryCall::List(MemoryQuery::default())
            )
            .await
        ),
        ["I prefer short replies."]
    );

    let read = curate(&client, Mind::Bot, MemoryCall::Read { id: seed.id }).await;
    assert_eq!(
        read,
        MemoryAnswer::Memory {
            memory: seed.clone()
        }
    );

    let edit = MemoryCall::Edit {
        id: seed.id,
        change: MemoryChange {
            content: Some("The seed list moved to the wiki.".to_owned()),
            ..MemoryChange::default()
        },
    };
    let MemoryAnswer::Memory { memory } = curate(&client, Mind::Bot, edit).await else {
        panic!("an edit answers with the memory");
    };
    assert_eq!(memory.content, "The seed list moved to the wiki.");

    let MemoryAnswer::Memory { memory } =
        curate(&client, Mind::Bot, MemoryCall::Pin { id: seed.id }).await
    else {
        panic!("a pin answers with the memory");
    };
    assert!(memory.pinned);
    let pinned = MemoryQuery {
        pinned: true,
        ..MemoryQuery::default()
    };
    assert_eq!(
        page(curate(&client, Mind::Bot, MemoryCall::List(pinned)).await),
        ["The seed list moved to the wiki."]
    );
    let MemoryAnswer::Memory { memory } =
        curate(&client, Mind::Bot, MemoryCall::Unpin { id: seed.id }).await
    else {
        panic!("an unpin answers with the memory");
    };
    assert!(!memory.pinned);

    let MemoryAnswer::Exported(MemoryExport { files }) =
        curate(&client, Mind::Bot, MemoryCall::Export).await
    else {
        panic!("an export answers with files");
    };
    assert_eq!(files.len(), 2);

    assert_eq!(
        curate(&client, Mind::Bot, MemoryCall::Forget { id: seed.id }).await,
        MemoryAnswer::Forgotten
    );
    assert_eq!(fake.memories("scout").len(), 1);

    // Importing the export back restores what was forgotten, and replaces
    // the rest in place.
    let mut files = files;
    files.push(MemoryFile {
        path: "notes/draft.md".to_owned(),
        content: "no front matter".to_owned(),
    });
    let imported = curate(&client, Mind::Bot, MemoryCall::Import { files }).await;
    let MemoryAnswer::Imported(MemoryImport { imported, refused }) = imported else {
        panic!("an import answers with what it did");
    };
    assert_eq!(imported, 2);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].path, "notes/draft.md");
    assert_eq!(fake.memories("scout").len(), 2);

    let MemoryAnswer::Capabilities(info) =
        curate(&client, Mind::Bot, MemoryCall::Capabilities).await
    else {
        panic!("capabilities answer with the server");
    };
    assert_eq!(info.calls, ALL_CALLS);

    // Every request but the capabilities named the bot.
    assert!(
        fake.agents()
            .iter()
            .all(|agent| agent.is_empty() || agent == "scout"),
        "{:?}",
        fake.agents()
    );
    assert!(fake.agents().iter().any(|agent| agent == "scout"));
}

#[tokio::test]
async fn a_turn_is_primed_and_remembered_as_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, ALL_CALLS);
    let pinned = fake.insert("scout", "fact", "Always cite the source.");
    let client = client(&socket);
    let scout = scout();
    client
        .curate(&scout, Mind::Bot, MemoryCall::Pin { id: pinned.id })
        .await
        .unwrap();

    let answer = client
        .prime(
            &scout,
            &PrimeRequest {
                channel_id: None,
                event: PrimeEvent {
                    text: "Can you send Alice the seed list?".to_owned(),
                    kind: crate::EventKind::Message,
                    subject_ids: Vec::new(),
                },
                budget: crate::Budget::default(),
                standing_hash: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(answer.standing.items.len(), 1);
    assert_eq!(answer.standing.items[0].id, pinned.id);

    let id = client
        .remember(
            &scout,
            &Remember {
                content: "Sent the list.".to_owned(),
                kind: "episode".to_owned(),
                channel_id: None,
                subject_ids: Vec::new(),
                valid_to: None,
                source_type: Some("conversation".to_owned()),
                payload: Some(serde_json::json!({"prime": answer.decision_id, "cited": ["0193"]})),
            },
        )
        .await
        .unwrap();
    let stored = fake.memories("scout");
    let turn = stored.iter().find(|m| m.id == id).unwrap();
    assert_eq!(turn.kind, "episode");
    assert_eq!(turn.payload["prime"], "d1");
}

#[tokio::test]
async fn a_call_the_capabilities_leave_out_is_unsupported_and_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["list", "read"]);
    let seed = fake.insert("scout", "fact", "Keep me.");
    let client = client(&socket);
    for call in [
        MemoryCall::Pin { id: seed.id },
        MemoryCall::Unpin { id: seed.id },
        MemoryCall::Forget { id: seed.id },
        MemoryCall::Export,
    ] {
        let name = call.capability().unwrap();
        assert_eq!(
            client.curate(&scout(), Mind::Bot, call).await,
            Err(Error::Unsupported {
                call: name.to_owned()
            })
        );
    }
    // Only the capabilities were asked for.
    assert!(fake.agents().iter().all(String::is_empty));
    assert_eq!(fake.memories("scout"), [seed]);

    // A call with no capability check, refused by the server's 501.
    let refused = client
        .remember(
            &scout(),
            &Remember {
                content: "x".to_owned(),
                kind: "episode".to_owned(),
                channel_id: None,
                subject_ids: Vec::new(),
                valid_to: None,
                source_type: None,
                payload: None,
            },
        )
        .await;
    assert!(
        matches!(refused, Err(Error::Unsupported { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_refusal_is_the_servers_answer_with_its_message() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let _fake = FakeMemoryServer::start(&socket, ALL_CALLS);
    let answer = curate(
        &client(&socket),
        Mind::Bot,
        MemoryCall::Read {
            id: botd_domain::MemoryId::from_u128(7),
        },
    )
    .await;
    assert_eq!(
        answer,
        MemoryAnswer::Refused {
            code: MemoryRefusal::NotFound,
            message: "No memory has that id in this mind.".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_server_that_is_not_there_or_does_not_answer_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let nobody = client(&dir.path().join("nobody.sock"));
    let gone = nobody.capabilities().await;
    assert!(matches!(gone, Err(Error::Unavailable(_))), "{gone:?}");

    // A listener that takes the connection and never answers.
    let silent = dir.path().join("silent.sock");
    let _listener = botd_os::endpoint::Listener::bind(&silent).unwrap();
    let deadlines = Deadlines {
        call: Duration::from_millis(200),
        bulk: Duration::from_millis(200),
    };
    let client = Client::new(Target::Socket(silent), deadlines).unwrap();
    let started = tokio::time::Instant::now();
    let late = client.curate(&scout(), Mind::Bot, MemoryCall::Export).await;
    assert!(matches!(late, Err(Error::Unavailable(_))), "{late:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A server that answers its capabilities at once and every other call
/// after `delay`, with `answer`.
fn slow_server(socket: &Path, delay: Duration, answer: &'static str) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut listener = botd_os::endpoint::Listener::bind(socket).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).await.unwrap_or(0) == 1
                {
                    head.push(byte[0]);
                }
                let body = if head.starts_with(b"GET /v1/capabilities ") {
                    r#"{"protocol":"0.1","priming":"0.6-draft","server":{"name":"slow","version":"1"},"calls":["read","export"]}"#
                } else {
                    tokio::time::sleep(delay).await;
                    answer
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
}

#[tokio::test]
async fn export_and_import_get_a_longer_deadline_than_other_calls() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("slow.sock");
    slow_server(&socket, Duration::from_millis(400), r#"{"files":[]}"#);
    let deadlines = Deadlines {
        call: Duration::from_millis(100),
        bulk: Duration::from_secs(5),
    };
    let client = Client::new(Target::Socket(socket), deadlines).unwrap();
    let exported = client.curate(&scout(), Mind::Bot, MemoryCall::Export).await;
    assert_eq!(
        exported,
        Ok(MemoryAnswer::Exported(MemoryExport { files: Vec::new() }))
    );
    let id = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f".parse().unwrap();
    let read = client
        .curate(&scout(), Mind::Bot, MemoryCall::Read { id })
        .await;
    assert!(matches!(read, Err(Error::Unavailable(_))), "{read:?}");
}

#[test]
fn https_and_remote_hosts_are_refused_before_any_call() {
    for url in ["https://memory.example", "http://192.168.1.4:4673"] {
        let target = Target::Http {
            url: url.to_owned(),
            tokens: "/nonexistent".into(),
        };
        assert!(Client::new(target, DEADLINE).is_err(), "{url}");
    }
}

#[tokio::test]
async fn a_tcp_server_needs_the_bots_token_from_an_owner_only_file() {
    let dir = tempfile::tempdir().unwrap();
    let tokens = dir.path().join("memory-tokens.toml");
    // Port 1 on loopback: nothing answers, so a call that gets past the
    // token is unavailable.
    let client = Client::new(
        Target::Http {
            url: "http://127.0.0.1:1".to_owned(),
            tokens: tokens.clone(),
        },
        DEADLINE,
    )
    .unwrap();
    // The capabilities need no token, so the refusal comes from the call.
    let none = client
        .prime(
            &scout(),
            &PrimeRequest {
                channel_id: None,
                event: PrimeEvent {
                    text: "hi".to_owned(),
                    kind: crate::EventKind::Message,
                    subject_ids: Vec::new(),
                },
                budget: crate::Budget::default(),
                standing_hash: None,
            },
        )
        .await;
    assert!(
        matches!(
            &none,
            Err(Error::Refused {
                code: MemoryRefusal::Unauthorized,
                message
            }) if message.ends_with("holds no token for scout")
        ),
        "{none:?}"
    );

    std::fs::write(&tokens, "scout = \"t0ken\"\n").unwrap();
    chmod(&tokens, 0o644);
    // Windows has no modes: the file keeps its folder's owner-only access.
    #[cfg(unix)]
    let open = client
        .remember(
            &scout(),
            &Remember {
                content: "x".to_owned(),
                kind: "episode".to_owned(),
                channel_id: None,
                subject_ids: Vec::new(),
                valid_to: None,
                source_type: None,
                payload: None,
            },
        )
        .await;
    #[cfg(unix)]
    assert!(
        matches!(&open, Err(Error::Unavailable(why)) if why.contains("chmod 600")),
        "{open:?}"
    );

    chmod(&tokens, 0o600);
    let unreachable = client.curate(&scout(), Mind::Bot, MemoryCall::Export).await;
    assert!(
        matches!(&unreachable, Err(Error::Unavailable(why)) if why.contains("127.0.0.1:1")),
        "{unreachable:?}"
    );
}

#[tokio::test]
async fn over_tcp_the_bot_is_named_by_its_bearer_token_under_the_urls_path() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().unwrap();
    let tokens = dir.path().join("memory-tokens.toml");
    std::fs::write(&tokens, "scout = \"t0ken\"\nother = \"nope\"\n").unwrap();
    chmod(&tokens, 0o600);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
        }
        // Read the request's body too: on Windows a socket closed with
        // unread input resets the connection before the reply is read.
        let text = String::from_utf8_lossy(&head).to_lowercase();
        let length: usize = text
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .map_or(0, |v| v.trim().parse().unwrap());
        let mut request = vec![0; length];
        stream.read_exact(&mut request).await.unwrap();
        let body = br#"{"id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"}"#;
        let reply = format!(
            "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        String::from_utf8(head).unwrap().to_lowercase()
    });
    let client = Client::new(
        Target::Http {
            url: format!("http://127.0.0.1:{port}/memory/"),
            tokens,
        },
        DEADLINE,
    )
    .unwrap();
    let id = client
        .remember(
            &scout(),
            &Remember {
                content: "x".to_owned(),
                kind: "episode".to_owned(),
                channel_id: None,
                subject_ids: Vec::new(),
                valid_to: None,
                source_type: None,
                payload: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(id.to_string(), "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f");
    let head = server.await.unwrap();
    assert!(
        head.starts_with("post /memory/v1/memories http/1.1\r\n"),
        "{head}"
    );
    assert!(head.contains("authorization: bearer t0ken\r\n"), "{head}");
    assert!(!head.contains("memory-agent"), "{head}");
}

/// Sets a file's mode, on systems that have modes.
fn chmod(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

#[derive(Debug, Default)]
struct Collected(std::sync::Mutex<Vec<Observation>>);

impl Observer for Collected {
    fn observe(&self, report: Observation) {
        self.0.lock().unwrap().push(report);
    }
}

impl Collected {
    fn take(&self) -> Vec<Observation> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn prime_request(text: &str) -> PrimeRequest {
    PrimeRequest {
        channel_id: None,
        event: PrimeEvent {
            text: text.to_owned(),
            kind: crate::EventKind::Message,
            subject_ids: Vec::new(),
        },
        budget: crate::Budget::default(),
        standing_hash: None,
    }
}

#[tokio::test]
async fn an_observer_sees_each_call_start_and_finish_with_one_id() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, ALL_CALLS);
    fake.insert("scout", "fact", "Always cite the source.");
    let seen = Arc::new(Collected::default());
    let client = client(&socket).observed(seen.clone());

    client
        .prime(&scout(), &prime_request("Send Alice the list"))
        .await
        .unwrap();
    client
        .remember(
            &scout(),
            &Remember {
                content: "Sent the list.".to_owned(),
                kind: "episode".to_owned(),
                channel_id: None,
                subject_ids: Vec::new(),
                valid_to: None,
                source_type: None,
                payload: None,
            },
        )
        .await
        .unwrap();
    curate(&client, Mind::Bot, MemoryCall::Export).await;

    let reports = seen.take();
    let kinds: Vec<(&str, bool)> = reports
        .iter()
        .map(|r| match r {
            Observation::Started { kind, .. } => (kind.as_str(), true),
            Observation::Finished { kind, .. } => (kind.as_str(), false),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("prime", true),
            ("prime", false),
            ("remember", true),
            ("remember", false),
            ("curate", true),
            ("curate", false),
        ]
    );
    let ids: Vec<_> = reports
        .iter()
        .map(|r| match r {
            Observation::Started { call, .. } | Observation::Finished { call, .. } => *call,
        })
        .collect();
    assert_eq!(ids[0], ids[1]);
    assert_eq!(ids[2], ids[3]);
    assert_eq!(ids[4], ids[5]);
    assert_ne!(ids[0], ids[2]);

    let Observation::Started { input, bot, .. } = &reports[0] else {
        panic!()
    };
    assert_eq!(bot, &scout());
    assert_eq!(input["event"]["text"], "Send Alice the list");
    // An export is reported as how many files it holds, not as the mind.
    let Observation::Finished { outcome, .. } = &reports[5] else {
        panic!()
    };
    assert_eq!(outcome.as_ref().unwrap()["answer"], "exported");
}

#[tokio::test]
async fn an_observer_sees_a_call_that_fails_and_a_call_that_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let seen = Arc::new(Collected::default());
    let nobody = client(&dir.path().join("nobody.sock")).observed(seen.clone());
    nobody
        .prime(&scout(), &prime_request("hello"))
        .await
        .unwrap_err();
    let reports = seen.take();
    assert_eq!(reports.len(), 2);
    let Observation::Finished { outcome, .. } = &reports[1] else {
        panic!("{reports:?}")
    };
    let why = outcome.as_ref().unwrap_err();
    assert!(!why.is_empty() && !why.contains("cancelled"), "{why}");

    // A server that never answers, and a caller that gives up first.
    let silent = dir.path().join("silent.sock");
    let _listener = botd_os::endpoint::Listener::bind(&silent).unwrap();
    let patient = Client::new(Target::Socket(silent), DEADLINE)
        .unwrap()
        .observed(seen.clone());
    let abandoned = tokio::time::timeout(
        Duration::from_millis(100),
        patient.prime(&scout(), &prime_request("hello")),
    )
    .await;
    assert!(abandoned.is_err());
    let reports = seen.take();
    assert_eq!(reports.len(), 2);
    let Observation::Finished { outcome, .. } = &reports[1] else {
        panic!("{reports:?}")
    };
    assert!(outcome.as_ref().unwrap_err().contains("cancelled"));
}

#[tokio::test]
async fn a_client_with_no_observer_reports_nothing_and_still_answers() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let _fake = FakeMemoryServer::start(&socket, ALL_CALLS);
    let client = client(&socket);
    client
        .prime(&scout(), &prime_request("hello"))
        .await
        .unwrap();
}
