//! Delegation through the agent endpoint, observed from fresh operator subscriptions.
mod support;

use botd_domain::{ItemContent, ThreadId, ToolKind};
use botd_protocol::{RequestBody, ServerFrame, SnapshotBody, SubscriptionId, Target};
use serde_json::json;
use support::{Running, held_task, recv, request, send, tool};

#[test]
fn fake_harness() {
    support::fake_harness();
}

async fn check_worker(running: &Running, thread: ThreadId, marker: &str, other: &str) {
    let mut client = running.connect().await;
    send(
        &mut client,
        &request(
            1,
            RequestBody::Subscribe {
                subscription: SubscriptionId(1),
                target: Target::Thread { thread },
                after: None,
            },
        ),
    )
    .await;
    let snapshot = loop {
        match recv(&mut client).await {
            ServerFrame::Response(_) => {}
            ServerFrame::Snapshot(s) => break s,
            _ => panic!("expected a worker snapshot"),
        }
    };
    let SnapshotBody::Thread(body) = snapshot.body else {
        panic!("expected a thread")
    };
    let worker = body.stream.thread().unwrap();
    assert_eq!(worker.id(), thread);
    assert_eq!(worker.tools().iter().collect::<Vec<_>>(), [ToolKind::Read]);
    let prompts: Vec<_> = worker
        .items()
        .iter()
        .filter_map(|item| match item.content() {
            ItemContent::UserMessage(m) => Some(m.text.as_str()),
            ItemContent::Harness(_) => None,
        })
        .collect();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(marker));
    assert!(!prompts[0].contains(other));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn siblings_keep_separate_prompts_and_a_child_cannot_expand_its_tools() {
    let running = Running::start_with_held_sessions().await;
    let dir = running.paths.dir(botd_config::Dir::Config).join("presets");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, tools) in [("reader", "'read'"), ("writer", "'read', 'edit'")] {
        std::fs::write(
            dir.join(format!("{name}.toml")),
            format!("instructions = 'Review the fixture.'\ntools = [{tools}]\n"),
        )
        .unwrap();
    }
    let (task, bot) = held_task(&running).await;
    let mut ids = Vec::new();
    for prompt in ["Orchard notes", "Harbour notes"] {
        let (refused, reply) = tool(
            &bot,
            "start_worker",
            json!({"task": task, "prompt": prompt, "preset": "reader"}),
        )
        .await;
        assert!(!refused, "{reply}");
        ids.push(serde_json::from_value::<ThreadId>(reply["thread"].clone()).unwrap());
    }
    assert_ne!(ids[0], ids[1]);
    let grants = running.granted(3).await;
    for id in &ids {
        let child = grants.iter().find(|g| g.thread == *id).unwrap();
        let (refused, reason) = tool(
            child,
            "start_worker",
            json!({"prompt": "Review another note.", "preset": "writer"}),
        )
        .await;
        assert!(
            refused
                && reason
                    .as_str()
                    .is_some_and(|s| s.contains("Edit") && s.contains("does not have")),
            "{reason}"
        );
    }
    check_worker(&running, ids[0], "Orchard notes", "Harbour notes").await;
    check_worker(&running, ids[1], "Harbour notes", "Orchard notes").await;
    running.stop().await;
}
