//! The mapping, run over the CLI lines of the replay fixtures.

use botd_provider::domain::{
    ApprovalAction, ClosedStatus, DeltaChannel, FileChange, FileChangeKind, ItemOutcome,
    ItemResult, ProviderContent, RequestDetails, ThreadId, TurnId, TurnOutcome, Usage,
};
use botd_provider::{ProviderEvent, ThreadDisposition, ids};
use serde_json::json;

use crate::turn::{Mapper, Step};
use crate::wire::Line;

const THREAD: ThreadId = ThreadId::from_u128(7);
const TURN: TurnId = TurnId::from_u128(1);
const UUID: &str = "00000000-0000-0000-0000-000000000001";
const NATIVE: &str = "6f1c2d3e-0000-4000-8000-0000000000aa";

/// Every `emit` line of a script, as the CLI would write it in `TURN`.
fn lines(script: &str) -> Vec<Line> {
    script
        .lines()
        .filter_map(|l| l.strip_prefix("emit "))
        .map(|l| serde_json::from_str(&l.replace("$UUID", UUID)).expect(l))
        .collect()
}

/// Runs a mapper with `TURN` begun over the script's lines.
fn replay(script: &str) -> (Mapper, Vec<Step>) {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    mapper.begin(TURN, UUID.to_owned());
    let steps = lines(script)
        .into_iter()
        .flat_map(|l| mapper.on_line(l))
        .collect();
    (mapper, steps)
}

fn events(steps: &[Step]) -> Vec<ProviderEvent> {
    steps
        .iter()
        .filter_map(|s| match s {
            Step::Emit(ProviderEvent::Status(_)) => None,
            Step::Emit(e) => Some(e.clone()),
            _ => None,
        })
        .collect()
}

fn item(native: &str) -> botd_provider::domain::ItemId {
    ids::item(THREAD, TURN, native)
}

fn done(result: Option<ItemResult>) -> ItemOutcome {
    ItemOutcome {
        status: ClosedStatus::Completed,
        result,
    }
}

#[test]
#[allow(clippy::too_many_lines, reason = "one exact event sequence")]
fn a_turn_maps_to_items_deltas_usage_and_its_end() {
    let (mapper, steps) = replay(include_str!("../tests/fixtures/turn.script"));
    let text = |text: &str| ProviderContent::AssistantMessage {
        text: text.to_owned(),
    };
    let delta = |text: &str| {
        ProviderEvent::Delta(botd_provider::domain::Delta {
            thread: THREAD,
            turn: TURN,
            item: item("msg_01TtyThreeTurnOneAAAA:0"),
            channel: DeltaChannel::AssistantText,
            text: text.to_owned(),
        })
    };
    let recorded = |native: &str, content, outcome| ProviderEvent::Item {
        thread: THREAD,
        turn: TURN,
        item: item(native),
        content,
        outcome,
    };
    let closed = |native: &str, outcome| ProviderEvent::ItemClosed {
        thread: THREAD,
        turn: TURN,
        item: item(native),
        outcome,
    };
    assert_eq!(
        events(&steps),
        vec![
            ProviderEvent::TurnStarted {
                thread: THREAD,
                turn: TURN
            },
            delta("Let me look"),
            delta(" at the tests."),
            // The settled text is the item the deltas streamed.
            recorded(
                "msg_01TtyThreeTurnOneAAAA:0",
                text("Let me look at the tests."),
                Some(done(None))
            ),
            recorded(
                "toolu_01Bash",
                ProviderContent::Command {
                    command: "cargo test".to_owned()
                },
                None
            ),
            closed(
                "toolu_01Bash",
                ItemOutcome {
                    status: ClosedStatus::Failed,
                    result: Some(ItemResult::Command {
                        output: "test result: FAILED. 1 passed; 1 failed".to_owned(),
                        exit_code: None,
                    }),
                }
            ),
            recorded(
                "msg_01TtyThreeTurnOneBBBB:0",
                ProviderContent::Reasoning {
                    text: "The assertion is off by one.".to_owned()
                },
                Some(done(None))
            ),
            recorded(
                "toolu_01Edit",
                ProviderContent::FileChange {
                    files: vec![FileChange {
                        path: "/work/src/lib.rs".to_owned(),
                        change: FileChangeKind::Modify,
                    }]
                },
                None
            ),
            closed("toolu_01Edit", done(None)),
            recorded(
                "toolu_01Grep",
                ProviderContent::Tool {
                    name: "Grep".to_owned(),
                    input: json!({"pattern": "fn main"}),
                },
                None
            ),
            closed(
                "toolu_01Grep",
                done(Some(ItemResult::Tool {
                    output: json!([{"type": "text", "text": "src/main.rs"}]),
                    is_error: false,
                }))
            ),
            recorded(
                "msg_01TtyThreeTurnOneCCCC:1",
                text("Fixed the off-by-one."),
                Some(done(None))
            ),
            ProviderEvent::Usage {
                thread: THREAD,
                turn: TURN,
                usage: Usage {
                    input_tokens: 6 + 240 + 4096,
                    cache_read_tokens: 4096,
                    cache_write_tokens: 240,
                    output_tokens: 57,
                },
            },
            ProviderEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Completed,
                disposition: ThreadDisposition::Reusable,
                prompt_dropped: false,
            },
        ]
    );
    assert_eq!(mapper.signal().turn, None);
}

