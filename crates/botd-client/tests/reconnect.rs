//! Protocol 1 reconnects over a disposable Unix socket.
use std::time::Duration;

use botd_client::{Client, ConnectOptions, Route, SyncState};
use botd_domain::{LogId, Sequence, ThreadId, ThreadStream};
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    ClientFrame, ErrorCode, ErrorFrame, PROTOCOL_VERSION, RequestBody, RequestFrame, Role,
    ServerFrame, ServerHello, SnapshotBody, SnapshotFrame, ThreadSnapshot,
};
use tokio::net::{UnixListener, UnixStream};

fn hello(role: Role) -> ServerHello {
    ServerHello {
        protocol: PROTOCOL_VERSION,
        server: "home".into(),
        log_id: LogId::from_u128(1),
        high_water: Some(Sequence(7)),
        role,
        heartbeat_ms: 10000,
        paired: None,
    }
}

async fn accept(listener: &UnixListener, greeting: ServerHello) -> UnixStream {
    let (mut socket, _) = listener.accept().await.unwrap();
    assert!(matches!(
        codec::read::<ClientFrame>(&mut socket).await.unwrap(),
        Some(Decoded::Frame(ClientFrame::Hello(_)))
    ));
    codec::write(&mut socket, &ServerFrame::Hello(greeting))
        .await
        .unwrap();
    socket
}

async fn request(socket: &mut UnixStream) -> RequestFrame {
    let Some(Decoded::Frame(ClientFrame::Request(req))) =
        codec::read::<ClientFrame>(socket).await.unwrap()
    else {
        panic!("expected subscription")
    };
    req
}

