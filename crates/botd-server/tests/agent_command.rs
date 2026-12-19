//! `agent_command` over the wire: a request only an agent of a bot may send.

mod support;

use botd_protocol::{ErrorCode, RequestBody, ServerFrame};
use serde_json::json;
use support::*;

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_runs_no_command_of_a_bots_agent() {
    let server = Running::start().await;
    for (tool, arguments) in [
        ("start_session", json!({"project": "/tmp", "prompt": "Go."})),
        ("list_sessions", json!({})),
        ("configure", json!({})),
    ] {
        let request = RequestBody::AgentCommand {
            tool: tool.to_owned(),
            arguments,
        };
        match ask(&server, request).await {
            ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::Forbidden, "{tool}: {e:?}"),
            other => panic!("{tool}: {other:?}"),
        }
    }
    server.stop().await;
}
