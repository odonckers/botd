//! Scripted JSON-RPC peer. Commands are inert strings and are never evaluated.
use super::*;
use botd_harness::domain::{ApprovalAction, ClosedStatus, ItemOutcome, ItemResult, RequestDetails};

const FIRST: ThreadId = ThreadId::from_u128(1);
const SECOND: ThreadId = ThreadId::from_u128(3);

async fn profile(script: &'static str) -> (tempfile::TempDir, Profile) {
    let home = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(home.path(), ServerInstanceId::random()).unwrap();
    let restriction = Arc::new(Restricted::scripted(ledger, home.path().to_owned(), script));
    let profile = Profile {
        transport: restriction.spawn().await.unwrap(),
        restriction,
        id: 0,
        routes: super::super::super::tests::running(),
        pending: None,
    };
    (home, profile)
}

fn choose(option: &str) -> RequestAnswer {
    RequestAnswer::Choose {
        option: option.into(),
    }
}

async fn opened(p: &mut Profile, expected: ThreadId) -> RequestId {
    let HarnessEvent::RequestOpened {
        thread,
        request,
        details:
            RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary,
                options,
            },
        ..
    } = p.next().await.unwrap()
    else {
        panic!("expected command review")
    };
    assert_eq!(thread, expected);
    assert!(summary.contains("pwd") && summary.contains("/fixture"));
    assert_eq!(
        options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["accept", "decline", "cancel"]
    );
    request
}

#[tokio::test]
async fn independent_decisions_reach_only_the_matching_rpc() {
    let (_home, mut p) = profile(r#"set -eu
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":"7","method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r reply
test "$reply" = '{"id":"7","result":{"decision":"decline"}}'
read -r reply
test "$reply" = '{"id":7,"result":{"decision":"accept"}}'
echo '{"method":"item/completed","params":{"threadId":"second","turnId":"active","item":{"type":"commandExecution","id":"b","command":"pwd","cwd":"/fixture","status":"declined","exitCode":null,"aggregatedOutput":null}}}'
echo '{"method":"item/completed","params":{"threadId":"first","turnId":"active","item":{"type":"commandExecution","id":"a","command":"pwd","cwd":"/fixture","status":"completed","exitCode":0,"aggregatedOutput":"/fixture"}}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"completed"}}}'
read -r eof"#).await;
    let a = opened(&mut p, FIRST).await;
    let b = opened(&mut p, SECOND).await;
    assert_ne!(a, b);
    assert!(p.answer(SECOND, a, choose("accept")).await.is_err());
    assert!(
        p.answer(FIRST, a, choose("acceptForSession"))
            .await
            .is_err()
    );
    p.answer(SECOND, b, choose("decline")).await.unwrap();
    assert!(p.answer(SECOND, b, choose("accept")).await.is_err());
    p.answer(FIRST, a, choose("accept")).await.unwrap();
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::Item {
            thread: SECOND,
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Failed,
                result: None
            }),
            ..
        }
    ));
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::Item{thread:FIRST,outcome:Some(ItemOutcome{status:ClosedStatus::Completed,result:Some(ItemResult::Command{output,exit_code:Some(0)})}),..} if output=="/fixture")
    );
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    p.retire().await;
}

#[tokio::test]
async fn withdrawal_is_final_and_sandbox_retry_is_a_new_decision() {
    let (_home,mut p) = profile(r#"set -eu
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"method":"serverRequest/resolved","params":{"threadId":"first","requestId":7}}'
echo '{"id":"7","method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","approvalId":"retry","startedAtMs":12,"command":"pwd","cwd":"/fixture","reason":"retry"}}'
read -r reply
test "$reply" = '{"id":"7","result":{"decision":"decline"}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"completed"}}}'
read -r eof"#).await;
    let first = opened(&mut p, FIRST).await;
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request,..} if request==first)
    );
    let next = opened(&mut p, FIRST).await;
    assert_ne!(first, next);
    assert!(p.answer(FIRST, first, choose("accept")).await.is_err());
    p.answer(FIRST, next, choose("decline")).await.unwrap();
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    p.retire().await;
}

