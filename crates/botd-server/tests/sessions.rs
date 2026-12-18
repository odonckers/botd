//! `sessions` over the wire: a request only an agent of a bot may send.

mod support;

use botd_domain::SessionCall;
use botd_protocol::{ErrorCode, RequestBody, ServerFrame};
use support::*;

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_opens_sessions_with_a_thread_command_and_not_this_request() {
    let server = Running::start().await;
    for call in [
        SessionCall::List,
        SessionCall::Start {
            project: "/tmp".to_owned(),
            title: None,
            prompt: "Go.".to_owned(),
        },
    ] {
        match ask(&server, RequestBody::Sessions { call }).await {
            ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::Forbidden, "{e:?}"),
            other => panic!("{other:?}"),
        }
    }
    server.stop().await;
}