#[test]
fn a_permission_prompt_opens_a_request_with_claudes_own_options_and_a_cancel_withdraws_it() {
    let (_, steps) = replay(include_str!("../tests/fixtures/approval.script"));
    let opened: Vec<_> = events(&steps)
        .into_iter()
        .filter_map(|e| match e {
            ProviderEvent::RequestOpened {
                request, details, ..
            } => Some((request, details)),
            _ => None,
        })
        .collect();
    let [(first, details), (second, _)] = opened.as_slice() else {
        panic!("two requests: {opened:?}");
    };
    assert_eq!(*first, ids::request(THREAD, TURN, "perm-7"));
    let RequestDetails::Approval {
        action,
        summary,
        options,
    } = details
    else {
        panic!("an approval: {details:?}");
    };
    assert_eq!(*action, ApprovalAction::Command);
    assert_eq!(summary, "Bash: rm -rf target");
    let ids: Vec<_> = options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["allow", "deny"]);
    assert!(events(&steps).contains(&ProviderEvent::RequestWithdrawn {
        thread: THREAD,
        turn: TURN,
        request: *second,
    }));
}

#[test]
fn a_control_request_botd_does_not_handle_is_refused_not_left_waiting() {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    let line: Line = serde_json::from_value(json!({
        "type": "control_request",
        "request_id": "hook-1",
        "request": {"subtype": "hook_callback", "callback_id": "x"},
    }))
    .unwrap();
    let steps = mapper.on_line(line);
    let [Step::Reply(reply)] = steps.as_slice() else {
        panic!("one reply: {steps:?}");
    };
    assert_eq!(reply["response"]["subtype"], "error");
    assert_eq!(reply["response"]["request_id"], "hook-1");
}

#[test]
fn an_interrupted_turn_ends_interrupted_whatever_the_result_says() {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    mapper.begin(TURN, UUID.to_owned());
    let mut steps = Vec::new();
    for line in lines(include_str!("../tests/fixtures/interrupt.script")) {
        if matches!(line, Line::ControlResponse { .. }) {
            assert!(mapper.request_interrupt(TURN));
        }
        steps.extend(mapper.on_line(line));
    }
    let ended = events(&steps).pop();
    assert!(
        matches!(
            ended,
            Some(ProviderEvent::TurnEnded {
                outcome: TurnOutcome::Interrupted,
                ..
            })
        ),
        "{ended:?}"
    );
}

/// The lines CLI 2.1.348 wrote for a turn it had no credential for.
#[test]
fn a_rejected_credential_fails_the_turn_with_the_clis_words_and_no_reply_item() {
    let (_, steps) = replay(include_str!("../tests/fixtures/rejected-credential.script"));
    let events = events(&steps);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ProviderEvent::Item { .. })),
        "{events:?}"
    );
    assert_eq!(
        events.last(),
        Some(&ProviderEvent::TurnEnded {
            thread: THREAD,
            turn: TURN,
            outcome: TurnOutcome::Failed {
                message: "Not logged in · Please run /login".to_owned()
            },
            disposition: ThreadDisposition::Reusable,
            prompt_dropped: false,
        })
    );
}

#[test]
fn a_process_that_exits_mid_turn_closes_its_tools_and_breaks_the_thread() {
    let (mut mapper, _) = replay(include_str!("../tests/fixtures/crash.script"));
    let events = mapper.on_exit("Error: the API connection was reset\n");
    assert_eq!(
        events,
        vec![
            ProviderEvent::ItemClosed {
                thread: THREAD,
                turn: TURN,
                item: item("toolu_01Build"),
                outcome: ItemOutcome {
                    status: ClosedStatus::Interrupted,
                    result: None
                },
            },
            ProviderEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Failed {
                    message: "the claude process exited: Error: the API connection was reset"
                        .to_owned()
                },
                disposition: ThreadDisposition::Broken,
                prompt_dropped: false,
            },
        ]
    );
}

#[test]
fn a_message_cancelled_before_it_started_is_a_dropped_prompt() {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    mapper.begin(TURN, UUID.to_owned());
    let lifecycle = |state: &str| -> Line {
        serde_json::from_value(
            json!({"type": "command_lifecycle", "command_uuid": UUID, "state": state}),
        )
        .unwrap()
    };
    assert_eq!(mapper.on_line(lifecycle("queued")), vec![]);
    assert!(mapper.signal().accepted);
    let steps = mapper.on_line(lifecycle("cancelled"));
    assert!(matches!(
        events(&steps).as_slice(),
        [ProviderEvent::TurnEnded {
            prompt_dropped: true,
            disposition: ThreadDisposition::Reusable,
            ..
        }]
    ));
}

