//! Example-based tests of the turn lifecycle, through the public API.

mod support;

use botd_domain::{
    ClosedStatus, EngineCommand, Ignored, ItemContent, ItemOutcome, ItemResult, ItemStatus,
    PermissionMode, Priming, ProviderContent, ProviderInstanceId, Rejection, RequestResolution,
    ThreadCommand, ThreadEvent, ThreadStream, Timestamp, TurnCheckpoint, TurnOutcome, TurnPhase,
    Usage,
};
use serde_json::json;
use support::{
    THREAD, answer_main, approval, choose, client, create, engine, item, message, question,
    request, send, turn,
};

fn phase(stream: &ThreadStream, t: u8) -> TurnPhase {
    stream.thread().unwrap().turn(turn(t)).unwrap().phase()
}

/// A thread with turn 0 queued.
fn queued() -> ThreadStream {
    let mut stream = ThreadStream::new(THREAD);
    client(&mut stream, create()).unwrap();
    client(&mut stream, send(0, 0)).unwrap();
    stream
}

/// A thread with turn 0 running.
fn running() -> ThreadStream {
    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    stream
}

#[test]
fn a_turn_runs_from_message_to_completed() {
    let mut stream = queued();
    assert_eq!(phase(&stream, 0), TurnPhase::Queued);
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Starting);
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Running);
    engine(
        &mut stream,
        EngineCommand::RecordItem {
            turn: turn(0),
            item: item(1),
            content: ProviderContent::AssistantMessage {
                text: "done".to_owned(),
            },
            outcome: Some(ended(ClosedStatus::Completed, None)),
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Finishing);
    let checkpoint = TurnCheckpoint::Captured {
        commit: "abc123".to_owned(),
    };
    engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: checkpoint.clone(),
        },
    )
    .unwrap();
    let thread = stream.thread().unwrap();
    let settled = thread.turn(turn(0)).unwrap();
    assert_eq!(settled.phase(), TurnPhase::Completed);
    assert_eq!(settled.checkpoint(), Some(&checkpoint));
    let texts: Vec<_> = thread.items().iter().map(|i| i.content().clone()).collect();
    assert_eq!(
        texts,
        vec![
            ItemContent::UserMessage(message("message 0")),
            ItemContent::Provider(ProviderContent::AssistantMessage {
                text: "done".to_owned()
            }),
        ]
    );
}

#[test]
fn the_permission_mode_a_turn_starts_with_is_kept_when_the_thread_changes_it() {
    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    client(
        &mut stream,
        ThreadCommand::SetPermissionMode {
            mode: PermissionMode::FullAccess,
        },
    )
    .unwrap();
    let thread = stream.thread().unwrap();
    assert_eq!(thread.permission_mode(), PermissionMode::FullAccess);
    assert_eq!(
        thread
            .turn(turn(0))
            .unwrap()
            .settings()
            .unwrap()
            .permission_mode,
        PermissionMode::ApprovalRequired
    );
}

#[test]
fn an_approval_waits_on_the_user_and_an_answer_resumes_the_turn() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::WaitingOnUser);

    let wrong = client(
        &mut stream,
        ThreadCommand::AnswerRequest {
            request: request(0),
            answer: choose("maybe"),
        },
    );
    assert_eq!(
        wrong,
        Err(Rejection::AnswerDoesNotFit {
            request: request(0)
        })
    );

    client(
        &mut stream,
        ThreadCommand::AnswerRequest {
            request: request(0),
            answer: choose("allow"),
        },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Running);
    let resolved = stream.thread().unwrap().request(request(0)).unwrap();
    assert_eq!(
        resolved.resolution(),
        Some(&RequestResolution::Answered {
            answer: choose("allow")
        })
    );
}

#[test]
fn a_turn_keeps_waiting_until_its_last_request_is_resolved() {
    let mut stream = running();
    for (n, details) in [(0, approval()), (1, question())] {
        engine(
            &mut stream,
            EngineCommand::OpenRequest {
                turn: turn(0),
                request: request(n),
                details,
            },
        )
        .unwrap();
    }
    engine(
        &mut stream,
        EngineCommand::WithdrawRequest {
            request: request(0),
        },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::WaitingOnUser);
    client(
        &mut stream,
        ThreadCommand::AnswerRequest {
            request: request(1),
            answer: answer_main(),
        },
    )
    .unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Running);
}

#[test]
fn interrupting_a_waiting_turn_finishes_it_and_expires_its_requests() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    )
    .unwrap();
    let events = client(&mut stream, ThreadCommand::Interrupt { turn: turn(0) }).unwrap();
    assert_eq!(
        events[..2],
        [
            ThreadEvent::InterruptRequested { turn: turn(0) },
            ThreadEvent::TurnFinishing {
                turn: turn(0),
                outcome: TurnOutcome::Interrupted
            },
        ],
        "the provider is still owed an interrupt"
    );
    assert_eq!(phase(&stream, 0), TurnPhase::Finishing);
    let thread = stream.thread().unwrap();
    assert!(thread.turn(turn(0)).unwrap().interrupt_requested());
    assert_eq!(
        thread.request(request(0)).unwrap().resolution(),
        Some(&RequestResolution::Expired)
    );
    let late = client(
        &mut stream,
        ThreadCommand::AnswerRequest {
            request: request(0),
            answer: choose("allow"),
        },
    );
    assert_eq!(
        late,
        Err(Rejection::RequestNotOpen {
            request: request(0)
        })
    );
}

