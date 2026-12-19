//! Frames on a byte stream.

use botd_protocol::codec::{self, Decoded, FrameError};
use botd_protocol::{
    CallId, ClientFrame, ClientHello, ErrorCode, MAX_FRAME, RequestBody, RequestFrame, ServerFrame,
    SubscriptionId, Target,
};

#[tokio::test]
async fn frames_round_trip_across_split_reads() {
    let frames = vec![
        ClientFrame::Hello(ClientHello {
            protocol: 1,
            client: "test".to_owned(),
            token: None,
            pair: None,
        }),
        ClientFrame::Request(RequestFrame {
            id: CallId(7),
            body: RequestBody::Subscribe {
                subscription: SubscriptionId(1),
                target: Target::Shell,
                after: None,
            },
        }),
        ClientFrame::Heartbeat,
    ];
    let mut bytes = Vec::new();
    for frame in &frames {
        bytes.extend(codec::encode(frame).unwrap());
    }
    // A reader that hands out three bytes at a time.
    let (mut tx, mut rx) = tokio::io::duplex(3);
    let writer = tokio::spawn(async move {
        tokio::io::AsyncWriteExt::write_all(&mut tx, &bytes)
            .await
            .unwrap();
    });
    let mut read = Vec::new();
    while let Some(frame) = codec::read::<ClientFrame>(&mut rx).await.unwrap() {
        read.push(frame);
    }
    writer.await.unwrap();
    let expected: Vec<_> = frames.into_iter().map(Decoded::Frame).collect();
    assert_eq!(read, expected);
}