#[tokio::test]
async fn cancel_interrupts_only_the_reviewed_parent() {
    let (_home,mut p) = profile(r#"set -eu
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r reply
case "$reply" in
    *'"turn/interrupt"'*'"threadId":"first"'*'"turnId":"active"'*) ;;
    *) exit 1 ;;
esac
echo '{"method":"serverRequest/resolved","params":{"threadId":"first","requestId":7}}'
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
echo '{"method":"turn/completed","params":{"threadId":"second","turn":{"id":"active","status":"completed"}}}'
read -r eof"#).await;
    let first = opened(&mut p, FIRST).await;
    p.answer(FIRST, first, choose("cancel")).await.unwrap();
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request,..} if request==first)
    );
    assert!(p.answer(FIRST, first, choose("accept")).await.is_err());
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: SECOND,
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    p.retire().await;
}

#[tokio::test]
async fn reused_rpc_id_in_a_sibling_retires_the_process() {
    let (_home,mut p) = profile(r#"set -eu
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r eof"#).await;
    let first = opened(&mut p, FIRST).await;
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request,..} if request==first)
    );
    assert!(p.answer(FIRST, first, choose("accept")).await.is_err());
    assert!(p.routes.threads.is_empty());
}

#[tokio::test]
async fn late_decision_withdraws_without_a_grant() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r eof"#).await;
    Arc::get_mut(&mut p.restriction).unwrap().command_limit = Some(Duration::ZERO);
    let first = opened(&mut p, FIRST).await;
    assert!(p.answer(FIRST, first, choose("accept")).await.is_err());
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request,..} if request==first)
    );
    assert!(p.routes.threads.is_empty());
}

#[tokio::test]
async fn sample_profile_never_exposes_a_command_choice() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r eof"#).await;
    Arc::get_mut(&mut p.restriction).unwrap().command_limit = None;
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            disposition: ThreadDisposition::Broken,
            ..
        }
    ));
}

#[tokio::test]
async fn partial_withdrawal_blocks_an_allow() {
    let (_home,mut p) = profile(r#"printf '%s\n%s' '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}' '{"method":"serverRequest/resolved"'
read -r eof"#).await;
    let request = opened(&mut p, FIRST).await;
    assert!(timeout(Duration::from_millis(100), p.next()).await.is_err());
    assert!(p.answer(FIRST, request, choose("accept")).await.is_err());
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request:id,..} if id==request)
    );
    assert!(p.routes.threads.is_empty());
}

#[tokio::test]
async fn completed_turn_withdraws_before_ending() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#).await;
    let request = opened(&mut p, FIRST).await;
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request:id,..} if id==request)
    );
    assert!(p.answer(FIRST, request, choose("accept")).await.is_err());
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    p.retire().await;
}

// App Server 0.179.0 with a scripted provider. Keep the native choice list
// but replace generated ids and timestamps with stable values.
#[tokio::test]
async fn local_command_never_offers_or_sends_a_persistent_grant() {
    let (_home,mut p) = profile(r#"set -eu
echo '{"method":"item/commandExecution/requestApproval","id":0,"params":{"kind":"command","threadId":"first","turnId":"active","itemId":"call_1","startedAtMs":11,"environmentId":"local","command":"/bin/sh -lc printf","cwd":"/tmp/project","commandActions":[{"type":"unknown","command":"printf"}],"proposedExecpolicyAmendment":["printf"],"availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["printf"]}},"cancel"]}}'
read -r reply
case "$reply" in
    *'"turn/interrupt"'*'"threadId":"first"'*'"turnId":"active"'*) ;;
    *) exit 1 ;;
esac
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}},"emittedAtMs":15}'
read -r eof"#).await;
    let HarnessEvent::RequestOpened {
        thread: FIRST,
        request,
        details: RequestDetails::Approval {
            summary, options, ..
        },
        ..
    } = p.next().await.unwrap()
    else {
        panic!("missing local review")
    };
    assert!(summary.contains("/bin/sh -lc printf") && summary.contains("/tmp/project"));
    assert_eq!(
        options.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
        ["accept", "cancel"]
    );
    for option in [
        "decline",
        "acceptForSession",
        "acceptWithExecpolicyAmendment",
    ] {
        assert!(p.answer(FIRST, request, choose(option)).await.is_err());
    }
    p.answer(FIRST, request, choose("cancel")).await.unwrap();
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{request:id,..} if id==request)
    );
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
}