#[test]
fn interrupting_a_running_turn_is_recorded_and_the_provider_ends_it() {
    let mut stream = running();
    client(&mut stream, ThreadCommand::Interrupt { turn: turn(0) }).unwrap();
    assert_eq!(phase(&stream, 0), TurnPhase::Running);
    assert!(
        stream
            .thread()
            .unwrap()
            .turn(turn(0))
            .unwrap()
            .interrupt_requested()
    );
}

#[test]
fn a_queued_turn_cannot_be_interrupted() {
    let stream = queued();
    assert_eq!(
        stream.decide(&ThreadCommand::Interrupt { turn: turn(0) }),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Queued
        })
    );
}

fn cancel(t: u8) -> ThreadCommand {
    ThreadCommand::CancelQueuedTurn { turn: turn(t) }
}

#[test]
fn a_cancelled_turn_never_starts_and_the_next_queued_turn_moves_up() {
    let mut stream = running();
    client(&mut stream, send(1, 1)).unwrap();
    client(&mut stream, send(2, 2)).unwrap();
    client(&mut stream, send(3, 3)).unwrap();
    // Cancel the head of the queue and one behind it.
    assert_eq!(
        client(&mut stream, cancel(1)).unwrap(),
        [ThreadEvent::TurnCancelled { turn: turn(1) }]
    );
    client(&mut stream, cancel(3)).unwrap();
    assert_eq!(phase(&stream, 1), TurnPhase::Cancelled);
    assert_eq!(client(&mut stream, cancel(1)), Ok(vec![]), "idempotent");
    let thread = stream.thread().unwrap();
    assert_eq!(
        thread.next_queued_turn().map(botd_domain::Turn::id),
        Some(turn(2))
    );
    assert_eq!(
        thread.in_flight_turn().map(botd_domain::Turn::id),
        Some(turn(0))
    );
    assert!(TurnPhase::Cancelled.is_terminal() && !TurnPhase::Cancelled.is_settled());

    engine(&mut stream, EngineCommand::RecoverTurn { turn: turn(0) }).unwrap();
    assert_eq!(
        stream.decide_engine(&EngineCommand::StartTurn { turn: turn(1) }),
        Err(Rejection::WrongPhase {
            turn: turn(1),
            phase: TurnPhase::Cancelled
        })
    );
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(2) }).unwrap();
    assert_eq!(phase(&stream, 2), TurnPhase::Starting);
    let thread = stream.thread().unwrap();
    assert_eq!(thread.next_queued_turn(), None, "turn 3 is cancelled too");
    assert_eq!(thread.turn(turn(1)).unwrap().settings(), None);
    assert_eq!(thread.turn(turn(1)).unwrap().ordinal(), 2);
    // The cancelled message stays in the transcript.
    assert!(thread.item(item(1)).is_some());
}

#[test]
fn resending_a_cancelled_message_is_refused_and_its_prompt_reads_interrupted() {
    let mut stream = running();
    client(&mut stream, send(1, 1)).unwrap();
    assert_eq!(
        stream.decide(&send(1, 1)),
        Ok(vec![]),
        "a resend of a queued message changes nothing"
    );
    client(&mut stream, cancel(1)).unwrap();
    assert_eq!(
        stream.decide(&send(1, 1)),
        Err(Rejection::WrongPhase {
            turn: turn(1),
            phase: TurnPhase::Cancelled
        }),
        "the message will never run, so a resend is not a success"
    );
    let prompt = stream.thread().unwrap().item(item(1)).unwrap();
    assert_eq!(prompt.status(), ItemStatus::Interrupted);
    assert_eq!(
        stream.thread().unwrap().item(item(0)).unwrap().status(),
        ItemStatus::Completed,
        "a prompt whose turn started is completed"
    );
}