async fn check(next: ServerHello, resume: bool, fallback: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let other = dir.path().join("other");
    let backup = UnixListener::bind(&other).unwrap();
    let options = ConnectOptions {
        routes: vec![Route::Socket(path), Route::Socket(other)],
        name: "test".into(),
        autostart: None,
    };
    let (connected, mut first) = tokio::join!(
        Client::connect(options),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    let thread = ThreadId::from_u128(2);
    let mut sub = client.subscribe_thread(thread);
    let RequestBody::Subscribe { subscription, .. } = request(&mut first).await.body else {
        panic!()
    };
    codec::read::<ClientFrame>(&mut first)
        .await
        .unwrap()
        .unwrap();
    codec::write(
        &mut first,
        &ServerFrame::Snapshot(SnapshotFrame {
            subscription,
            sequence: Some(Sequence(7)),
            body: SnapshotBody::Thread(Box::new(ThreadSnapshot {
                stream: ThreadStream::new(thread),
            })),
        }),
    )
    .await
    .unwrap();
    sub.reached(Some(Sequence(7))).await.unwrap();
    let listener = if fallback {
        drop(listener);
        backup
    } else {
        listener
    };
    drop(first);
    sub.wait_for(|v| v.sync == SyncState::Stale)
        .await
        .map(drop)
        .unwrap();
    assert!(sub.view().mirror.is_some());
    assert!(!client.management_shell());
    let role = next.role;
    let mut second = accept(&listener, next).await;
    let req = request(&mut second).await;
    let RequestBody::Subscribe { after, .. } = req.body else {
        panic!()
    };
    assert_eq!(client.role(), role);
    assert_eq!(after, resume.then_some(Sequence(7)));
    assert_eq!(sub.view().mirror.is_some(), resume);
    codec::write(
        &mut second,
        &ServerFrame::Error(ErrorFrame {
            id: Some(req.id),
            code: ErrorCode::Forbidden,
            message: "denied".into(),
        }),
    )
    .await
    .unwrap();
    let failed = sub
        .wait_for(|v| matches!(v.sync, SyncState::Failed(_)))
        .await
        .unwrap();
    assert!(failed.mirror.is_none());
}

#[tokio::test]
async fn a_changed_role_cannot_resume_the_operators_thread() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Observer), false, false),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_refused_resume_removes_the_old_view() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Operator), true, false),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_changed_server_log_or_truncated_history_requires_a_new_snapshot() {
    let original = hello(Role::Operator);
    for next in [
        ServerHello {
            server: "another".into(),
            ..original.clone()
        },
        ServerHello {
            log_id: LogId::from_u128(9),
            ..original.clone()
        },
        ServerHello {
            high_water: None,
            ..original
        },
    ] {
        tokio::time::timeout(Duration::from_secs(5), check(next, false, false))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn switching_routes_requires_a_snapshot_even_when_the_hello_matches() {
    tokio::time::timeout(
        Duration::from_secs(5),
        check(hello(Role::Operator), false, true),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_command_issued_during_a_new_handshake_is_never_queued_for_that_peer() {
    use botd_client::CommandError;
    use botd_domain::DeviceName;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let options = ConnectOptions {
        routes: vec![Route::Socket(path)],
        name: "test".into(),
        autostart: None,
    };
    let (connected, mut first) = tokio::join!(
        Client::connect(options),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    let old = client.subscribe_thread(ThreadId::from_u128(5));
    request(&mut first).await;
    codec::read::<ClientFrame>(&mut first)
        .await
        .unwrap()
        .unwrap();
    drop(first);
    let (mut second, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        codec::read::<ClientFrame>(&mut second).await.unwrap(),
        Some(Decoded::Frame(ClientFrame::Hello(_)))
    ));
    drop(old);
    drop(client.subscribe_thread(ThreadId::from_u128(6)));
    client.report_presence(
        botd_protocol::Presence::Focused,
        Some(ThreadId::from_u128(5)),
    );
    client.register_notifier(botd_domain::EventFilter::All);
    let result = tokio::time::timeout(
        Duration::from_millis(500),
        client.revoke_device(DeviceName::new("desk").unwrap()),
    )
    .await;
    assert!(matches!(result, Ok(Err(CommandError::NotConnected))));
    codec::write(&mut second, &ServerFrame::Hello(hello(Role::Operator)))
        .await
        .unwrap();
    let _sub = client.subscribe_shell();
    assert!(matches!(
        request(&mut second).await.body,
        RequestBody::Subscribe {
            target: botd_protocol::Target::Shell,
            ..
        }
    ));
}

#[tokio::test]
async fn late_replies_cannot_set_the_replacement_subscriptions_state() {
    use botd_protocol::{ResponseBody, ResponseFrame, ResyncFrame, ResyncReason};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let options = ConnectOptions {
        routes: vec![Route::Socket(path)],
        name: "test".into(),
        autostart: None,
    };
    let (connected, mut stream) = tokio::join!(
        Client::connect(options),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    for failed in [true, false] {
        let sub = client.subscribe_shell();
        let old = request(&mut stream).await;
        let RequestBody::Subscribe { subscription, .. } = old.body else {
            panic!()
        };
        codec::write(
            &mut stream,
            &ServerFrame::Resync(ResyncFrame {
                subscription,
                reason: ResyncReason::Behind,
            }),
        )
        .await
        .unwrap();
        let replacement = request(&mut stream).await;
        let late = if failed {
            ServerFrame::Error(ErrorFrame {
                id: Some(old.id),
                code: ErrorCode::Forbidden,
                message: "old".into(),
            })
        } else {
            ServerFrame::Response(ResponseFrame {
                id: old.id,
                body: ResponseBody::Subscribed { resumed: true },
            })
        };
        codec::write(&mut stream, &late).await.unwrap();
        let mut barrier = client.subscribe_shell();
        let barrier_id = request(&mut stream).await.id;
        codec::write(
            &mut stream,
            &ServerFrame::Error(ErrorFrame {
                id: Some(barrier_id),
                code: ErrorCode::Forbidden,
                message: "barrier".into(),
            }),
        )
        .await
        .unwrap();
        tokio::time::timeout(
            Duration::from_secs(3),
            barrier.wait_for(|v| matches!(v.sync, SyncState::Failed(_))),
        )
        .await
        .unwrap()
        .map(drop)
        .unwrap();
        assert_eq!(sub.view().sync, SyncState::Syncing);
        assert_ne!(old.id, replacement.id);
        drop(sub);
        assert!(matches!(
            request(&mut stream).await.body,
            RequestBody::Unsubscribe { .. }
        ));
    }
}

#[tokio::test]
async fn peer_review_is_single_connection_even_with_an_identical_hello() {
    use botd_client::{CommandError, Status};
    use botd_domain::{CommandId, TaskId};
    use botd_protocol::{ResponseBody, ResponseFrame};

    for (reconnect, uncertain) in [(false, false), (false, true), (true, false)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (connected, mut socket) = tokio::join!(
            Client::connect(ConnectOptions {
                routes: vec![Route::Socket(path)],
                name: "test".into(),
                autostart: None,
            }),
            accept(&listener, hello(Role::Operator))
        );
        let client = connected.unwrap();
        let task = TaskId::from_u128(42);
        let review = CommandId::from_u128(43);
        let (pending, ()) = tokio::join!(client.review_peer_task(task), async {
            let req = request(&mut socket).await;
            assert_eq!(req.body, RequestBody::ReviewPeerTask { task });
            codec::write(
                &mut socket,
                &ServerFrame::Response(ResponseFrame {
                    id: req.id,
                    body: ResponseBody::PeerTaskReview {
                        task,
                        review,
                        from: vec!["sam@home".parse().unwrap(), "lead@home".parse().unwrap()],
                        recipient: "test@nas".parse().unwrap(),
                        parent: None,
                        title: "Review".into(),
                        brief: "Check the tests".into(),
                    },
                }),
            )
            .await
            .unwrap();
        });
        let pending = pending.unwrap();
        assert_eq!(pending.details().brief, "Check the tests");
        assert_eq!(pending.review_id(), review);
        if reconnect {
            let mut status = client.status();
            drop(socket);
            drop(
                status
                    .wait_for(|s| !matches!(s, Status::Connected { .. }))
                    .await
                    .unwrap(),
            );
            let _replacement = accept(&listener, hello(Role::Operator)).await;
            drop(
                status
                    .wait_for(|s| matches!(s, Status::Connected { .. }))
                    .await
                    .unwrap(),
            );
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(1), pending.decide(true))
                    .await
                    .unwrap(),
                Err(CommandError::NotConnected)
            ));
        } else {
            let (answer, ()) = tokio::join!(pending.decide(false), async {
                let req = request(&mut socket).await;
                assert_eq!(
                    req.body,
                    RequestBody::DecidePeerTask {
                        task,
                        review,
                        approve: false
                    }
                );
                let response = if uncertain {
                    ServerFrame::Error(ErrorFrame {
                        id: Some(req.id),
                        code: ErrorCode::Internal,
                        message: "decision outcome unknown".into(),
                    })
                } else {
                    ServerFrame::Response(ResponseFrame {
                        id: req.id,
                        body: ResponseBody::PeerTaskDecision {
                            task,
                            approved: false,
                        },
                    })
                };
                codec::write(&mut socket, &response).await.unwrap();
            });
            if uncertain {
                assert!(matches!(answer, Err(CommandError::OutcomeUnknown)));
            } else {
                answer.unwrap();
            }
        }
    }
}

#[tokio::test]
async fn peer_status_reads_only_the_requested_record_and_requires_an_operator() {
    use botd_client::{CommandError, PeerDecisionStatus};
    use botd_domain::{CommandId, TaskId, Timestamp};
    use botd_protocol::{ResponseBody, ResponseFrame};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let task = TaskId::from_u128(42);
    let review = CommandId::from_u128(43);
    let at = Timestamp(1_700_000_000_000);
    for role in [Role::Observer, Role::Agent, Role::Operator] {
        let (connected, mut socket) = tokio::join!(
            Client::connect(ConnectOptions {
                routes: vec![Route::Socket(path.clone())],
                name: "test".into(),
                autostart: None,
            }),
            accept(&listener, hello(role))
        );
        let client = connected.unwrap();
        if role != Role::Operator {
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(1), client.read_peer_decision(task))
                    .await
                    .unwrap(),
                Err(CommandError::Server {
                    code: ErrorCode::Forbidden,
                    ..
                })
            ));
            continue;
        }
        for returned in [Some(task), Some(TaskId::from_u128(44)), None] {
            let (result, ()) = tokio::join!(client.read_peer_decision(task), async {
                let req = request(&mut socket).await;
                assert_eq!(req.body, RequestBody::ReadPeerDecision { task });
                let response = match returned {
                    Some(task) => ServerFrame::Response(ResponseFrame {
                        id: req.id,
                        body: ResponseBody::PeerDecisionStatus {
                            task,
                            review,
                            approved: false,
                            at,
                        },
                    }),
                    None => ServerFrame::Error(ErrorFrame {
                        id: Some(req.id),
                        code: ErrorCode::Internal,
                        message: "cannot read journal".into(),
                    }),
                };
                codec::write(&mut socket, &response).await.unwrap();
            });
            if returned == Some(task) {
                assert_eq!(
                    result.unwrap(),
                    PeerDecisionStatus {
                        task,
                        review,
                        approved: false,
                        at
                    }
                );
            } else {
                assert!(matches!(result, Err(CommandError::OutcomeUnknown)));
            }
        }
    }
}

