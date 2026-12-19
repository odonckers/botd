//! Notifications on the wire: who is told, in what order, and what leaves
//! the daemon.

mod support;

use std::path::Path;
use std::time::Duration;

use botd_engine::testing::TestDatabase;
use botd_protocol::{
    ActivityAnswer, ActivityFilter, ActivityQuery, ErrorCode, Notification, NotifiedEvent,
    Presence, RequestBody, ResponseBody, ServerFrame,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// Runs this test binary as the fake harness when it was started as one.
#[test]
fn fake_harness() {
    support::fake_harness();
}

/// A server whose fake holds sessions open, with these settings.
async fn held_with(flags: &[String]) -> Running {
    let db = TestDatabase::new();
    let (dir, paths, config) = setup(Some(&db), flags);
    Running::boot(dir, Some(db), paths, &config, Harness::Held).await
}

/// A `command` notifier that writes its standard input to a file of its own
/// in `dir`.
fn to_file(file: &Path) -> String {
    format!(
        "{{ kind = \"command\", command = [\"sh\", \"-c\", \"cat > '{}'/$$.json\"] }}",
        file.display()
    )
}

fn notifiers(entries: &[String]) -> String {
    format!("notify.notifiers=[{}]", entries.join(", "))
}

/// The next response on `stream`, past any notification.
async fn response(stream: &mut UnixStream) -> ResponseBody {
    loop {
        match recv(stream).await {
            ServerFrame::Response(r) => return r.body,
            ServerFrame::Notification(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

async fn report(stream: &mut UnixStream, presence: Presence) {
    report_viewing(stream, presence, None).await;
}

async fn report_viewing(
    stream: &mut UnixStream,
    presence: Presence,
    viewing: Option<botd_domain::ThreadId>,
) {
    send(
        stream,
        &request(1, RequestBody::ReportPresence { presence, viewing }),
    )
    .await;
    assert_eq!(response(stream).await, ResponseBody::PresenceReported);
}

/// The bot's thread raises a decision on its task.
async fn raise(bot: &Granted, task: botd_domain::TaskId, question: &str) {
    let (refused, said) = tool(
        bot,
        "raise_decision",
        serde_json::json!({"question": question, "options": ["yes", "no"], "task": task}),
    )
    .await;
    assert!(!refused, "{said}");
}

/// The next notification on `stream` that asks `question`. Others are
/// skipped: a bot that cannot reach its memory raises a decision of its own.
async fn notification(stream: &mut UnixStream, question: &str) -> Notification {
    let until = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut skipped = Vec::new();
    loop {
        let Ok(frame) = tokio::time::timeout_at(until, recv(stream)).await else {
            panic!("no notification asked {question:?}; skipped {skipped:?}");
        };
        match frame {
            ServerFrame::Notification(n) => {
                if n.notification
                    .ask
                    .as_ref()
                    .is_some_and(|a| a.question() == question)
                {
                    return n.notification;
                }
                skipped.push(n.notification.title);
            }
            other => panic!("{other:?}"),
        }
    }
}

/// What the notifiers wrote to `dir`, a file each.
fn lines(dir: &Path) -> Vec<serde_json::Value> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| std::fs::read_to_string(entry.unwrap().path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect()
}

/// Whether `file` holds a notification that asks `question`.
fn asked(file: &Path, question: &str) -> Option<serde_json::Value> {
    lines(file)
        .into_iter()
        .find(|n| n["ask"]["question"] == question)
}

/// Waits for `file` to hold the notification that asks `question`.
async fn written(file: &Path, question: &str) -> serde_json::Value {
    for _ in 0..300 {
        if let Some(found) = asked(file, question) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} never held {question:?}", file.display());
}

/// The `notify.*` rows about `question` now.
async fn notify_rows(running: &Running, question: &str) -> Vec<botd_domain::ActivityRow> {
    let mut client = running.connect().await;
    let query = ActivityQuery::Filter(Box::new(ActivityFilter {
        kind: vec!["notify.*".to_owned()],
        ..ActivityFilter::default()
    }));
    send(
        &mut client,
        &request(2, RequestBody::QueryActivity { query }),
    )
    .await;
    let mut rows = match recv(&mut client).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Activity {
                answer: ActivityAnswer::Rows { rows, .. },
            } => rows,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    rows.retain(|r| r.summary.contains(question));
    rows
}

/// The `notify.*` rows about `question`, once there are `count` of them.
async fn log(running: &Running, question: &str, count: usize) -> Vec<botd_domain::ActivityRow> {
    for _ in 0..300 {
        let rows = notify_rows(running, question).await;
        if rows.len() >= count {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the log never held {count} notify steps about {question:?}");
}

/// That no notification asking `question` arrives within a moment.
async fn silent(stream: &mut UnixStream, question: &str) {
    let until = tokio::time::Instant::now() + Duration::from_millis(700);
    while let Ok(frame) = tokio::time::timeout_at(until, recv(stream)).await {
        if let ServerFrame::Notification(n) = frame {
            assert!(
                n.notification
                    .ask
                    .as_ref()
                    .is_none_or(|a| a.question() != question),
                "{n:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_front_end_in_use_is_told_and_no_notifier_runs() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().to_owned();
    let running = held_with(&[notifiers(&[to_file(&file)])]).await;
    let (task, bot) = held_task(&running).await;

    let mut using = running.connect().await;
    report(&mut using, Presence::Focused).await;
    let mut away = running.connect().await;
    report(&mut away, Presence::Background).await;

    raise(&bot, task, "Ship it?").await;
    let n = notification(&mut using, "Ship it?").await;
    assert_eq!(n.event, NotifiedEvent::Decision);
    let ask = serde_json::to_value(&n.ask).unwrap();
    assert_eq!(ask["question"], "Ship it?");
    assert_eq!(ask["choices"], serde_json::json!(["yes", "no"]));
    assert_eq!(ask["kind"], "decision");
    assert_eq!(n.task, Some(task));

    // The one in the background hears nothing, and no notifier ran.
    silent(&mut away, "Ship it?").await;
    assert!(asked(&file, "Ship it?").is_none());
    let rows = log(&running, "Ship it?", 1).await;
    assert_eq!(rows[0].kind, "notify.sent");
    assert!(rows[0].summary.contains("front_end"), "{}", rows[0].summary);

    // No token reaches a notification, a log row or the wire.
    let wire = serde_json::to_string(&n).unwrap();
    assert!(!wire.contains(&bot.token), "{wire}");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_front_end_in_use_the_command_notifier_gets_json_and_no_token() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().to_owned();
    let running = held_with(&[notifiers(&[to_file(&file)])]).await;
    let (task, bot) = held_task(&running).await;

    let mut away = running.connect().await;
    report(&mut away, Presence::Background).await;
    raise(&bot, task, "Ship it?").await;

    let json = written(&file, "Ship it?").await;
    assert_eq!(json["event"], "decision");
    assert_eq!(json["ask"]["question"], "Ship it?");
    assert!(json["ask"]["id"].is_string());
    assert!(!json.to_string().contains(&bot.token), "{json}");
    silent(&mut away, "Ship it?").await;
    let rows = log(&running, "Ship it?", 1).await;
    assert_eq!(rows[0].kind, "notify.sent");
    assert!(rows[0].summary.contains("command"), "{}", rows[0].summary);
    assert!(!serde_json::to_string(&rows).unwrap().contains(&bot.token));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn notifiers_are_tried_in_order_and_each_takes_only_its_events() {
    let out = tempfile::tempdir().unwrap();
    let (first, third) = (out.path().join("first"), out.path().join("third"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&third).unwrap();
    // The first only wants failures, the second fails, the third takes it.
    let skipped = format!(
        "{{ kind = \"command\", events = [\"task_failed\"], command = [\"sh\", \"-c\", \"cat > '{}'/$$.json\"] }}",
        first.display()
    );
    let failing = "{ kind = \"command\", command = [\"sh\", \"-c\", \"exit 3\"] }".to_owned();
    let running = held_with(&[notifiers(&[skipped, failing, to_file(&third)])]).await;
    let (task, bot) = held_task(&running).await;
    raise(&bot, task, "Which way?").await;

    written(&third, "Which way?").await;
    assert!(asked(&first, "Which way?").is_none());
    let rows = log(&running, "Which way?", 2).await;
    let kinds: Vec<_> = rows.iter().map(|r| r.kind.as_str()).collect();
    assert!(
        kinds.contains(&"notify.failed") && kinds.contains(&"notify.sent"),
        "{kinds:?}"
    );
    let failed = rows.iter().find(|r| r.kind == "notify.failed").unwrap();
    assert!(
        failed.summary.contains("command notifier failed"),
        "{}",
        failed.summary
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_failing_notifier_said_is_not_in_the_activity_log() {
    let failing =
        "{ kind = \"command\", command = [\"sh\", \"-c\", \"echo LEAKED-TEXT >&2; exit 3\"] }";
    let running = held_with(&[notifiers(&[failing.to_owned()])]).await;
    let (task, bot) = held_task(&running).await;
    raise(&bot, task, "Quiet?").await;
    let rows = log(&running, "Quiet?", 1).await;
    assert_eq!(rows[0].kind, "notify.failed");
    let shown = serde_json::to_string(&rows).unwrap();
    assert!(!shown.contains("LEAKED-TEXT"), "{shown}");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_notifiers_only_front_ends_are_told_and_nothing_is_recorded() {
    let running = held_with(&[notifiers(&[])]).await;
    let (task, bot) = held_task(&running).await;
    let mut away = running.connect().await;
    report(&mut away, Presence::Background).await;
    raise(&bot, task, "Anyone?").await;
    silent(&mut away, "Anyone?").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(notify_rows(&running, "Anyone?").await.len(), 0);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_from_before_a_start_is_not_notified_again() {
    // Silent while it is raised, and a default `system` notifier after.
    let running = held_with(&[notifiers(&[])]).await;
    let (task, bot) = held_task(&running).await;
    raise(&bot, task, "Old news?").await;
    let running = running.restart().await;
    // The start folds the log before anyone connects, so a replay would
    // have reached the default `system` notifier by now.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(notify_rows(&running, "Old news?").await.len(), 0);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_front_end_that_shows_the_thread_is_not_told_and_nothing_is_chased() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().to_owned();
    let running = held_with(&[notifiers(&[to_file(&file)])]).await;
    let (task, bot) = held_task(&running).await;
    let mut watching = running.connect().await;
    report_viewing(&mut watching, Presence::Focused, Some(bot.thread)).await;
    raise(&bot, task, "Here?").await;
    silent(&mut watching, "Here?").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(asked(&file, "Here?").is_none());
    assert_eq!(notify_rows(&running, "Here?").await.len(), 0);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registered_notifier_takes_it_before_the_configured_ones() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().to_owned();
    let running = held_with(&[notifiers(&[to_file(&file)])]).await;
    let (task, bot) = held_task(&running).await;

    let mut hook = running.connect().await;
    send(
        &mut hook,
        &request(1, RequestBody::RegisterNotifier { events: None }),
    )
    .await;
    assert_eq!(response(&mut hook).await, ResponseBody::NotifierRegistered);
    raise(&bot, task, "Now?").await;
    assert_eq!(
        notification(&mut hook, "Now?").await.event,
        NotifiedEvent::Decision
    );
    assert!(asked(&file, "Now?").is_none());
    let rows = log(&running, "Now?", 1).await;
    assert!(
        rows[0].summary.contains("registered"),
        "{}",
        rows[0].summary
    );

    // Once it unregisters, the configured notifier runs.
    send(&mut hook, &request(2, RequestBody::UnregisterNotifier)).await;
    assert_eq!(
        response(&mut hook).await,
        ResponseBody::NotifierUnregistered
    );
    raise(&bot, task, "And now?").await;
    written(&file, "And now?").await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_lapses_into_idle_after_idle_after() {
    let out = tempfile::tempdir().unwrap();
    let file = out.path().to_owned();
    let running = held_with(&[
        "notify.idle_after=\"1s\"".to_owned(),
        notifiers(&[to_file(&file)]),
    ])
    .await;
    let (task, bot) = held_task(&running).await;

    let mut using = running.connect().await;
    report(&mut using, Presence::Focused).await;
    tokio::time::sleep(Duration::from_millis(1600)).await;
    raise(&bot, task, "Still there?").await;
    written(&file, "Still there?").await;
    silent(&mut using, "Still there?").await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_webhook_can_be_verified() {
    let out = tempfile::tempdir().unwrap();
    let secret = out.path().join("secret");
    std::fs::write(&secret, "hunter2-not-real\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = std::sync::Arc::clone(&received);
    tokio::spawn(async move {
        loop {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = conn.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length: ")
                                .map(str::to_owned)
                        })
                        .unwrap()
                        .parse()
                        .unwrap();
                    if body.len() >= length {
                        break;
                    }
                }
            }
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            seen.lock().unwrap().push(String::from_utf8(got).unwrap());
        }
    });
    let hook = format!(
        "{{ kind = \"webhook\", url = \"http://127.0.0.1:{port}/hook\", secret = \"{}\" }}",
        secret.display()
    );
    let running = held_with(&[notifiers(&[hook])]).await;
    let (task, bot) = held_task(&running).await;
    raise(&bot, task, "Sign this?").await;

    let mut request_text = None;
    for _ in 0..300 {
        request_text = received
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.contains("Sign this?"))
            .cloned();
        if request_text.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let request_text = request_text.expect("the webhook was called");
    let (head, body) = request_text.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("POST /hook "), "{head}");
    let header = head
        .lines()
        .find_map(|l| {
            l.to_lowercase()
                .starts_with("x-botd-signature: ")
                .then(|| l.split_once(": ").unwrap().1.to_owned())
        })
        .expect("a signature");
    let mut mac = Hmac::<Sha256>::new_from_slice(b"hunter2-not-real").unwrap();
    mac.update(body.as_bytes());
    let expected = mac
        .finalize()
        .into_bytes()
        .iter()
        .fold(String::new(), |mut hex, b| {
            use std::fmt::Write as _;
            write!(hex, "{b:02x}").unwrap();
            hex
        });
    assert_eq!(header, format!("sha256={expected}"));
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["ask"]["question"], "Sign this?");
    assert!(!body.contains(&bot.token) && !body.contains("hunter2"));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_has_no_presence_tool_and_an_unknown_presence_is_malformed() {
    let running = held_with(&[]).await;
    let (_, bot) = held_task(&running).await;
    // An agent reaches botd through its tool endpoint, which has no such tool.
    let names = tool_names(&bot).await;
    assert!(
        !names
            .iter()
            .any(|n| n.contains("presence") || n.contains("notifier"))
    );

    // An unknown presence value is a request that does not parse, not a
    // front end in use.
    let mut stream = running.connect().await;
    let mut frame = serde_json::to_value(request(
        3,
        RequestBody::ReportPresence {
            presence: Presence::Focused,
            viewing: None,
        },
    ))
    .unwrap();
    frame["body"]["presence"] = "elsewhere".into();
    let body = serde_json::to_vec(&frame).unwrap();
    let mut bytes = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend(body);
    stream.write_all(&bytes).await.unwrap();
    assert_eq!(error_code(&recv(&mut stream).await), ErrorCode::Malformed);
    running.stop().await;
}