#[test]
fn only_a_queued_turn_can_be_cancelled_and_a_cancelled_turn_takes_no_provider_output() {
    let mut stream = running();
    assert_eq!(
        stream.decide(&cancel(0)),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Running
        })
    );
    assert_eq!(
        stream.decide(&cancel(9)),
        Err(Rejection::TurnNotFound { turn: turn(9) })
    );
    client(&mut stream, send(1, 1)).unwrap();
    client(&mut stream, cancel(1)).unwrap();
    let wrong = Err(Rejection::WrongPhase {
        turn: turn(1),
        phase: TurnPhase::Cancelled,
    });
    for cmd in [
        EngineCommand::ConfirmTurnStarted { turn: turn(1) },
        EngineCommand::ReportTurnEnded {
            turn: turn(1),
            outcome: TurnOutcome::Completed,
        },
        EngineCommand::SettleTurn {
            turn: turn(1),
            checkpoint: TurnCheckpoint::NotCaptured,
        },
        EngineCommand::RecordItem {
            turn: turn(1),
            item: item(5),
            content: command(),
            outcome: Some(ended(ClosedStatus::Completed, None)),
        },
        EngineCommand::OpenRequest {
            turn: turn(1),
            request: request(0),
            details: approval(),
        },
    ] {
        assert_eq!(stream.decide_engine(&cmd), wrong, "{cmd:?}");
    }
    assert_eq!(
        stream.decide(&ThreadCommand::Interrupt { turn: turn(1) }),
        Ok(vec![]),
        "nothing runs, so there is nothing to interrupt"
    );
    assert_eq!(
        stream.decide_engine(&EngineCommand::RecoverTurn { turn: turn(1) }),
        Ok(vec![])
    );
}

#[test]
fn a_cancel_that_does_not_fit_is_ignored() {
    let mut stream = running();
    let before = stream.thread().unwrap().clone();
    assert_eq!(
        stream.apply(&ThreadEvent::TurnCancelled { turn: turn(0) }, Timestamp(9)),
        Err(Ignored::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Running
        })
    );
    assert_eq!(stream.thread().unwrap(), &before);
}

#[test]
fn only_one_turn_is_in_flight_and_queued_turns_start_in_order() {
    let mut stream = running();
    client(&mut stream, send(1, 1)).unwrap();
    client(&mut stream, send(2, 2)).unwrap();
    assert_eq!(
        stream.decide_engine(&EngineCommand::StartTurn { turn: turn(1) }),
        Err(Rejection::AnotherTurnUnsettled { turn: turn(0) })
    );
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        },
    )
    .unwrap();
    assert_eq!(
        stream.decide_engine(&EngineCommand::StartTurn { turn: turn(2) }),
        Err(Rejection::NotNextInQueue { turn: turn(2) })
    );
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(1) }).unwrap();
    assert_eq!(phase(&stream, 1), TurnPhase::Starting);
}

#[test]
fn illegal_lifecycle_steps_are_rejected_and_change_nothing() {
    let stream = queued();
    let cases = [
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        },
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        },
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    ];
    for command in cases {
        assert!(
            matches!(
                stream.decide_engine(&command),
                Err(Rejection::WrongPhase {
                    phase: TurnPhase::Queued,
                    ..
                })
            ),
            "{command:?}"
        );
    }

    let mut starting = queued();
    engine(&mut starting, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    assert!(matches!(
        starting.decide_engine(&EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        }),
        Err(Rejection::WrongPhase {
            phase: TurnPhase::Starting,
            ..
        })
    ));
}

#[test]
fn a_failed_checkpoint_is_recorded_and_the_turn_still_settles() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Failed {
                message: "rate limited".to_owned(),
            },
        },
    )
    .unwrap();
    let failed = TurnCheckpoint::Failed {
        reason: "timeout".to_owned(),
    };
    engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: failed.clone(),
        },
    )
    .unwrap();
    let settled = stream.thread().unwrap().turn(turn(0)).unwrap().clone();
    assert_eq!(settled.phase(), TurnPhase::Failed);
    assert_eq!(settled.checkpoint(), Some(&failed));
}

#[test]
fn settling_closes_items_still_in_progress() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::RecordItem {
            turn: turn(0),
            item: item(1),
            content: ProviderContent::Command {
                command: "cargo test".to_owned(),
            },
            outcome: None,
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Interrupted,
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        },
    )
    .unwrap();
    assert_eq!(
        stream.thread().unwrap().item(item(1)).unwrap().status(),
        ItemStatus::Interrupted
    );
}

#[test]
fn recovery_settles_an_unfinished_turn_as_interrupted_without_a_checkpoint() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    )
    .unwrap();
    client(&mut stream, send(1, 1)).unwrap();
    engine(&mut stream, EngineCommand::RecoverTurn { turn: turn(0) }).unwrap();
    let thread = stream.thread().unwrap();
    let recovered = thread.turn(turn(0)).unwrap();
    assert_eq!(recovered.phase(), TurnPhase::Interrupted);
    assert_eq!(recovered.checkpoint(), Some(&TurnCheckpoint::NotCaptured));
    assert_eq!(
        thread.request(request(0)).unwrap().resolution(),
        Some(&RequestResolution::Expired)
    );
    assert_eq!(thread.turn(turn(1)).unwrap().phase(), TurnPhase::Queued);
}

