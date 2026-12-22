//! Exercise live delivery and replay through the real wire hub with a
//! disposable database containing historical events from a peer.
mod support;

use botd_domain::{
    Address, DaemonName, Event, Identity, ProjectCommand, Sequence, ThreadEvent, ThreadId,
    ThreadRole, ThreadSpec,
};
use botd_protocol::{ErrorCode, RequestBody, ServerFrame, SubscriptionId, Target};
use support::{PROJECT, Running, command, recv, request, send};

const THREAD: ThreadId = ThreadId::from_u128(711);
const SUB: SubscriptionId = SubscriptionId(12);

fn subscribe(after: Option<Sequence>) -> RequestBody {
    RequestBody::Subscribe {
        subscription: SUB,
        target: Target::Thread { thread: THREAD },
        after,
    }
}

fn append(server: &Running, version: u64, event: ThreadEvent, foreign: bool) {
    append_on(server, THREAD, version, event, foreign);
}

fn append_on(server: &Running, thread: ThreadId, version: u64, event: ThreadEvent, foreign: bool) {
    let local = Identity::new(DaemonName::new("nas").unwrap(), "owner");
    let remote = DaemonName::new("mac").unwrap();
    let origin = if foreign {
        local.daemon_origin(&[
            Address::new("ana", &remote).unwrap(),
            Address::new("chief", &remote).unwrap(),
        ])
    } else {
        local.local_origin()
    };
    let event = Event::Thread { thread, event };
    let payload = event.encode().unwrap();
    let kind = payload["type"].as_str().unwrap();
    let stream = event.stream();
    let command = command(u128::from(version) + if thread == THREAD { 100 } else { 200 });
    let schema = botd_domain::EVENT_SCHEMA_VERSION;
    let origin = serde_json::to_string(&origin).unwrap();
    let db = server.database().unwrap().session();
    db.execute(&format!("BEGIN;
        LOCK TABLE botd_write_lock IN EXCLUSIVE MODE;
        INSERT INTO events (sequence, stream, version, command_id, recorded_at, schema_version, type, payload, origin)
        SELECT coalesce(max(sequence),0)+1, '{stream}', {version}, '{command}', 1, {schema}, '{kind}', $body${payload}$body$, $body${origin}$body$::jsonb FROM events;
        INSERT INTO command_receipts (command_id, stream, recorded_at, first_sequence, end_sequence)
        SELECT command_id, stream, recorded_at, sequence, sequence+1 FROM events WHERE command_id='{command}';
        COMMIT;"));
}

async fn denied(server: &Running) {
    let mut client = server.connect().await;
    let snapshot = support::shell_snapshot(&mut client, 999).await;
    let encoded = serde_json::to_string(&snapshot).unwrap();
    assert!(!encoded.contains("private peer context"));
    assert!(!encoded.contains("later local event"));
    for body in [
        RequestBody::InspectTurn { thread: THREAD },
        RequestBody::ItemOutput {
            thread: THREAD,
            item: botd_domain::ItemId::from_u128(22),
        },
        RequestBody::ThreadCommand {
            thread: THREAD,
            command_id: command(44),
            command: botd_domain::ThreadCommand::Rename {
                title: "forbidden".into(),
            },
        },
    ] {
        send(&mut client, &request(9, body)).await;
        assert!(
            matches!(recv(&mut client).await, ServerFrame::Error(e) if e.code == ErrorCode::Forbidden)
        );
    }
    for after in [None, Some(Sequence(1)), Some(Sequence(u64::MAX))] {
        send(&mut client, &request(10, subscribe(after))).await;
        let frame = recv(&mut client).await;
        assert!(
            matches!(frame, ServerFrame::Error(ref e) if e.code == ErrorCode::Forbidden),
            "{frame:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_history_is_withheld_on_live_delivery_resume_and_restart() {
    let server = Running::start().await;
    append(
        &server,
        1,
        ThreadEvent::ThreadCreated {
            spec: ThreadSpec::for_test(),
            role: ThreadRole::Session,
        },
        false,
    );
    let server = server.restart().await;
    let mut client = server.connect().await;
    send(&mut client, &request(1, subscribe(None))).await;
    let mut subscribed = false;
    let mut snapshot = false;
    while !subscribed || !snapshot {
        match recv(&mut client).await {
            ServerFrame::Snapshot(_) => snapshot = true,
            ServerFrame::Response(_) => subscribed = true,
            frame => panic!("unexpected initial frame {frame:?}"),
        }
    }
    append(
        &server,
        2,
        ThreadEvent::ThreadRenamed {
            title: "private peer context".into(),
        },
        true,
    );
    append(
        &server,
        3,
        ThreadEvent::ThreadRenamed {
            title: "later local event".into(),
        },
        false,
    );
    // An ordinary committed command makes the running hub catch up the gap.
    send(
        &mut client,
        &request(
            2,
            RequestBody::ProjectCommand {
                project: PROJECT,
                command_id: command(1),
                command: ProjectCommand::Create {
                    title: "public".into(),
                    root: "/srv/demo".into(),
                },
            },
        ),
    )
    .await;
    let mut response = false;
    let mut resync = false;
    while !response || !resync {
        match recv(&mut client).await {
            ServerFrame::Response(_) => response = true,
            ServerFrame::Resync(r) if r.subscription == SUB => resync = true,
            frame => panic!("unexpected delivery {frame:?}"),
        }
    }
    denied(&server).await;
    drop(client);
    let server = server.restart().await;
    denied(&server).await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notifier_receives_the_local_question_only() {
    let server = Running::start().await;
    let other = ThreadId::from_u128(712);
    for thread in [THREAD, other] {
        append_on(
            &server,
            thread,
            1,
            ThreadEvent::ThreadCreated {
                spec: ThreadSpec::for_test(),
                role: ThreadRole::Session,
            },
            false,
        );
    }
    let server = server.restart().await;
    let mut hook = server.connect().await;
    send(
        &mut hook,
        &request(1, RequestBody::RegisterNotifier { events: None }),
    )
    .await;
    assert!(matches!(recv(&mut hook).await, ServerFrame::Response(_)));
    for (id, thread, question, foreign) in [
        (1, THREAD, "private peer question", true),
        (2, other, "public local question", false),
    ] {
        append_on(
            &server,
            thread,
            2,
            ThreadEvent::DecisionRaised {
                decision: botd_domain::DecisionId::from_u128(id),
                kind: botd_domain::DecisionKind::Question,
                task: None,
                question: question.into(),
                options: vec![],
            },
            foreign,
        );
    }
    let mut client = server.connect().await;
    send(
        &mut client,
        &request(
            2,
            RequestBody::ProjectCommand {
                project: PROJECT,
                command_id: command(1),
                command: ProjectCommand::Create {
                    title: "public".into(),
                    root: "/srv/demo".into(),
                },
            },
        ),
    )
    .await;
    assert!(matches!(recv(&mut client).await, ServerFrame::Response(_)));
    let ServerFrame::Notification(notice) = recv(&mut hook).await else {
        panic!("expected a notification")
    };
    assert_eq!(
        notice.notification.ask.unwrap().question(),
        "public local question"
    );
    let snapshot = support::shell_snapshot(&mut client, 20).await;
    let text = serde_json::to_string(&snapshot).unwrap();
    assert!(!text.contains("private peer question"));
    assert!(text.contains("public local question"));
    server.stop().await;
}