mod peer_dispatch {
    use super::*;
    use botd_client::{CommandError, PeerSend, Status};
    use botd_domain::{CommandId, TaskId};
    use botd_protocol::{ResponseBody, ResponseFrame};

    const PARENT: TaskId = TaskId::from_u128(41);
    const COMMAND: CommandId = CommandId::from_u128(42);
    const REVIEW: CommandId = CommandId::from_u128(43);
    const TASK: TaskId = TaskId::from_u128(44);

    async fn connect(dir: &tempfile::TempDir, role: Role) -> (Client, UnixListener, UnixStream) {
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (connected, socket) = tokio::join!(
            Client::connect(ConnectOptions {
                routes: vec![Route::Socket(path)],
                name: "test".into(),
                autostart: None,
            }),
            accept(&listener, hello(role))
        );
        (connected.unwrap(), listener, socket)
    }

    fn preview(summary: &str) -> ResponseBody {
        ResponseBody::PeerSendReview {
            parent: PARENT,
            command: COMMAND,
            review: REVIEW,
            summary: summary.into(),
        }
    }

    async fn reply(socket: &mut UnixStream, expected: RequestBody, body: ResponseBody) {
        let req = request(socket).await;
        assert_eq!(req.body, expected);
        codec::write(
            socket,
            &ServerFrame::Response(ResponseFrame { id: req.id, body }),
        )
        .await
        .unwrap();
    }