#[test]
fn recovery_keeps_the_status_the_provider_already_reported() {
    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        },
    )
    .unwrap();
    engine(&mut stream, EngineCommand::RecoverTurn { turn: turn(0) }).unwrap();
    let recovered = stream.thread().unwrap().turn(turn(0)).unwrap().clone();
    assert_eq!(recovered.phase(), TurnPhase::Completed);
    assert_eq!(recovered.checkpoint(), Some(&TurnCheckpoint::NotCaptured));
}

#[test]
fn an_item_cannot_change_turn_kind_or_reopen() {
    let mut stream = running();
    let message = ProviderContent::AssistantMessage {
        text: "hi".to_owned(),
    };
    engine(
        &mut stream,
        EngineCommand::RecordItem {
            turn: turn(0),
            item: item(1),
            content: message,
            outcome: Some(ended(ClosedStatus::Completed, None)),
        },
    )
    .unwrap();
    let reopened = stream.decide_engine(&EngineCommand::RecordItem {
        turn: turn(0),
        item: item(1),
        content: ProviderContent::AssistantMessage {
            text: "hi again".to_owned(),
        },
        outcome: None,
    });
    assert_eq!(reopened, Err(Rejection::ItemConflict { item: item(1) }));
}

#[test]
fn an_empty_message_is_rejected() {
    let mut stream = ThreadStream::new(THREAD);
    client(&mut stream, create()).unwrap();
    let empty = stream.decide(&ThreadCommand::SendMessage {
        turn: turn(0),
        item: item(0),
        message: message("  "),
    });
    assert_eq!(empty, Err(Rejection::EmptyMessage));
}

#[test]
fn commands_on_a_thread_that_does_not_exist_are_rejected() {
    let stream = ThreadStream::new(THREAD);
    assert_eq!(stream.decide(&send(0, 0)), Err(Rejection::NotCreated));
    assert_eq!(
        stream.decide_engine(&EngineCommand::StartTurn { turn: turn(0) }),
        Err(Rejection::NotCreated)
    );
}

fn command() -> ProviderContent {
    ProviderContent::Command {
        command: "cat big.log".to_owned(),
    }
}

/// A tool call whose input holds `content`, as Claude's Write tool does.
fn write_tool(content: &str) -> ProviderContent {
    ProviderContent::Tool {
        name: "Write".to_owned(),
        input: json!({"file_path": "big.txt", "content": content}),
    }
}

fn record(item_n: u8, content: ProviderContent, outcome: Option<ItemOutcome>) -> EngineCommand {
    EngineCommand::RecordItem {
        turn: turn(0),
        item: item(item_n),
        content,
        outcome,
    }
}

fn ended(status: ClosedStatus, result: Option<ItemResult>) -> ItemOutcome {
    ItemOutcome { status, result }
}

fn close(item_n: u8, status: ClosedStatus, result: Option<ItemResult>) -> EngineCommand {
    EngineCommand::CloseItem {
        turn: turn(0),
        item: item(item_n),
        outcome: ended(status, result),
    }
}

fn exited(output: &str, code: i32) -> ItemResult {
    ItemResult::Command {
        output: output.to_owned(),
        exit_code: Some(code),
    }
}

fn stored_bytes(events: &[ThreadEvent]) -> usize {
    events
        .iter()
        .map(|e| serde_json::to_vec(e).unwrap().len())
        .sum()
}

#[test]
fn closing_an_item_with_a_result_stores_the_result_and_not_the_input_again() {
    let mut stream = running();
    let big = "x".repeat(1_000_000);
    let opened = engine(&mut stream, record(1, write_tool(&big), None)).unwrap();
    assert!(stored_bytes(&opened) > 1_000_000);
    let result = ItemResult::Tool {
        output: json!("File created successfully at: big.txt"),
        is_error: false,
    };
    let closed = engine(
        &mut stream,
        close(1, ClosedStatus::Completed, Some(result.clone())),
    )
    .unwrap();
    assert_eq!(
        closed,
        [ThreadEvent::ItemClosed {
            turn: turn(0),
            item: item(1),
            outcome: ended(ClosedStatus::Completed, Some(result.clone())),
        }]
    );
    assert!(
        stored_bytes(&closed) < 1_000,
        "{} bytes",
        stored_bytes(&closed)
    );
    let item = stream.thread().unwrap().item(item(1)).unwrap();
    assert_eq!(item.content(), &ItemContent::Provider(write_tool(&big)));
    assert_eq!(item.status(), ItemStatus::Completed);
    assert_eq!(item.result(), Some(&result));
}

#[test]
fn settling_closes_an_open_item_without_storing_its_body_again() {
    let mut stream = running();
    let big = "x".repeat(1_000_000);
    engine(&mut stream, record(1, write_tool(&big), None)).unwrap();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Interrupted,
        },
    )
    .unwrap();
    let settled = engine(
        &mut stream,
        EngineCommand::SettleTurn {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        },
    )
    .unwrap();
    assert_eq!(
        settled[0],
        ThreadEvent::ItemClosed {
            turn: turn(0),
            item: item(1),
            outcome: ended(ClosedStatus::Interrupted, None),
        }
    );
    assert!(
        stored_bytes(&settled) < 1_000,
        "{} bytes",
        stored_bytes(&settled)
    );
    let closed = stream.thread().unwrap().item(item(1)).unwrap();
    assert_eq!(closed.status(), ItemStatus::Interrupted);
    assert_eq!(closed.result(), None);
}

