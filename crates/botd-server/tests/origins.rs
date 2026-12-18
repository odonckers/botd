//! What the server says of who did what: the origin it puts on a change comes
//! from the connection, never from anything a frame says.

mod support;

use botd_domain::ProjectCommand;
use botd_protocol::{
    ActivityAnswer, ActivityFilter, ActivityQuery, ClientFrame, CommandOutcome, RequestBody,
    ResponseBody, ServerFrame,
};
use support::*;
use tokio::net::UnixStream;

/// Runs this test binary as the fake provider when it was started as one.
#[test]
fn fake_provider() {
    support::fake_provider();
}

/// Sends `frame` as JSON after `forge` has added to it whatever a client
/// might, in the frame's length-prefixed form.
async fn send_forged(
    stream: &mut UnixStream,
    frame: &ClientFrame,
    forge: impl FnOnce(&mut serde_json::Value),
) {
    use tokio::io::AsyncWriteExt;
    let mut json = serde_json::to_value(frame).unwrap();
    forge(&mut json);
    let body = serde_json::to_vec(&json).unwrap();
    let mut bytes = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend(body);
    stream.write_all(&bytes).await.unwrap();
    stream.flush().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_author_in_a_request_is_dropped_and_the_daemon_names_the_operator() {
    let server = Running::start().await;
    let mut stream = server.connect().await;
    let forged = serde_json::json!({
        "author": "mallory@evil",
        "via": {"type": "provider"},
        "on_behalf_of": ["mallory@evil"],
    });
    let create = request(
        1,
        RequestBody::ProjectCommand {
            project: PROJECT,
            command_id: command(1),
            command: ProjectCommand::Create {
                title: "demo".to_owned(),
                root: "/srv/demo".to_owned(),
            },
        },
    );
    send_forged(&mut stream, &create, |json| {
        json["origin"] = forged.clone();
        json["body"]["origin"] = forged.clone();
        json["body"]["command"]["origin"] = forged.clone();
        json["body"]["command"]["author"] = "mallory@evil".into();
    })
    .await;
    match recv(&mut stream).await {
        ServerFrame::Response(r) => assert!(
            matches!(
                r.body,
                ResponseBody::Outcome(CommandOutcome::Accepted { .. })
            ),
            "{r:?}"
        ),
        other => panic!("{other:?}"),
    }

    let ask = |id, from: Option<&str>| {
        request(
            id,
            RequestBody::QueryActivity {
                query: ActivityQuery::Filter(Box::new(ActivityFilter {
                    kind: vec!["event.*".to_owned()],
                    from: from.map(|a| a.parse().unwrap()),
                    ..ActivityFilter::default()
                })),
            },
        )
    };
    let rows = |frame: ServerFrame| match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Activity {
                answer: ActivityAnswer::Rows { rows, .. },
            } => rows,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    send(&mut stream, &ask(2, None)).await;
    let all = rows(recv(&mut stream).await);
    assert_eq!(all.len(), 1, "{all:?}");
    let origin = &all[0].origin;
    assert_eq!(origin["via"]["type"], "device", "{origin}");
    assert_eq!(origin["via"]["device"], "local", "{origin}");
    assert_ne!(origin["author"], "mallory@evil", "{origin}");
    assert_eq!(origin["on_behalf_of"], serde_json::json!([]), "{origin}");

    // The filter finds the operator's address, and never the forged one.
    let author = origin["author"].as_str().unwrap().to_owned();
    send(&mut stream, &ask(3, Some(&author))).await;
    assert_eq!(rows(recv(&mut stream).await).len(), 1);
    send(&mut stream, &ask(4, Some("mallory@evil"))).await;
    assert_eq!(rows(recv(&mut stream).await).len(), 0);
    server.stop().await;
}