#[test]
fn unknown_lines_and_blocks_are_skipped() {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    mapper.begin(TURN, UUID.to_owned());
    for value in [
        json!({"type": "keep_alive"}),
        json!({"type": "system", "subtype": "compact_boundary"}),
        json!({"type": "assistant", "message": {"id": "m", "content": [{"type": "server_tool_use", "id": "s"}]}}),
        json!({"type": "stream_event", "event": {"type": "ping"}}),
    ] {
        let line: Line = serde_json::from_value(value).unwrap();
        assert_eq!(mapper.on_line(line), vec![]);
    }
}

/// Plays a multi-turn script through one mapper as the session drives it:
/// each `expect user` begins the next turn, `TurnId` n with its uuid.
fn play(script: &str) -> (Mapper, Vec<Step>) {
    let mut mapper = Mapper::new(THREAD, NATIVE.to_owned());
    let (mut steps, mut uuid, mut n) = (Vec::new(), String::new(), 0);
    for line in script.lines() {
        if line == "expect user" {
            n += 1;
            uuid = TurnId::from_u128(n).as_uuid().to_string();
            mapper.begin(TurnId::from_u128(n), uuid.clone());
        } else if let Some(emit) = line.strip_prefix("emit ") {
            let line = serde_json::from_str(&emit.replace("$UUID", &uuid).replace("$REQ", "req"))
                .expect(emit);
            steps.extend(mapper.on_line(line));
        }
    }
    (mapper, steps)
}

#[test]
fn a_clear_moves_the_thread_to_the_conversation_the_cli_names_next() {
    let (mapper, steps) = play(include_str!("../tests/fixtures/clear.script"));
    assert_eq!(mapper.native(), "cdacbb95-325e-4a10-96e4-524e5bbf61f9");
    let ended = events(&steps)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                ProviderEvent::TurnEnded {
                    outcome: TurnOutcome::Completed,
                    ..
                }
            )
        })
        .count();
    assert_eq!(ended, 3);
}

#[test]
fn a_message_that_joins_a_turn_the_cli_started_ends_at_the_result_that_names_it() {
    let (_, steps) = play(include_str!(
        "../tests/fixtures/cli-started-turn-asks-while-message-queued.script"
    ));
    let second = TurnId::from_u128(2);
    let ends: Vec<_> = events(&steps)
        .into_iter()
        .filter(|e| matches!(e, ProviderEvent::TurnEnded { turn, .. } if *turn == second))
        .collect();
    assert!(
        matches!(
            ends.as_slice(),
            [ProviderEvent::TurnEnded {
                outcome: TurnOutcome::Completed,
                ..
            }]
        ),
        "{ends:?}"
    );
    assert!(
        events(&steps)
            .iter()
            .any(|e| matches!(e, ProviderEvent::Usage { turn, .. } if *turn == second))
    );
}

/// A turn the API refuses for an account reason, with `retry` and `error`
/// lines in place of `$RETRY` and `$ERROR`.
fn refused(retry: &str, error: &str) -> Vec<ProviderEvent> {
    let script = format!(
        r#"emit {{"type":"command_lifecycle","command_uuid":"$UUID","state":"started","uuid":"a2","session_id":"s"}}
emit {retry}
emit {{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"API Error: refused"}}]}},"parent_tool_use_id":null,"is_api_error_message":true,"error":"{error}"}}
emit {{"type":"result","subtype":"success","is_error":true,"result":"API Error: refused","user_message_uuid":"$UUID"}}
emit {{"type":"command_lifecycle","command_uuid":"$UUID","state":"completed","uuid":"a9","session_id":"s"}}
"#
    );
    events(&replay(&script).1)
}

fn failed_with(events: &[ProviderEvent]) -> &str {
    match events.last() {
        Some(ProviderEvent::TurnEnded {
            outcome: TurnOutcome::Failed { message },
            ..
        }) => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_turn_refused_for_billing_says_so_before_the_clis_own_text() {
    let events = refused(r#"{"type":"system","subtype":"status"}"#, "billing_error");
    let message = failed_with(&events);
    assert!(
        message.starts_with("Anthropic refused this turn for billing:"),
        "{message}"
    );
    assert!(message.ends_with("\n\nAPI Error: refused"), "{message}");
}

#[test]
fn a_usage_limit_names_the_limit_and_when_it_resets() {
    let retry = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":60000,"error_status":429,"error":"rate_limit","usage_limit":{"resets_at":1797606000,"rate_limit_type":"seven_day"}}"#;
    let events = refused(retry, "rate_limit");
    assert!(
        failed_with(&events).starts_with(
            "The Claude seven-day usage limit is reached. It resets at 2026-12-18 15:00 UTC."
        ),
        "{events:?}"
    );
}

#[test]
fn a_passing_fault_adds_nothing_to_the_clis_text() {
    let retry = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded"}"#;
    assert_eq!(
        failed_with(&refused(retry, "overloaded")),
        "API Error: refused"
    );
}

#[test]
fn a_retry_that_recovered_does_not_explain_a_later_failure() {
    let retry = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":429,"error":"rate_limit"}"#;
    assert_eq!(
        failed_with(&refused(retry, "overloaded")),
        "API Error: refused"
    );
}