#[test]
fn recovery_closes_open_items_by_status_only() {
    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    let recovered = engine(&mut stream, EngineCommand::RecoverTurn { turn: turn(0) }).unwrap();
    assert!(
        recovered
            .iter()
            .all(|e| !matches!(e, ThreadEvent::ItemRecorded { .. })),
        "{recovered:?}"
    );
    assert!(recovered.contains(&ThreadEvent::ItemClosed {
        turn: turn(0),
        item: item(1),
        outcome: ended(ClosedStatus::Interrupted, None),
    }));
}

#[test]
fn an_open_items_input_is_final_and_it_closes_only_through_close_item() {
    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    let edited = ProviderContent::Command {
        command: "cat big.log | head".to_owned(),
    };
    let done = Some(ended(ClosedStatus::Completed, Some(exited("ok", 0))));
    for outcome in [None, done.clone()] {
        assert_eq!(
            stream.decide_engine(&record(1, edited.clone(), outcome.clone())),
            Err(Rejection::ProgressNotStored { item: item(1) }),
            "{outcome:?}"
        );
    }
    assert_eq!(
        stream.decide_engine(&record(1, command(), done)),
        Err(Rejection::ItemConflict { item: item(1) })
    );
    assert_eq!(
        stream.decide_engine(&record(1, write_tool("x"), None)),
        Err(Rejection::ItemConflict { item: item(1) }),
        "a change of kind is a conflict, not progress"
    );
    assert_eq!(
        stream.decide_engine(&record(1, command(), None)),
        Ok(vec![])
    );
}

#[test]
fn a_close_is_idempotent_and_then_final() {
    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    let done = close(1, ClosedStatus::Completed, Some(exited("ok", 0)));
    assert_eq!(engine(&mut stream, done.clone()).unwrap().len(), 1);
    assert_eq!(stream.decide_engine(&done), Ok(vec![]));
    for other in [
        close(1, ClosedStatus::Completed, Some(exited("other", 0))),
        close(1, ClosedStatus::Failed, Some(exited("ok", 0))),
        close(1, ClosedStatus::Failed, None),
    ] {
        assert_eq!(
            stream.decide_engine(&other),
            Err(Rejection::ItemConflict { item: item(1) }),
            "{other:?}"
        );
    }

    engine(
        &mut stream,
        record(2, command(), Some(ended(ClosedStatus::Failed, None))),
    )
    .unwrap();
    assert_eq!(
        stream.decide_engine(&close(2, ClosedStatus::Failed, None)),
        Ok(vec![]),
        "an item recorded closed already holds that close"
    );
}

#[test]
fn a_close_must_name_a_recorded_item_and_fit_its_kind() {
    let mut stream = running();
    assert_eq!(
        stream.decide_engine(&close(1, ClosedStatus::Completed, None)),
        Err(Rejection::ItemNotFound { item: item(1) })
    );
    engine(&mut stream, record(1, command(), None)).unwrap();
    let tool_result = Some(ItemResult::Tool {
        output: json!(1),
        is_error: false,
    });
    assert_eq!(
        stream.decide_engine(&close(1, ClosedStatus::Completed, tool_result)),
        Err(Rejection::ItemConflict { item: item(1) })
    );
    engine(
        &mut stream,
        record(2, ProviderContent::FileChange { files: vec![] }, None),
    )
    .unwrap();
    assert_eq!(
        stream.decide_engine(&close(2, ClosedStatus::Completed, Some(exited("", 0)))),
        Err(Rejection::ItemConflict { item: item(2) })
    );
    assert_eq!(
        stream.decide_engine(&close(0, ClosedStatus::Completed, None)),
        Err(Rejection::ItemConflict { item: item(0) }),
        "the prompt is a user message"
    );
}

#[test]
fn an_item_recorded_already_over_keeps_its_result() {
    let mut stream = running();
    let output = exited("test result: ok", 0);
    let recorded = engine(
        &mut stream,
        record(
            1,
            command(),
            Some(ended(ClosedStatus::Completed, Some(output.clone()))),
        ),
    )
    .unwrap();
    assert_eq!(recorded.len(), 1, "no close follows: {recorded:?}");
    let thread = stream.thread().unwrap();
    let done = thread.item(item(1)).unwrap();
    assert_eq!(done.status(), ItemStatus::Completed);
    assert_eq!(done.result(), Some(&output));
    assert_eq!(thread.turn(turn(0)).unwrap().phase(), TurnPhase::Running);
    let same = record(
        1,
        command(),
        Some(ended(ClosedStatus::Completed, Some(output))),
    );
    assert_eq!(stream.decide_engine(&same), Ok(vec![]));

    let failed_tool = ItemResult::Tool {
        output: json!("permission denied"),
        is_error: true,
    };
    engine(
        &mut stream,
        record(
            2,
            write_tool("x"),
            Some(ended(ClosedStatus::Failed, Some(failed_tool.clone()))),
        ),
    )
    .unwrap();
    let failed = stream.thread().unwrap().item(item(2)).unwrap();
    assert_eq!(failed.status(), ItemStatus::Failed);
    assert_eq!(failed.result(), Some(&failed_tool));
}