#[test]
fn the_wire_form_is_a_length_and_a_tagged_object() {
    let bytes = codec::encode(&ClientFrame::Heartbeat).unwrap();
    assert_eq!(&bytes[..4], &[0, 0, 0, 20]);
    assert_eq!(&bytes[4..], br#"{"type":"heartbeat"}"#);
}

#[test]
fn an_unknown_type_is_reported_for_skipping_and_unknown_fields_are_ignored() {
    let unknown = codec::decode::<ServerFrame>(br#"{"type":"teleport","to":"mars"}"#).unwrap();
    assert_eq!(unknown, Decoded::Unknown("teleport".to_owned()));
    let extra = codec::decode::<ServerFrame>(br#"{"type":"heartbeat","added_later":1}"#).unwrap();
    assert_eq!(extra, Decoded::Frame(ServerFrame::Heartbeat));
}

#[test]
fn a_known_type_that_does_not_fit_is_malformed() {
    let bad = codec::decode::<ClientFrame>(br#"{"type":"hello","protocol":"one"}"#);
    assert!(matches!(bad, Err(FrameError::Malformed(_))), "{bad:?}");
    let untyped = codec::decode::<ClientFrame>(br#"{"protocol":1}"#);
    assert!(
        matches!(untyped, Err(FrameError::Malformed(_))),
        "{untyped:?}"
    );
}

#[tokio::test]
async fn a_frame_over_the_limit_is_refused_before_it_is_read() {
    let mut bytes = (MAX_FRAME + 1).to_be_bytes().to_vec();
    bytes.extend(b"{}");
    let read = codec::read::<ClientFrame>(&mut bytes.as_slice()).await;
    assert!(
        matches!(read, Err(FrameError::TooLarge(n)) if n == MAX_FRAME + 1),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_reader_can_set_a_lower_limit() {
    let frame = codec::encode(&ClientFrame::Heartbeat).unwrap();
    let len = u32::try_from(frame.len() - 4).unwrap();
    let fits = codec::read_limited::<ClientFrame>(&mut frame.as_slice(), len).await;
    assert!(
        matches!(fits, Ok(Some(Decoded::Frame(ClientFrame::Heartbeat)))),
        "{fits:?}"
    );
    let over = codec::read_limited::<ClientFrame>(&mut frame.as_slice(), len - 1).await;
    assert!(
        matches!(over, Err(FrameError::TooLarge(n)) if n == len),
        "{over:?}"
    );
}

#[test]
fn values_a_newer_server_adds_inside_a_frame_decode() {
    let frames = [
        r#"{"type":"error","id":1,"code":"rate_limited","message":"x"}"#,
        r#"{"type":"resync","subscription":1,"reason":"log_compacted"}"#,
        r#"{"type":"event","subscription":1,"sequence":2,"previous":1,"body":{"kind":"shell","changes":[{"kind":"notice_posted","notice":{}}]}}"#,
        r#"{"type":"hello","protocol":1,"server":"s","log_id":"0190a000-0000-7000-8000-000000000000","role":"device_admin","heartbeat_ms":10000}"#,
    ];
    for json in frames {
        let decoded = codec::decode::<ServerFrame>(json.as_bytes());
        assert!(
            matches!(decoded, Ok(Decoded::Frame(_))),
            "{json}: {decoded:?}"
        );
    }
    let Ok(Decoded::Frame(ServerFrame::Event(event))) =
        codec::decode::<ServerFrame>(frames[2].as_bytes())
    else {
        unreachable!()
    };
    let botd_protocol::EventBody::Shell(shell) = event.body else {
        panic!("a shell event")
    };
    assert_eq!(shell.changes, [botd_protocol::ShellChange::Unknown]);
}

#[test]
fn a_request_this_build_cannot_take_is_reported_with_its_id() {
    let unknown = codec::decode::<ClientFrame>(
        br#"{"type":"request","id":7,"body":{"method":"rename_server"}}"#,
    );
    assert!(
        matches!(
            unknown,
            Ok(Decoded::BadRequest {
                id: CallId(7),
                code: ErrorCode::UnknownMethod,
                ..
            })
        ),
        "{unknown:?}"
    );
    let bad = codec::decode::<ClientFrame>(
        br#"{"type":"request","id":8,"body":{"method":"unsubscribe"}}"#,
    );
    assert!(
        matches!(
            bad,
            Ok(Decoded::BadRequest {
                id: CallId(8),
                code: ErrorCode::Malformed,
                ..
            })
        ),
        "{bad:?}"
    );
    let no_id = codec::decode::<ClientFrame>(br#"{"type":"request","body":{"method":"x"}}"#);
    assert!(matches!(no_id, Err(FrameError::Malformed(_))), "{no_id:?}");
}

#[tokio::test]
async fn a_stream_that_ends_inside_a_length_is_an_error() {
    let read = codec::read::<ClientFrame>(&mut [0u8, 0].as_slice()).await;
    assert!(matches!(read, Err(FrameError::Io(_))), "{read:?}");
    let clean = codec::read::<ClientFrame>(&mut [0u8; 0].as_slice()).await;
    assert!(matches!(clean, Ok(None)), "{clean:?}");
}

#[test]
fn a_curate_memory_request_reads_as_the_frames_page_writes_it() {
    use botd_domain::{BotName, MemoryCall, MemoryId, Mind};
    let example = br#"{"type":"request","id":8,"body":{"method":"curate_memory","bot":"scout","mind":"bot","call":{"call":"pin","id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"}}}"#;
    let expected = ClientFrame::Request(RequestFrame {
        id: CallId(8),
        body: RequestBody::CurateMemory {
            bot: BotName::new("scout").unwrap(),
            mind: Mind::Bot,
            call: MemoryCall::Pin {
                id: "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"
                    .parse::<MemoryId>()
                    .unwrap(),
            },
        },
    });
    assert_eq!(
        codec::decode::<ClientFrame>(example).unwrap(),
        Decoded::Frame(expected)
    );
    // The mind defaults to the bot's, and `person` is never a bot.
    let bare = br#"{"type":"request","id":9,"body":{"method":"curate_memory","bot":"scout","call":{"call":"export"}}}"#;
    assert!(matches!(
        codec::decode::<ClientFrame>(bare).unwrap(),
        Decoded::Frame(ClientFrame::Request(RequestFrame {
            body: RequestBody::CurateMemory {
                mind: Mind::Bot,
                ..
            },
            ..
        }))
    ));
    let person = br#"{"type":"request","id":10,"body":{"method":"curate_memory","bot":"person","call":{"call":"export"}}}"#;
    assert!(matches!(
        codec::decode::<ClientFrame>(person).unwrap(),
        Decoded::BadRequest {
            code: ErrorCode::Malformed,
            ..
        }
    ));
}

#[test]
fn the_activity_requests_read_as_the_frames_page_writes_them() {
    use botd_protocol::{ActivityBound, ActivityFilter, ActivityOrder, ActivityQuery};
    let request = |text: &str| match codec::decode::<ClientFrame>(text.as_bytes()).unwrap() {
        Decoded::Frame(ClientFrame::Request(RequestFrame { body, .. })) => body,
        other => panic!("not a request: {other:?}"),
    };
    assert_eq!(
        request(
            r#"{"type":"request","id":9,"body":{"method":"query_activity","query":{"by":"filter","kind":["tool.*"],"since":"2h","grep":"cargo","limit":50}}}"#
        ),
        RequestBody::QueryActivity {
            query: ActivityQuery::Filter(Box::new(ActivityFilter {
                kind: vec!["tool.*".to_owned()],
                since: Some(ActivityBound::Ago(7200)),
                grep: Some("cargo".to_owned()),
                limit: Some(50),
                order: ActivityOrder::Asc,
                ..ActivityFilter::default()
            }))
        }
    );
    assert_eq!(
        request(
            r#"{"type":"request","id":10,"body":{"method":"query_activity","query":{"by":"show","id":"3f2a9c01"}}}"#
        ),
        RequestBody::QueryActivity {
            query: ActivityQuery::Show {
                id: "3f2a9c01".to_owned()
            }
        }
    );
    assert_eq!(
        request(
            r#"{"type":"request","id":11,"body":{"method":"query_activity","query":{"by":"sql","statement":"select 1"}}}"#
        ),
        RequestBody::QueryActivity {
            query: ActivityQuery::Sql {
                statement: "select 1".to_owned(),
                limit: None
            }
        }
    );
    assert_eq!(
        request(
            r#"{"type":"request","id":12,"body":{"method":"prune_activity","before":"2026-01-01"}}"#
        ),
        RequestBody::PruneActivity {
            before: "2026-01-01".parse().unwrap()
        }
    );
    // A time that is none, and a query of a form this build does not know, are
    // bad requests, not a crash.
    let yesterday = br#"{"type":"request","id":14,"body":{"method":"query_activity","query":{"by":"filter","since":"yesterday"}}}"#;
    assert!(matches!(
        codec::decode::<ClientFrame>(yesterday).unwrap(),
        Decoded::BadRequest {
            code: ErrorCode::Malformed,
            ..
        }
    ));
    let odd =
        br#"{"type":"request","id":13,"body":{"method":"query_activity","query":{"by":"tail"}}}"#;
    assert!(matches!(
        codec::decode::<ClientFrame>(odd).unwrap(),
        Decoded::BadRequest {
            code: ErrorCode::Malformed,
            ..
        }
    ));
}

#[test]
fn the_task_requests_read_as_the_frames_page_writes_them() {
    use botd_domain::{BotCommand, BotId, BotName, CommandId, TaskId};
    use botd_protocol::ProjectSelector;
    let request = |text: &str| match codec::decode::<ClientFrame>(text.as_bytes()).unwrap() {
        Decoded::Frame(ClientFrame::Request(RequestFrame { body, .. })) => body,
        other => panic!("not a request: {other:?}"),
    };
    let command = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"
        .parse::<CommandId>()
        .unwrap();
    assert_eq!(
        request(
            r#"{"type":"request","id":13,"body":{"method":"submit_task","command_id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f","bot":"chief","project":{"kind":"path","path":"/home/me/botd"},"prompt":"Add a --json flag to bot bots."}}"#
        ),
        RequestBody::SubmitTask {
            after: Vec::new(),
            command_id: command,
            prompt: "Add a --json flag to bot bots.".to_owned(),
            bot: Some(BotName::new("chief").unwrap()),
            project: Some(ProjectSelector::Path {
                path: "/home/me/botd".to_owned()
            }),
            title: None,
        }
    );
    // Everything but the prompt is optional.
    assert_eq!(
        request(
            r#"{"type":"request","id":1,"body":{"method":"submit_task","command_id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f","prompt":"x","project":{"kind":"name","name":"botd"},"title":"X"}}"#
        ),
        RequestBody::SubmitTask {
            after: Vec::new(),
            command_id: command,
            prompt: "x".to_owned(),
            bot: None,
            project: Some(ProjectSelector::Name {
                name: "botd".to_owned()
            }),
            title: Some("X".to_owned()),
        }
    );
    let task = "0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"
        .parse::<TaskId>()
        .unwrap();
    assert_eq!(
        request(
            r#"{"type":"request","id":14,"body":{"method":"read_task","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"}}"#
        ),
        RequestBody::ReadTask { task }
    );
    assert_eq!(
        request(
            r#"{"type":"request","id":15,"body":{"method":"bot_command","bot":"0193a1c0-0d44-5b2e-9f10-4a5b6c7d8e9f","command_id":"01938a6e-8d3c-7a4e-8f52-3b6c7d8e9f01","command":{"command":"cancel_task","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"}}}"#
        ),
        RequestBody::BotCommand {
            bot: "0193a1c0-0d44-5b2e-9f10-4a5b6c7d8e9f"
                .parse::<BotId>()
                .unwrap(),
            command_id: "01938a6e-8d3c-7a4e-8f52-3b6c7d8e9f01".parse().unwrap(),
            command: BotCommand::CancelTask { task },
        }
    );
}

#[test]
fn the_capture_and_answer_requests_read_as_the_frames_page_writes_them() {
    use botd_domain::{BotName, CommandId, DecisionAnswer, DecisionId, ThreadCommand, ThreadId};
    use botd_protocol::ProjectSelector;
    let request = |text: &str| match codec::decode::<ClientFrame>(text.as_bytes()).unwrap() {
        Decoded::Frame(ClientFrame::Request(RequestFrame { body, .. })) => body,
        other => panic!("not a request: {other:?}"),
    };
    assert_eq!(
        request(
            r#"{"type":"request","id":16,"body":{"method":"capture","command_id":"01938a6e-9e4d-7b5f-a063-4c7d8e9f0a12","text":"the export button does nothing on Safari","bot":"chief","project":{"kind":"name","name":"botd"}}}"#
        ),
        RequestBody::Capture {
            command_id: "01938a6e-9e4d-7b5f-a063-4c7d8e9f0a12"
                .parse::<CommandId>()
                .unwrap(),
            text: "the export button does nothing on Safari".to_owned(),
            bot: Some(BotName::new("chief").unwrap()),
            project: Some(ProjectSelector::Name {
                name: "botd".to_owned()
            }),
        }
    );
    // Only the thought is required.
    assert!(matches!(
        request(
            r#"{"type":"request","id":1,"body":{"method":"capture","command_id":"01938a6e-9e4d-7b5f-a063-4c7d8e9f0a12","text":"x"}}"#
        ),
        RequestBody::Capture {
            bot: None,
            project: None,
            ..
        }
    ));
    let thread = "0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01"
        .parse::<ThreadId>()
        .unwrap();
    let decision = "0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01"
        .parse::<DecisionId>()
        .unwrap();
    // The person answers a decision as a command of the thread that raised it.
    assert_eq!(
        request(
            r#"{"type":"request","id":18,"body":{"method":"thread_command","thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","command_id":"01938a6e-aa1e-7c60-b174-5d8e9f0a1b23","command":{"type":"answer_decision","decision":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01","answer":{"kind":"text","text":"ship it"}}}}"#
        ),
        RequestBody::ThreadCommand {
            thread,
            command_id: "01938a6e-aa1e-7c60-b174-5d8e9f0a1b23".parse().unwrap(),
            command: ThreadCommand::AnswerDecision {
                decision,
                answer: DecisionAnswer::Text {
                    text: "ship it".to_owned()
                },
            },
        }
    );
}

/// The examples of `docs/specs/wire/notifications.md` decode, and a
/// notification carries no field that could answer.
#[test]
fn the_notification_examples_of_the_spec_decode() {
    let request = br#"{"type":"request","id":21,"body":{"method":"report_presence","presence":"focused","viewing":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01"}}"#;
    let Decoded::Frame(ClientFrame::Request(r)) = codec::decode::<ClientFrame>(request).unwrap()
    else {
        panic!("not a request");
    };
    assert!(matches!(
        r.body,
        RequestBody::ReportPresence {
            presence: botd_protocol::Presence::Focused,
            viewing: Some(_)
        }
    ));
    let register = br#"{"type":"request","id":22,"body":{"method":"register_notifier","events":["decision","task_failed"]}}"#;
    assert!(matches!(
        codec::decode::<ClientFrame>(register).unwrap(),
        Decoded::Frame(ClientFrame::Request(RequestFrame {
            body: RequestBody::RegisterNotifier { events: Some(e) },
            ..
        })) if e.len() == 2
    ));
    let push = br#"{"type":"notification","notification":{"event":"decision","at":1780308001123,"title":"scout needs your answer","bot":"scout","thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a02","ask":{"kind":"decision","id":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01","question":"Publish the post now?","choices":["publish","hold"]}}}"#;
    let Decoded::Frame(ServerFrame::Notification(n)) = codec::decode::<ServerFrame>(push).unwrap()
    else {
        panic!("not a notification");
    };
    assert_eq!(
        n.notification.ask.unwrap().question(),
        "Publish the post now?"
    );
}