    async fn review<'a>(
        client: &'a Client,
        socket: &mut UnixStream,
        body: ResponseBody,
    ) -> Result<PeerSend<'a>, CommandError> {
        let (result, ()) = tokio::join!(
            client.review_peer_send(PARENT, COMMAND),
            reply(
                socket,
                RequestBody::ReviewPeerSend {
                    parent: PARENT,
                    command: COMMAND
                },
                body
            )
        );
        result
    }

    #[tokio::test]
    async fn worker_confirmation_matches_the_action_and_exact_assignment() {
        use botd_protocol::{PeerWorkerAction, ReleasedText};
        let dir = tempfile::tempdir().unwrap();
        let (client, _listener, mut socket) = connect(&dir, Role::Operator).await;
        let action = PeerWorkerAction::Receive;
        let prompt = RequestBody::ReviewPeerWorker {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
            action,
        };
        let preview = |action| ResponseBody::PeerWorkerReview {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
            action,
            review: REVIEW,
            summary: ReleasedText("Review worker".into()),
        };
        let (invalid, ()) = tokio::join!(
            client.review_peer_worker(PARENT, COMMAND, TASK, action),
            reply(
                &mut socket,
                prompt.clone(),
                preview(PeerWorkerAction::Present)
            )
        );
        assert!(invalid.is_err());
        let result = |task, text: &str| ResponseBody::PeerWorkerResult {
            parent: PARENT,
            command: COMMAND,
            task,
            start: CommandId::from_u128(50),
            release: CommandId::from_u128(51),
            text: ReleasedText(text.into()),
        };
        let receipt = ResponseBody::PeerWorkerPresented {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
        };
        for (answer, valid) in [
            (receipt, false),
            (result(PARENT, "Text"), false),
            (result(TASK, "\x1b[2J"), false),
            (result(TASK, &"a".repeat(16_385)), false),
            (result(TASK, "Text"), true),
        ] {
            let (review, ()) = tokio::join!(
                client.review_peer_worker(PARENT, COMMAND, TASK, action),
                reply(&mut socket, prompt.clone(), preview(action))
            );
            let (response, ()) = tokio::join!(
                review.unwrap().confirm(),
                reply(
                    &mut socket,
                    RequestBody::ConfirmPeerWorker {
                        parent: PARENT,
                        command: COMMAND,
                        task: TASK,
                        review: REVIEW,
                        action
                    },
                    answer
                )
            );
            if valid {
                assert!(
                    matches!(response,Ok(botd_client::PeerWorkerOutcome::Received{text,..}) if text.0=="Text")
                );
            } else {
                assert!(matches!(response, Err(CommandError::OutcomeUnknown)));
            }
        }
    }

    #[tokio::test]
    async fn a_review_refresh_cannot_be_confirmed_with_a_cached_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _listener, mut socket) = connect(&dir, Role::Operator).await;
        let prompt = RequestBody::ReviewPeerRestage {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
        };
        let delivery = ResponseBody::PeerSent {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
        };
        let attempt = ResponseBody::PeerRestageAttempted {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
        };
        let (result, ()) = tokio::join!(
            client.review_peer_restage(PARENT, COMMAND, TASK),
            reply(&mut socket, prompt.clone(), delivery.clone())
        );
        assert!(result.is_err());
        for (response, ok) in [
            (delivery, false),
            (
                ResponseBody::PeerRestageAttempted {
                    parent: PARENT,
                    command: COMMAND,
                    task: PARENT,
                },
                false,
            ),
            (attempt.clone(), true),
        ] {
            let (review, ()) = tokio::join!(
                client.review_peer_restage(PARENT, COMMAND, TASK),
                reply(&mut socket, prompt.clone(), preview("Review existing task"))
            );
            let (result, ()) = tokio::join!(
                review.unwrap().send(),
                reply(
                    &mut socket,
                    RequestBody::RestagePeerTask {
                        parent: PARENT,
                        command: COMMAND,
                        task: TASK,
                        review: REVIEW
                    },
                    response
                )
            );
            if ok {
                assert_eq!(result.unwrap(), TASK);
            } else {
                assert!(matches!(result, Err(CommandError::OutcomeUnknown)));
            }
        }
        let PeerSend::Review(proposal) = review(&client, &mut socket, preview("handoff"))
            .await
            .unwrap()
        else {
            panic!()
        };
        let (result, ()) = tokio::join!(
            proposal.send(),
            reply(
                &mut socket,
                RequestBody::SendPeerTask {
                    parent: PARENT,
                    command: COMMAND,
                    review: REVIEW
                },
                attempt
            )
        );
        assert!(matches!(result, Err(CommandError::OutcomeUnknown)));
    }

    #[tokio::test]
    async fn only_matching_reviews_and_receipts_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _listener, mut socket) = connect(&dir, Role::Operator).await;
        for malformed in [
            preview(""),
            preview("a\rb"),
            preview("\u{1b}[2J"),
            preview("x\u{9b}m"),
            ResponseBody::PeerSendReview {
                parent: TASK,
                command: COMMAND,
                review: REVIEW,
                summary: "wrong parent".into(),
            },
            ResponseBody::PeerSendReview {
                parent: PARENT,
                command: COMMAND,
                review: CommandId::from_u128(0),
                summary: "nil challenge".into(),
            },
            ResponseBody::PeerSent {
                parent: PARENT,
                command: REVIEW,
                task: TASK,
            },
            ResponseBody::PeerSent {
                parent: PARENT,
                command: COMMAND,
                task: TaskId::from_u128(0),
            },
        ] {
            assert!(review(&client, &mut socket, malformed).await.is_err());
        }
        let receipt = ResponseBody::PeerSent {
            parent: PARENT,
            command: COMMAND,
            task: TASK,
        };
        for mismatch in [true, false] {
            let PeerSend::Review(pending) = review(&client, &mut socket, preview("line\ntwo"))
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(pending.summary(), "line\ntwo");
            assert_eq!(pending.review_id(), REVIEW);
            let answer = if mismatch {
                ResponseBody::PeerSent {
                    parent: TASK,
                    command: COMMAND,
                    task: TASK,
                }
            } else {
                receipt.clone()
            };
            let (result, ()) = tokio::join!(
                pending.send(),
                reply(
                    &mut socket,
                    RequestBody::SendPeerTask {
                        parent: PARENT,
                        command: COMMAND,
                        review: REVIEW
                    },
                    answer
                )
            );
            if mismatch {
                assert!(matches!(result, Err(CommandError::OutcomeUnknown)));
            } else {
                assert_eq!(result.unwrap(), TASK);
            }
        }
        assert!(matches!(
            review(&client, &mut socket, receipt).await.unwrap(),
            PeerSend::Confirmed(TASK)
        ));
    }

    #[tokio::test]
    async fn a_reconnected_operator_cannot_send_an_old_review() {
        let dir = tempfile::tempdir().unwrap();
        let (client, listener, mut socket) = connect(&dir, Role::Operator).await;
        let PeerSend::Review(pending) = review(&client, &mut socket, preview("handoff"))
            .await
            .unwrap()
        else {
            panic!()
        };
        let mut status = client.status();
        drop(socket);
        drop(
            status
                .wait_for(|s| !matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        let _replacement = accept(&listener, hello(Role::Operator)).await;
        drop(
            status
                .wait_for(|s| matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), pending.send())
                .await
                .unwrap(),
            Err(CommandError::NotConnected)
        ));
    }

    #[tokio::test]
    async fn observers_and_agents_cannot_request_a_send_review() {
        for role in [Role::Observer, Role::Agent] {
            let dir = tempfile::tempdir().unwrap();
            let (client, _listener, _socket) = connect(&dir, role).await;
            assert!(matches!(
                tokio::time::timeout(
                    Duration::from_secs(1),
                    client.review_peer_send(PARENT, COMMAND)
                )
                .await
                .unwrap(),
                Err(CommandError::Server {
                    code: ErrorCode::Forbidden,
                    ..
                })
            ));
        }
    }

    fn submitted() -> botd_protocol::TaskProposal {
        use botd_domain::{BotId, Timestamp};
        use uuid::Uuid;
        botd_protocol::TaskProposal {
            command: CommandId::from_uuid(Uuid::now_v7()),
            device: "visitor".parse().unwrap(),
            person: Uuid::now_v7().to_string(),
            bot: BotId::from_uuid(Uuid::now_v7()),
            created_at: Timestamp(1),
            expires_at: Timestamp(i64::MAX),
            submitted_at: Some(Timestamp(2)),
            revoked_at: None,
            prompt: Some("private".into()),
            run: None,
        }
    }

    fn slot(record: &botd_protocol::TaskProposal) -> ResponseBody {
        ResponseBody::Proposal {
            proposal: Box::new(record.clone()),
        }
    }

    #[tokio::test]
    async fn run_and_disclosure_each_send_the_complete_review_once() {
        use botd_domain::Timestamp;
        let dir = tempfile::tempdir().unwrap();
        let (client, _listener, mut socket) = connect(&dir, Role::Operator).await;
        let record = submitted();
        let command = record.command;
        let model = String::from("local:worker");
        let (pending, ()) = tokio::join!(
            client.review_proposal_run(command, model.clone()),
            reply(
                &mut socket,
                RequestBody::ReadProposal { command },
                slot(&record)
            )
        );
        let pending = pending.unwrap();
        assert_eq!(pending.reviewed(), &record);
        assert_eq!(pending.requested_model(), Some(model.as_str()));
        let mut finished = record.clone();
        finished.run = Some(botd_protocol::TextRun {
            model: model.clone(),
            started_at: Timestamp(3),
            finished_at: Some(Timestamp(4)),
            answer: Some("private answer".into()),
            released_at: None,
        });
        let (result, ()) = tokio::join!(
            pending.confirm(),
            reply(
                &mut socket,
                RequestBody::RunProposal {
                    reviewed: Box::new(record),
                    model
                },
                slot(&finished)
            )
        );
        assert_eq!(result.unwrap(), finished);
        for changed in [true, false] {
            let (pending, ()) = tokio::join!(
                client.review_proposal_release(command),
                reply(
                    &mut socket,
                    RequestBody::ReadProposal { command },
                    slot(&finished)
                )
            );
            let pending = pending.unwrap();
            assert_eq!(pending.reviewed(), &finished);
            let mut released = finished.clone();
            let run = released.run.as_mut().unwrap();
            run.released_at = Some(Timestamp(5));
            if changed {
                run.answer = Some("changed".into());
            }
            let (result, ()) = tokio::join!(
                pending.confirm(),
                reply(
                    &mut socket,
                    RequestBody::ReleaseProposal {
                        reviewed: Box::new(finished.clone())
                    },
                    slot(&released)
                )
            );
            if changed {
                assert!(matches!(result, Err(CommandError::OutcomeUnknown)));
            } else {
                assert_eq!(result.unwrap(), released);
            }
        }
    }

    #[tokio::test]
    async fn reconnect_even_to_the_same_operator_invalidates_a_reviewed_run() {
        let dir = tempfile::tempdir().unwrap();
        let (client, listener, mut socket) = connect(&dir, Role::Operator).await;
        let record = submitted();
        let command = record.command;
        let (pending, ()) = tokio::join!(
            client.review_proposal_run(command, "worker".into()),
            reply(
                &mut socket,
                RequestBody::ReadProposal { command },
                slot(&record)
            )
        );
        let pending = pending.unwrap();
        let mut status = client.status();
        drop(socket);
        drop(
            status
                .wait_for(|s| !matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        let _replacement = accept(&listener, hello(Role::Operator)).await;
        drop(
            status
                .wait_for(|s| matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), pending.confirm())
                .await
                .unwrap(),
            Err(CommandError::NotConnected)
        ));
    }

    fn revocation(client: &Client) -> Result<botd_client::PeerRevocation<'_>, CommandError> {
        use botd_domain::federation::Authority;
        use uuid::Uuid;
        let authority = |name: &str, issuer, pin| Authority {
            name: name.parse().unwrap(),
            issuer: Uuid::from_u128(issuer),
            key_fingerprint: [pin; 32],
        };
        client.prepare_peer_revocation(
            &authority("nas", 1, 11),
            &authority("mac", 2, 22),
            Uuid::from_u128(3),
            std::num::NonZeroU64::new(7).unwrap(),
        )
    }

    #[tokio::test]
    async fn revocation_requires_the_exact_receipt_and_never_retries_an_uncertain_write() {
        use uuid::Uuid;
        let dir = tempfile::tempdir().unwrap();
        let (client, _listener, mut socket) = connect(&dir, Role::Operator).await;
        let expected = RequestBody::RevokePeerLink {
            receiver_name: "nas".into(),
            receiver_issuer: Uuid::from_u128(1).to_string(),
            receiver_key: [11; 32],
            sender_name: "mac".into(),
            sender_issuer: Uuid::from_u128(2).to_string(),
            sender_key: [22; 32],
            enrollment: Uuid::from_u128(3).to_string(),
            revision: 7,
        };
        for (id, revision) in [(3, 7), (4, 7), (3, 8)] {
            let target = revocation(&client).unwrap();
            let body = ResponseBody::PeerLinkRevoked {
                enrollment: Uuid::from_u128(id).to_string(),
                revision,
            };
            let (answer, ()) =
                tokio::join!(target.revoke(), reply(&mut socket, expected.clone(), body));
            if id == 3 && revision == 7 {
                answer.unwrap();
            } else {
                assert!(matches!(answer, Err(CommandError::OutcomeUnknown)));
            }
        }
        let target = revocation(&client).unwrap();
        let (answer, ()) = tokio::join!(target.revoke(), async {
            let req = request(&mut socket).await;
            assert_eq!(req.body, expected);
            codec::write(
                &mut socket,
                &ServerFrame::Error(ErrorFrame {
                    id: Some(req.id),
                    code: ErrorCode::Internal,
                    message: "storage".into(),
                }),
            )
            .await
            .unwrap();
        });
        assert!(matches!(answer, Err(CommandError::OutcomeUnknown)));
        let target = revocation(&client).unwrap();
        let (answer, ()) = tokio::join!(target.revoke(), async {
            assert_eq!(request(&mut socket).await.body, expected);
            drop(socket);
        });
        assert!(matches!(answer, Err(CommandError::OutcomeUnknown)));
    }

    #[tokio::test]
    async fn revocation_is_bound_to_the_original_operator_connection() {
        for role in [Role::Agent, Role::Observer] {
            let dir = tempfile::tempdir().unwrap();
            let (client, _listener, _socket) = connect(&dir, role).await;
            assert!(matches!(
                revocation(&client),
                Err(CommandError::Server {
                    code: ErrorCode::Forbidden,
                    ..
                })
            ));
        }
        let dir = tempfile::tempdir().unwrap();
        let (client, listener, socket) = connect(&dir, Role::Operator).await;
        let pending = revocation(&client).unwrap();
        let mut status = client.status();
        drop(socket);
        drop(
            status
                .wait_for(|s| !matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        let _replacement = accept(&listener, hello(Role::Operator)).await;
        drop(
            status
                .wait_for(|s| matches!(s, Status::Connected { .. }))
                .await
                .unwrap(),
        );
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), pending.revoke())
                .await
                .unwrap(),
            Err(CommandError::NotConnected)
        ));
    }
}

