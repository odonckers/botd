use super::*;
use crate::isolation::{
    Isolation,
    provider::{self as read, request_with_body},
};
use botd_harness::{ProcessLedger, ServerInstanceId};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};

fn request(listener: &TcpListener) -> TcpStream {
    let (stream, body) = request_with_body(listener);
    assert!(body["tools"].is_null() || body["tools"] == json!([]));
    stream
}

fn serve(listener: &TcpListener, ready: tokio::sync::oneshot::Sender<()>) {
    answer(request(listener));
    let mut hanging = request(listener);
    ready.send(()).unwrap();
    assert_eq!(hanging.read(&mut [0]).unwrap_or(1), 0);
}

fn answer(mut stream: TcpStream) {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let item = json!({"type":"message","id":"msg","role":"assistant","content":[{"type":"output_text","text":"Done"}]});
    for event in [
        json!({"type":"response.created","response":{"id":"r","status":"in_progress"}}),
        json!({"type":"response.output_item.added","item":item,"output_index":0}),
        json!({"type":"response.output_text.delta","item_id":"msg","content_index":0,"output_index":0,"delta":"Done"}),
        json!({"type":"response.output_item.done","item":item,"output_index":0}),
        json!({"type":"response.completed","response":{"id":"r","status":"completed","output":[item]}}),
    ] {
        write!(
            stream,
            "event: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap()
        )
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn isolated_chat_streams_and_interrupts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let (ready, pending) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || serve(&listener, ready));
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::offline(ledger.clone(), isolation));
    let mut profile = Profile::launch(restriction.clone()).await.unwrap();
    let native = profile.create(THREAD, true).await.unwrap();
    profile.start(&native, TURN, "fixture").await.unwrap();
    let mut events = Vec::new();
    for _ in 0..4 {
        events.push(
            timeout(Duration::from_secs(8), profile.next())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert!(
        matches!(&events[..],[
        HarnessEvent::TurnStarted{thread:THREAD,turn:TURN},
        HarnessEvent::Delta(Delta{thread:THREAD,turn:TURN,text,..}),
        HarnessEvent::Item{content:HarnessContent::AssistantMessage{text:answer},..},
        HarnessEvent::TurnEnded{outcome:TurnOutcome::Completed,..}
    ] if text=="Done" && answer=="Done"),
        "{events:?}"
    );
    let second = TurnId::from_u128(3);
    profile.start(&native, second, "pending").await.unwrap();
    timeout(Duration::from_secs(8), pending)
        .await
        .unwrap()
        .unwrap();
    profile
        .interrupt(&native, second, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        matches!(profile.next().await.unwrap(),HarnessEvent::TurnStarted{turn,..} if turn==second)
    );
    assert!(
        matches!(profile.next().await.unwrap(),HarnessEvent::TurnEnded{turn,outcome:TurnOutcome::Interrupted,..} if turn==second)
    );
    profile.retire().await;
    server.join().unwrap();
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn persistent_resume_attests_exact_identity_and_policy_after_restart() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::offline(ledger.clone(), isolation));
    let native = seed(&restriction).await;
    let mut profile = Profile::launch(restriction.clone()).await.unwrap();
    let before = profile.id;
    assert_eq!(profile.resume(THREAD, &native).await.unwrap(), native);
    assert_eq!(profile.id, before + 3);
    profile.retire().await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

async fn seed(restriction: &Arc<Restricted>) -> String {
    let mut profile = Profile::launch(restriction.clone()).await.unwrap();
    let native = profile.create(THREAD, false).await.unwrap();
    profile.call("thread/inject_items", json!({
        "threadId":native,
        "items":[{"type":"message","role":"user","content":[{"type":"input_text","text":"fixture"}]}]
    })).await.unwrap();
    profile.retire().await;
    native
}

mod approval;

mod sessions;

mod native_command;

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn history_survives_server_replacement() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::offline(ledger.clone(), isolation));
    let server = std::thread::spawn(move || {
        let (first, body) = request_with_body(&listener);
        assert!(body["input"].to_string().contains("first-history-prompt"));
        answer(first);
        let (second, body) = request_with_body(&listener);
        let input = body["input"].to_string();
        assert!(input.contains("first-history-prompt"));
        assert!(input.contains("Done"));
        assert!(input.contains("next-history-prompt"));
        answer(second);
    });
    let mut native = None;
    for text in ["first-history-prompt", "next-history-prompt"] {
        let mut profile = Profile::launch(restriction.clone()).await.unwrap();
        let id = match native.as_deref() {
            Some(old) => {
                let restored = profile
                    .restore_history(THREAD, old, "offline")
                    .await
                    .unwrap();
                assert_eq!(old, restored);
                restored
            }
            None => profile.create(THREAD, false).await.unwrap(),
        };
        profile.start(&id, TURN, text).await.unwrap();
        timeout(Duration::from_secs(12), async {
            loop {
                if let HarnessEvent::TurnEnded { outcome, .. } = profile.next().await.unwrap() {
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
            }
        })
        .await
        .unwrap();
        native = Some(id);
        profile.retire().await;
        assert_eq!(ledger.entries().unwrap().len(), 0);
    }
    server.join().unwrap();
}