#[tokio::test]
async fn a_refusal_cannot_be_reported_as_executed() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r reply
echo '{"method":"item/completed","params":{"threadId":"first","turnId":"active","item":{"type":"commandExecution","id":"a","command":"pwd","cwd":"/fixture","status":"completed","exitCode":0,"aggregatedOutput":"not trusted"}}}'
read -r eof"#).await;
    let request = opened(&mut p, FIRST).await;
    p.answer(FIRST, request, choose("decline")).await.unwrap();
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            disposition: ThreadDisposition::Broken,
            ..
        }
    ));
    assert!(p.routes.threads.is_empty());
}

#[tokio::test]
async fn sibling_review_survives_an_interrupt_with_the_same_rpc_number() {
    // Request numbers are independent in the two directions. The second
    // thread still needs a fresh human decision after the first one stops.
    let (_home,mut p) = profile(r#"set -eu
read -r interrupt
case "$interrupt" in
    *'"id":1'*'"turn/interrupt"'*'"threadId":"first"'*) ;;
    *) exit 1 ;;
esac
echo '{"id":1,"method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r reply
test "$reply" = '{"id":1,"result":{"decision":"decline"}}'
echo '{"method":"turn/completed","params":{"threadId":"second","turn":{"id":"active","status":"completed"}}}'
read -r eof"#).await;
    p.stop_thread(FIRST).await.unwrap();
    let id = opened(&mut p, SECOND).await;
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    assert!(p.answer(FIRST, id, choose("accept")).await.is_err());
    p.answer(SECOND, id, choose("decline")).await.unwrap();
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: SECOND,
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    p.retire().await;
}