#[tokio::test]
async fn guest_sends_only_directory_requests_and_rejects_disclosed_threads() {
    use botd_client::{CommandError, ContactError};
    use botd_domain::{BotId, BotName};
    use botd_protocol::{ContactEntry, DeviceRole, ResponseBody, ResponseFrame};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let mut greeting = hello(Role::Guest);
    greeting.high_water = None;
    let (connected, mut socket) = tokio::join!(
        Client::connect(ConnectOptions {
            routes: vec![Route::Socket(path)],
            name: "test".into(),
            autostart: None,
        }),
        accept(&listener, greeting)
    );
    let client = connected.unwrap();
    let mut shell = client.subscribe_shell();
    let test = async {
        drop(
            shell
                .wait_for(|v| matches!(v.sync, SyncState::Failed(_)))
                .await
                .unwrap(),
        );
        assert!(matches!(
            client
                .create_pairing_code(Some(DeviceRole::Operator), None)
                .await,
            Err(CommandError::Server {
                code: ErrorCode::Forbidden,
                ..
            })
        ));
        assert_eq!(
            client.session_contacts(None).await,
            Err(ContactError::InvalidInventory)
        );
    };
    let server = async {
        let req = request(&mut socket).await;
        assert_eq!(req.body, RequestBody::ListContacts);
        let entry = ContactEntry {
            id: BotId::from_uuid(uuid::Uuid::now_v7()),
            name: BotName::new("chief").unwrap(),
            avatar: None,
            standing_thread: Some(ThreadId::from_u128(8)),
        };
        codec::write(
            &mut socket,
            &ServerFrame::Response(ResponseFrame {
                id: req.id,
                body: ResponseBody::Contacts {
                    entries: vec![entry],
                },
            }),
        )
        .await
        .unwrap();
    };
    tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(test, server) })
        .await
        .unwrap();
}