#[test]
fn a_completed_command_or_tool_must_carry_its_result() {
    let mut stream = running();
    let completed = Some(ended(ClosedStatus::Completed, None));
    for (n, content) in [(1, command()), (2, write_tool("x"))] {
        assert_eq!(
            stream.decide_engine(&record(n, content.clone(), completed.clone())),
            Err(Rejection::ResultMissing { item: item(n) }),
            "{content:?}"
        );
        engine(&mut stream, record(n, content, None)).unwrap();
        assert_eq!(
            stream.decide_engine(&close(n, ClosedStatus::Completed, None)),
            Err(Rejection::ResultMissing { item: item(n) })
        );
    }
    // No output is a deliberate answer only for an item that did not complete.
    engine(
        &mut stream,
        record(3, command(), Some(ended(ClosedStatus::Failed, None))),
    )
    .unwrap();
    engine(&mut stream, close(1, ClosedStatus::Interrupted, None)).unwrap();
    // Kinds that never have a result complete without one.
    engine(
        &mut stream,
        record(
            4,
            ProviderContent::Plan {
                text: "1. fix".to_owned(),
            },
            completed.clone(),
        ),
    )
    .unwrap();
    assert_eq!(
        stream.decide_engine(&record(
            5,
            ProviderContent::Plan {
                text: "2. test".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, Some(exited("", 0)))),
        )),
        Err(Rejection::ItemConflict { item: item(5) }),
        "a result of another kind"
    );

    let before = stream.thread().unwrap().clone();
    let forged = ThreadEvent::ItemRecorded {
        turn: turn(0),
        item: item(6),
        content: command(),
        outcome: completed,
    };
    assert_eq!(
        apply_raw(&mut stream, &forged),
        Err(Ignored::ItemConflict(item(6)))
    );
    assert_eq!(stream.thread().unwrap(), &before);
}

/// Applies an event as a rebuild would, without `decide` vouching for it.
fn apply_raw(stream: &mut ThreadStream, event: &ThreadEvent) -> Result<(), Ignored> {
    let result = stream.apply(event, Timestamp(0));
    stream.assert_consistent();
    result
}

#[test]
fn apply_ignores_a_close_that_does_not_fit_or_comes_twice() {
    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    let close = |status, result| ThreadEvent::ItemClosed {
        turn: turn(0),
        item: item(1),
        outcome: ended(status, result),
    };
    let tool_result = Some(ItemResult::Tool {
        output: json!(1),
        is_error: false,
    });
    let before = stream.thread().unwrap().clone();
    assert_eq!(
        apply_raw(&mut stream, &close(ClosedStatus::Completed, tool_result)),
        Err(Ignored::ItemConflict(item(1)))
    );
    assert_eq!(stream.thread().unwrap(), &before);

    assert_eq!(
        apply_raw(
            &mut stream,
            &close(ClosedStatus::Failed, Some(exited("boom", 1)))
        ),
        Ok(())
    );
    let after = stream.thread().unwrap().clone();
    assert_eq!(
        apply_raw(
            &mut stream,
            &close(ClosedStatus::Completed, Some(exited("ok", 0)))
        ),
        Err(Ignored::ItemConflict(item(1)))
    );
    assert_eq!(stream.thread().unwrap(), &after);
    let closed = after.item(item(1)).unwrap();
    assert_eq!(closed.status(), ItemStatus::Failed);
    assert_eq!(closed.result(), Some(&exited("boom", 1)));
}

#[test]
fn apply_ignores_a_second_record_of_an_item() {
    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    let before = stream.thread().unwrap().clone();
    for (content, outcome) in [
        (
            ProviderContent::AssistantMessage {
                text: "hi".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, None)),
        ),
        (
            ProviderContent::Command {
                command: "ls".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, Some(exited("", 0)))),
        ),
        (command(), None),
    ] {
        let again = ThreadEvent::ItemRecorded {
            turn: turn(0),
            item: item(1),
            content,
            outcome,
        };
        assert_eq!(
            apply_raw(&mut stream, &again),
            Err(Ignored::ItemExists(item(1)))
        );
        assert_eq!(stream.thread().unwrap(), &before);
    }
}