#[tokio::test]
async fn sibling_withdrawal_before_interrupt_reply_prevents_late_approval() {
    let (_home,mut p) = profile(r#"read -r interrupt
echo '{"id":"s","method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"method":"serverRequest/resolved","params":{"threadId":"second","requestId":"s"}}'
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#).await;
    p.stop_thread(FIRST).await.unwrap();
    let id = opened(&mut p, SECOND).await;
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{thread:SECOND,request,..} if request==id)
    );
    assert!(p.answer(SECOND, id, choose("accept")).await.is_err());
    assert!(matches!(
        p.next().await.unwrap(),
        HarnessEvent::TurnEnded {
            thread: FIRST,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    p.retire().await;
}

#[tokio::test]
async fn interrupt_target_cannot_open_a_review_before_or_after_acknowledgement() {
    for script in [
        r#"read -r interrupt
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"x","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":1,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#,
        r#"read -r interrupt
echo '{"id":1,"result":{}}'
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"x","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#,
    ] {
        let (_home, mut p) = profile(script).await;
        assert!(p.stop_thread(FIRST).await.is_err());
        assert_eq!(p.routes.events.len(), 2);
        assert!(p.routes.events.iter().all(|event| matches!(
            event,
            HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Failed { .. },
                ..
            }
        )));
    }
}

#[tokio::test]
async fn wrong_interrupt_acknowledgement_withdraws_the_sibling_review() {
    let (_home,mut p) = profile(r#"read -r interrupt
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":7,"result":{}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"interrupted"}}}'
read -r eof"#).await;
    assert!(p.stop_thread(FIRST).await.is_err());
    let id = opened(&mut p, SECOND).await;
    assert!(
        matches!(p.next().await.unwrap(),HarnessEvent::RequestWithdrawn{thread:SECOND,request,..} if request==id)
    );
    assert!(p.answer(SECOND, id, choose("accept")).await.is_err());
    assert_eq!(p.routes.events.len(), 2);
    assert!(p.routes.threads.is_empty());
}

async fn parallel_decisions() {
    // The scripted peer waits for both answers before it emits any output.
    // Neither an acceptance nor a denial may be reused for the other turn.
    let (_home,mut p) = profile(r#"set -eu
echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":"7","method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r first
test "$first" = '{"id":7,"result":{"decision":"decline"}}'
read -r second
test "$second" = '{"id":"7","result":{"decision":"accept"}}'
echo '{"method":"item/completed","params":{"threadId":"second","turnId":"active","item":{"type":"commandExecution","id":"b","command":"pwd","cwd":"/fixture","status":"completed","exitCode":0,"aggregatedOutput":"/fixture"}}}'
echo '{"method":"turn/completed","params":{"threadId":"second","turn":{"id":"active","status":"completed"}}}'
echo '{"method":"turn/completed","params":{"threadId":"first","turn":{"id":"active","status":"completed"}}}'
read -r eof"#).await;
    let first = opened(&mut p, FIRST).await;
    let second = opened(&mut p, SECOND).await;
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(run(p, rx));
    let mut a = open(&tx, FIRST).await;
    let mut b = open(&tx, SECOND).await;
    let (denied, allowed) = tokio::join!(biased;
        a.runtime.answer(FIRST,first,choose("decline")),
        b.runtime.answer(SECOND,second,choose("accept"))
    );
    denied.unwrap();
    allowed.unwrap();
    assert!(matches!(
        b.events.recv().await,
        Some(HarnessEvent::Item {
            thread: SECOND,
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                ..
            }),
            ..
        })
    ));
    for (thread, session) in [(FIRST, &mut a), (SECOND, &mut b)] {
        assert!(
            matches!(session.events.recv().await,Some(HarnessEvent::TurnEnded{
            thread:actual,outcome:TurnOutcome::Completed,..
        }) if actual==thread)
        );
        session.runtime.close().await;
    }
    worker.await.unwrap();
}

#[tokio::test]
async fn concurrent_answers_for_independent_reviews_reach_the_right_threads() {
    timeout(Duration::from_secs(8), parallel_decisions())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_conflicting_choice_behind_an_independent_answer_prevents_both_grants() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"first","turnId":"active","itemId":"a","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
echo '{"id":8,"method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r eof"#).await;
    let first = opened(&mut p, FIRST).await;
    let second = opened(&mut p, SECOND).await;
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(run(p, rx));
    let mut a = open(&tx, FIRST).await;
    let mut b = open(&tx, SECOND).await;
    let (one, two, conflict) = tokio::join!(biased;
        a.runtime.answer(FIRST,first,choose("accept")),
        b.runtime.answer(SECOND,second,choose("accept")),
        a.runtime.answer(FIRST,first,choose("decline"))
    );
    assert!(one.is_err() && two.is_err() && conflict.is_err());
    for (request, session) in [(first, &mut a), (second, &mut b)] {
        assert!(
            matches!(session.events.recv().await,Some(HarnessEvent::RequestWithdrawn{request:id,..}) if id==request)
        );
        assert!(matches!(
            session.events.recv().await,
            Some(HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Failed { .. },
                ..
            })
        ));
        assert!(session.events.recv().await.is_none());
    }
    worker.await.unwrap();
}

#[tokio::test]
async fn only_live_distinct_decisions_can_wait_behind_an_approval() {
    let (_home,mut p) = profile(r#"echo '{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"second","turnId":"active","itemId":"b","startedAtMs":10,"command":"pwd","cwd":"/fixture"}}'
read -r eof"#).await;
    let id = opened(&mut p, SECOND).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut queued = VecDeque::new();
    for (option, live, independent) in [
        ("accept", true, true),
        ("decline", true, true),
        ("cancel", true, false),
        ("acceptForSession", true, false),
        ("accept", false, false),
    ] {
        let (reply, mut waiter) = oneshot::channel();
        if !live {
            waiter.close();
        }
        assert!(
            tx.send(Command::Answer(SECOND, id, choose(option), reply))
                .is_ok()
        );
        assert_eq!(
            independent_answers(&p, FIRST, &mut rx, &mut queued),
            independent
        );
        assert_eq!(queued.len(), 1);
        queued.clear();
    }
    let stale = botd_harness::ids::request(SECOND, TurnId::from_u128(2), "stale");
    let (reply, _waiter) = oneshot::channel();
    assert!(
        tx.send(Command::Answer(SECOND, stale, choose("accept"), reply))
            .is_ok()
    );
    assert!(!independent_answers(&p, FIRST, &mut rx, &mut queued));
    queued.clear();
    let (reply, _waiter) = oneshot::channel();
    assert!(tx.send(Command::Close(SECOND, reply)).is_ok());
    assert!(!independent_answers(&p, FIRST, &mut rx, &mut queued));
    p.retire().await;
}