#[tokio::test]
async fn guest_invitation_has_no_standard_role_fallback() {
    use botd_domain::{BotId, Timestamp};
    use botd_protocol::{DeviceRole, PairingCode, ResponseBody, ResponseFrame};
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let (connected, mut socket) = tokio::join!(
        Client::connect(ConnectOptions {
            routes: vec![Route::Socket(path)],
            name: "test".into(),
            autostart: None,
        }),
        accept(&listener, hello(Role::Operator))
    );
    let client = connected.unwrap();
    let person = Uuid::now_v7();
    let bot = BotId::from_uuid(Uuid::now_v7());
    let expires_at = Timestamp(4_000_000_000_000);
    let test = async {
        assert!(
            client
                .create_pairing_code(Some(DeviceRole::Guest), None)
                .await
                .is_err()
        );
        for bots in [
            vec![],
            vec![bot, bot],
            vec![BotId::from_u128(1)],
            vec![BotId::from_uuid(person)],
        ] {
            assert!(
                client
                    .create_guest_code(person, bots, expires_at, None)
                    .await
                    .is_err()
            );
        }
        assert!(
            client
                .create_guest_code(person, vec![bot], Timestamp(0), None)
                .await
                .is_err()
        );
        assert!(
            client
                .create_guest_code(person, vec![bot], expires_at, None)
                .await
                .is_err()
        );
    };
    let server = async {
        let req = request(&mut socket).await;
        assert_eq!(
            req.body,
            RequestBody::CreateGuestCode {
                person: person.to_string(),
                bots: vec![bot],
                expires_at,
                label: None,
            }
        );
        let code = PairingCode {
            code: "fixture".into(),
            fingerprint: "00".repeat(32),
            addresses: vec![],
            role: DeviceRole::Operator,
            expires_at,
            notice: String::new(),
        };
        codec::write(
            &mut socket,
            &ServerFrame::Response(ResponseFrame {
                id: req.id,
                body: ResponseBody::PairingCode(code),
            }),
        )
        .await
        .unwrap();
    };
    tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(test, server) })
        .await
        .unwrap();
}