#[test]
fn apply_refuses_to_settle_a_turn_with_an_open_item_or_request() {
    let settled = ThreadEvent::TurnSettled {
        turn: turn(0),
        checkpoint: TurnCheckpoint::NotCaptured,
    };
    let finishing = ThreadEvent::TurnFinishing {
        turn: turn(0),
        outcome: TurnOutcome::Completed,
    };

    let mut stream = running();
    engine(&mut stream, record(1, command(), None)).unwrap();
    apply_raw(&mut stream, &finishing).unwrap();
    assert_eq!(
        apply_raw(&mut stream, &settled),
        Err(Ignored::TurnHasOpenWork(turn(0)))
    );
    assert_eq!(phase(&stream, 0), TurnPhase::Finishing);

    let mut stream = running();
    engine(
        &mut stream,
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    )
    .unwrap();
    apply_raw(&mut stream, &finishing).unwrap();
    assert_eq!(
        apply_raw(&mut stream, &settled),
        Err(Ignored::TurnHasOpenWork(turn(0)))
    );
    assert_eq!(phase(&stream, 0), TurnPhase::Finishing);
}

#[test]
fn a_resolved_request_names_its_turn() {
    let mut stream = running();
    client(&mut stream, send(1, 1)).unwrap();
    engine(
        &mut stream,
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
    )
    .unwrap();
    let wrong_turn = ThreadEvent::RequestResolved {
        turn: turn(1),
        request: request(0),
        resolution: RequestResolution::Withdrawn,
    };
    assert_eq!(
        apply_raw(&mut stream.clone(), &wrong_turn),
        Err(Ignored::RequestNotFound(request(0)))
    );
    let answered = client(
        &mut stream,
        ThreadCommand::AnswerRequest {
            request: request(0),
            answer: choose("allow"),
        },
    )
    .unwrap();
    assert!(matches!(
        answered[..],
        [ThreadEvent::RequestResolved { turn: t, .. }] if t == turn(0)
    ));
}

#[test]
fn provider_output_for_a_starting_turn_moves_it_to_running_first() {
    let outputs = [
        record(
            1,
            ProviderContent::AssistantMessage {
                text: "hi".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, None)),
        ),
        EngineCommand::OpenRequest {
            turn: turn(0),
            request: request(0),
            details: approval(),
        },
        EngineCommand::RecordUsage {
            turn: turn(0),
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                ..Usage::default()
            },
        },
    ];
    for output in outputs {
        let mut stream = queued();
        engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
        let events = engine(&mut stream, output.clone()).unwrap();
        assert_eq!(
            events[0],
            ThreadEvent::TurnRunning { turn: turn(0) },
            "{output:?}"
        );
        assert_eq!(events.len(), 2, "{output:?}");
        assert!(
            matches!(
                phase(&stream, 0),
                TurnPhase::Running | TurnPhase::WaitingOnUser
            ),
            "{output:?}"
        );
    }
}

#[test]
fn only_a_failure_finishes_a_turn_that_never_ran() {
    for outcome in [TurnOutcome::Completed, TurnOutcome::Interrupted] {
        let mut stream = queued();
        engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
        let events = engine(
            &mut stream,
            EngineCommand::ReportTurnEnded {
                turn: turn(0),
                outcome: outcome.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            events,
            [
                ThreadEvent::TurnRunning { turn: turn(0) },
                ThreadEvent::TurnFinishing {
                    turn: turn(0),
                    outcome
                }
            ]
        );
    }

    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    let failed = TurnOutcome::Failed {
        message: "no session".to_owned(),
    };
    let events = engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: failed.clone(),
        },
    )
    .unwrap();
    assert_eq!(
        events,
        [ThreadEvent::TurnFinishing {
            turn: turn(0),
            outcome: failed
        }]
    );

    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    let completed_without_running = ThreadEvent::TurnFinishing {
        turn: turn(0),
        outcome: TurnOutcome::Completed,
    };
    assert_eq!(
        stream.apply(&completed_without_running, Timestamp(0)),
        Err(Ignored::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Starting
        })
    );
    assert_eq!(phase(&stream, 0), TurnPhase::Starting);
}

#[test]
fn the_engine_cannot_overwrite_a_user_message() {
    let stream = running();
    let forged = stream.decide_engine(&record(
        0,
        ProviderContent::AssistantMessage {
            text: "forged".to_owned(),
        },
        Some(ended(ClosedStatus::Completed, None)),
    ));
    assert_eq!(forged, Err(Rejection::ItemConflict { item: item(0) }));
}

#[test]
fn a_turn_the_provider_confirmed_has_its_prompt_delivered() {
    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    let starting = stream.thread().unwrap().turn(turn(0)).unwrap();
    assert!(!starting.reached_running());
    assert!(!starting.prompt_delivered());
    engine(
        &mut stream,
        EngineCommand::ConfirmTurnStarted { turn: turn(0) },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::ReportTurnEnded {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        },
    )
    .unwrap();
    let finishing = stream.thread().unwrap().turn(turn(0)).unwrap();
    assert!(finishing.reached_running());
    assert!(finishing.prompt_delivered());
}

