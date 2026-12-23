//! A real approval request. No command receives an affirmative answer.
use super::*;
use botd_harness::domain::{RequestAnswer, RequestDetails};

fn request_command(listener: &TcpListener) {
    let (mut stream, body) = request_with_body(listener);
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "exec_command")
    );
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let item = json!({"type":"function_call","name":"exec_command","id":"fc_1","call_id":"call_1",
        "arguments":json!({"cmd":"printf review-only"}).to_string()});
    for event in [
        json!({"type":"response.created","response":{"id":"r","status":"in_progress"}}),
        json!({"type":"response.output_item.added","item":item,"output_index":0}),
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
async fn cancel_a_native_review_in_a_pinned_workspace() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::review_fixture(ledger.clone(), isolation));
    let mut profile = Profile::launch(restriction.clone()).await.unwrap();
    let native = profile.create(THREAD, false).await.unwrap();
    let server = std::thread::spawn(move || request_command(&listener));
    profile.start(&native, TURN, "fixture").await.unwrap();
    assert!(matches!(
        profile.next().await.unwrap(),
        HarnessEvent::TurnStarted {
            thread: THREAD,
            turn: TURN
        }
    ));
    let event = timeout(Duration::from_secs(8), profile.next())
        .await
        .unwrap()
        .unwrap();
    let HarnessEvent::RequestOpened {
        thread: THREAD,
        turn: TURN,
        request,
        details: RequestDetails::Approval {
            summary, options, ..
        },
    } = event
    else {
        panic!("missing command prompt: {event:?}");
    };
    assert!(summary.contains("review-only") && summary.contains(restriction.home()));
    assert!(options.iter().any(|opt| opt.id == "cancel"));
    profile
        .answer_command(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "cancel".into(),
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(profile.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request:id,..} if id == request)
    );
    assert!(matches!(
        profile.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: THREAD,
            turn: TURN,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    profile.retire().await;
    server.join().unwrap();
    assert_eq!(ledger.entries().unwrap().len(), 0);
}

#[tokio::test]
#[ignore = "requires pinned macOS Codex and sandbox-exec"]
async fn resume_requires_the_same_command_home() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let isolation = Isolation::new(listener.local_addr().unwrap().port()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::review_fixture(ledger.clone(), isolation));
    let native = seed(&restriction).await;
    let mut profile = Profile::launch(restriction.clone()).await.unwrap();
    let before = profile.id;
    assert_eq!(profile.resume(THREAD, &native).await.unwrap(), native);
    assert_eq!(profile.id, before + 1);
    profile.retire().await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
}