#[tokio::test]
async fn proposal_roles_are_distinct_and_a_mismatched_owner_response_is_discarded() {
    use botd_client::CommandError;
    use botd_domain::{BotId, CommandId, Timestamp};
    use botd_protocol::{ResponseBody, ResponseFrame, TaskProposal};
    use uuid::Uuid;
    let command = CommandId::from_uuid(Uuid::now_v7());
    let bot = BotId::from_uuid(Uuid::now_v7());
    for role in [Role::Guest, Role::Agent, Role::Observer, Role::Operator] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (connected, mut socket) = tokio::join!(
            Client::connect(ConnectOptions {
                routes: vec![Route::Socket(path)],
                name: "test".into(),
                autostart: None,
            }),
            accept(&listener, hello(role))
        );
        let client = connected.unwrap();
        let checks = async {
            assert!(
                client
                    .propose_task(command, bot, "untrusted".into())
                    .await
                    .is_err()
            );
            assert!(client.read_proposal_answer(command, bot).await.is_err());
            if role == Role::Operator {
                let (answer, ()) = tokio::join!(client.read_proposal(command), async {
                    let req = request(&mut socket).await;
                    assert_eq!(req.body, RequestBody::ReadProposal { command });
                    let proposal = TaskProposal {
                        command: CommandId::from_uuid(Uuid::now_v7()),
                        device: "visitor".parse().unwrap(),
                        person: Uuid::now_v7().to_string(),
                        bot,
                        created_at: Timestamp(1),
                        expires_at: Timestamp(10),
                        submitted_at: Some(Timestamp(2)),
                        revoked_at: None,
                        prompt: Some("private".into()),
                        run: None,
                    };
                    codec::write(
                        &mut socket,
                        &ServerFrame::Response(ResponseFrame {
                            id: req.id,
                            body: ResponseBody::Proposal {
                                proposal: Box::new(proposal),
                            },
                        }),
                    )
                    .await
                    .unwrap();
                });
                assert!(matches!(answer, Err(CommandError::OutcomeUnknown)));
            } else {
                assert!(
                    client
                        .review_proposal_run(command, "worker".into())
                        .await
                        .is_err()
                );
                assert!(client.review_proposal_release(command).await.is_err());
                assert!(client.read_proposal(command).await.is_err());
                assert!(client.revoke_proposal(command).await.is_err());
            }
        };
        tokio::time::timeout(Duration::from_secs(3), checks)
            .await
            .unwrap();
    }
}