#[test]
fn a_dropped_prompt_is_recorded_once_and_not_delivered() {
    let mut stream = running();
    let dropped = EngineCommand::ReportPromptDropped { turn: turn(0) };
    assert_eq!(
        stream.decide_engine(&dropped),
        Ok(vec![ThreadEvent::PromptDropped { turn: turn(0) }])
    );
    engine(&mut stream, dropped.clone()).unwrap();
    assert_eq!(stream.decide_engine(&dropped), Ok(vec![]));
    let t = stream.thread().unwrap().turn(turn(0)).unwrap();
    assert!(t.reached_running());
    assert!(t.prompt_dropped());
    assert!(!t.prompt_delivered());
}

#[test]
fn a_queued_turn_cannot_have_its_prompt_dropped() {
    let stream = queued();
    assert_eq!(
        stream.decide_engine(&EngineCommand::ReportPromptDropped { turn: turn(0) }),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Queued
        })
    );
}

#[test]
fn binding_a_native_thread_replaces_the_previous_one() {
    let mut stream = queued();
    let bind = |provider: &str, n: &str| EngineCommand::BindNativeThread {
        provider: ProviderInstanceId(provider.to_owned()),
        native: botd_domain::NativeThreadRef(n.to_owned()),
    };
    assert_eq!(stream.thread().unwrap().native_thread(), None);
    engine(&mut stream, bind("fake", "a")).unwrap();
    assert_eq!(stream.decide_engine(&bind("fake", "a")), Ok(vec![]));
    engine(&mut stream, bind("fake", "b")).unwrap();
    let thread = stream.thread().unwrap();
    assert_eq!(
        thread.native_thread().map(|n| n.native.0.as_str()),
        Some("b")
    );
    assert_eq!(
        thread
            .resumable_by(&ProviderInstanceId("fake".to_owned()))
            .map(|n| n.0.as_str()),
        Some("b")
    );
}

#[test]
fn a_native_thread_is_resumable_only_by_the_instance_that_bound_it() {
    let mut stream = queued();
    let bind = |provider: &str| EngineCommand::BindNativeThread {
        provider: ProviderInstanceId(provider.to_owned()),
        native: botd_domain::NativeThreadRef("same".to_owned()),
    };
    engine(&mut stream, bind("work")).unwrap();
    let thread = stream.thread().unwrap();
    assert_eq!(
        thread.resumable_by(&ProviderInstanceId("personal".to_owned())),
        None
    );
    // The same reference from another instance is a new binding.
    assert_eq!(stream.decide_engine(&bind("personal")).unwrap().len(), 1);
}

fn priming(decision: &str) -> Priming {
    Priming {
        decision_id: decision.to_owned(),
        refs: vec!["0193a1b2".to_owned()],
    }
}

#[test]
fn a_starting_turn_records_what_it_was_primed_with_once() {
    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    let record = EngineCommand::RecordPriming {
        turn: turn(0),
        priming: priming("d1"),
    };
    assert_eq!(
        stream.decide_engine(&record),
        Ok(vec![ThreadEvent::TurnPrimed {
            turn: turn(0),
            priming: priming("d1"),
        }])
    );
    engine(&mut stream, record.clone()).unwrap();
    assert_eq!(stream.decide_engine(&record), Ok(vec![]));
    let t = stream.thread().unwrap().turn(turn(0)).unwrap();
    assert_eq!(t.priming(), Some(&priming("d1")));
}

#[test]
fn a_turn_keeps_the_priming_it_was_first_recorded_with() {
    let mut stream = queued();
    engine(&mut stream, EngineCommand::StartTurn { turn: turn(0) }).unwrap();
    engine(
        &mut stream,
        EngineCommand::RecordPriming {
            turn: turn(0),
            priming: priming("d1"),
        },
    )
    .unwrap();
    assert_eq!(
        stream.decide_engine(&EngineCommand::RecordPriming {
            turn: turn(0),
            priming: priming("d2"),
        }),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Starting
        })
    );
}

#[test]
fn a_turn_is_primed_only_while_it_starts() {
    let record = EngineCommand::RecordPriming {
        turn: turn(0),
        priming: priming("d1"),
    };
    assert_eq!(
        queued().decide_engine(&record),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Queued
        })
    );
    assert_eq!(
        running().decide_engine(&record),
        Err(Rejection::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Running
        })
    );
}

#[test]
fn a_replaced_thread_is_archived_once() {
    let mut stream = queued();
    assert_eq!(
        stream.decide_engine(&EngineCommand::ArchiveReplaced),
        Ok(vec![ThreadEvent::ThreadArchived])
    );
    engine(&mut stream, EngineCommand::ArchiveReplaced).unwrap();
    assert_eq!(
        stream.decide_engine(&EngineCommand::ArchiveReplaced),
        Ok(vec![])
    );
    assert!(stream.thread().unwrap().is_archived());
}
