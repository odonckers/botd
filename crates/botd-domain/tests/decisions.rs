//! A decision an agent raises waits on the thread's stream until the person
//! answers it or the agent takes it back, and the answer reaches the thread
//! in the batch that records it.

mod support;

use botd_domain::{
    APPROVAL_LIMIT, APPROVE, Attention, BotId, DENY, DecisionAnswer, DecisionEnd, DecisionId,
    DecisionKind, DecisionState, EngineCommand, Gate, GatedTool, Hops, INBOX_LIMIT, InboxSource,
    InboxState, MAX_OPEN_DECISIONS, MAX_OPTIONS, OPTION_LIMIT, PermissionMode, ProfileId,
    QUESTION_LIMIT, Raise, Rejection, TEXT_LIMIT, TaskId, TextField, ThreadCommand, ThreadEvent,
    ThreadId, ThreadOrigin, ThreadRole, ThreadSpec, ThreadStream, Tools, Withdraw,
};
use support::{PROJECT, apply, client, engine, model};

const BOT: BotId = BotId::from_u128(0xb0);
const WORKER: ThreadId = ThreadId::from_u128(0xb2);
const TASK: TaskId = TaskId::from_u128(0x7a);

fn id(n: u128) -> DecisionId {
    DecisionId::from_u128(0xd000 + n)
}

fn worker() -> ThreadStream {
    let mut stream = ThreadStream::new(WORKER);
    engine(
        &mut stream,
        EngineCommand::CreateForBot {
            spec: ThreadSpec {
                project: PROJECT,
                title: "port the lexer".to_owned(),
                profile: ProfileId("claude".to_owned()),
                model: model("opus"),
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ..ThreadSpec::for_test()
            },
            role: ThreadRole::Worker {
                bot: BOT,
                task: TASK,
                parent: ThreadId::from_u128(0xb1),
            },
            first: None,
        },
    )
    .unwrap();
    stream
}

fn raise(
    stream: &mut ThreadStream,
    n: u128,
    question: &str,
    options: &[&str],
) -> Result<Vec<ThreadEvent>, Rejection> {
    engine(
        stream,
        EngineCommand::RaiseDecision {
            decision: id(n),
            question: question.to_owned(),
            raise: Raise::Question {
                task: Some(TASK),
                options: options.iter().map(|o| (*o).to_owned()).collect(),
            },
        },
    )
}

fn attention(stream: &mut ThreadStream, n: u128, cause: Attention) -> Vec<ThreadEvent> {
    engine(
        stream,
        EngineCommand::RaiseDecision {
            decision: id(n),
            question: "needs you".to_owned(),
            raise: Raise::Attention { cause },
        },
    )
    .unwrap()
}

fn choose(stream: &mut ThreadStream, n: u128, option: &str) -> Result<Vec<ThreadEvent>, Rejection> {
    client(
        stream,
        ThreadCommand::AnswerDecision {
            decision: id(n),
            answer: DecisionAnswer::Choose {
                option: option.to_owned(),
            },
        },
    )
}

fn say(stream: &mut ThreadStream, n: u128, text: &str) -> Result<Vec<ThreadEvent>, Rejection> {
    client(
        stream,
        ThreadCommand::AnswerDecision {
            decision: id(n),
            answer: DecisionAnswer::Text {
                text: text.to_owned(),
            },
        },
    )
}

fn open(stream: &ThreadStream) -> Vec<DecisionId> {
    stream
        .thread()
        .unwrap()
        .open_decisions()
        .map(botd_domain::Decision::id)
        .collect()
}

#[test]
fn a_raised_decision_is_open_with_its_question_options_and_task() {
    let mut stream = worker();
    let events = raise(&mut stream, 1, "Which branch?", &["main", "dev"]).unwrap();
    assert_eq!(events.len(), 1);
    let found = stream.thread().unwrap().decision(id(1)).unwrap();
    assert!(found.is_open());
    assert_eq!(found.question(), "Which branch?");
    assert_eq!(found.options(), ["main", "dev"]);
    assert_eq!(found.task(), Some(TASK));
    assert_eq!(found.kind(), &DecisionKind::Question);
    assert_eq!(open(&stream), [id(1)]);
}

#[test]
fn raising_again_holds_and_another_question_under_the_same_id_is_refused() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    assert_eq!(
        raise(&mut stream, 1, "Which branch?", &["main"]).unwrap(),
        Vec::new()
    );
    assert_eq!(
        raise(&mut stream, 1, "Which tag?", &["main"]),
        Err(Rejection::AlreadyExists)
    );
    assert_eq!(
        raise(&mut stream, 1, "Which branch?", &["dev"]),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn an_answer_is_recorded_with_the_inbox_item_that_carries_it() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main", "dev"]).unwrap();
    let events = choose(&mut stream, 1, "dev").unwrap();
    let [
        ThreadEvent::DecisionAnswered { decision, answer },
        ThreadEvent::InboxQueued {
            item, source, text, ..
        },
    ] = events.as_slice()
    else {
        panic!("one batch records the answer and queues it: {events:?}");
    };
    assert_eq!(*decision, id(1));
    assert_eq!(answer.said(), "dev");
    assert_eq!(*item, id(1).answer_item());
    assert_eq!(*source, InboxSource::Answer { decision: id(1) });
    assert!(
        text.contains("Which branch?") && text.contains("dev"),
        "{text}"
    );
    assert!(text.contains(&id(1).to_string()), "{text}");
    let thread = stream.thread().unwrap();
    assert!(!thread.decision(id(1)).unwrap().is_open());
    assert_eq!(
        thread.inbox_state(&thread.inbox()[0]),
        InboxState::Pending,
        "the answer waits for a turn to carry it"
    );
    assert_eq!(open(&stream), []);
}

#[test]
fn a_decision_with_options_takes_words_of_the_persons_own() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main", "dev"]).unwrap();
    say(&mut stream, 1, "neither, make a new one").unwrap();
    assert_eq!(
        stream.thread().unwrap().decision(id(1)).unwrap().state(),
        &DecisionState::Answered {
            answer: DecisionAnswer::Text {
                text: "neither, make a new one".to_owned()
            }
        }
    );
}

#[test]
fn a_choice_must_be_one_of_the_options() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    assert_eq!(
        choose(&mut stream, 1, "dev"),
        Err(Rejection::OptionNotOffered {
            decision: id(1),
            option: "dev".to_owned()
        })
    );
    raise(&mut stream, 2, "Why?", &[]).unwrap();
    assert_eq!(
        choose(&mut stream, 2, "because"),
        Err(Rejection::OptionNotOffered {
            decision: id(2),
            option: "because".to_owned()
        })
    );
    assert_eq!(open(&stream), [id(1), id(2)], "a refusal changes nothing");
}

#[test]
fn an_answer_has_words_and_a_limit() {
    let mut stream = worker();
    raise(&mut stream, 1, "Why?", &[]).unwrap();
    assert_eq!(say(&mut stream, 1, "  "), Err(Rejection::EmptyMessage));
    assert_eq!(
        say(&mut stream, 1, &"x".repeat(TEXT_LIMIT + 1)),
        Err(Rejection::TooLong {
            field: TextField::Answer,
            limit: TEXT_LIMIT
        })
    );
    say(&mut stream, 1, &"x".repeat(TEXT_LIMIT)).unwrap();
}

#[test]
fn answering_again_holds_and_a_different_answer_is_refused() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main", "dev"]).unwrap();
    choose(&mut stream, 1, "main").unwrap();
    assert_eq!(choose(&mut stream, 1, "main").unwrap(), Vec::new());
    assert_eq!(
        choose(&mut stream, 1, "dev"),
        Err(Rejection::DecisionNotOpen {
            decision: id(1),
            ended: DecisionEnd::Answered
        })
    );
    assert_eq!(stream.thread().unwrap().inbox().len(), 1, "one answer item");
}

#[test]
fn a_decision_that_is_unknown_or_withdrawn_cannot_be_answered() {
    let mut stream = worker();
    assert_eq!(
        choose(&mut stream, 9, "main"),
        Err(Rejection::NoSuchDecision { decision: id(9) })
    );
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    engine(
        &mut stream,
        EngineCommand::WithdrawDecision { decision: id(1) },
    )
    .unwrap();
    assert_eq!(
        choose(&mut stream, 1, "main"),
        Err(Rejection::DecisionNotOpen {
            decision: id(1),
            ended: DecisionEnd::Withdrawn
        })
    );
}

#[test]
fn withdrawing_holds_when_repeated_and_cannot_take_back_an_answer() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    raise(&mut stream, 2, "Which tag?", &["v1"]).unwrap();
    let withdraw = |stream: &mut ThreadStream, n| {
        engine(stream, EngineCommand::WithdrawDecision { decision: id(n) })
    };
    assert_eq!(withdraw(&mut stream, 1).unwrap().len(), 1);
    assert_eq!(withdraw(&mut stream, 1).unwrap(), Vec::new());
    choose(&mut stream, 2, "v1").unwrap();
    assert_eq!(
        withdraw(&mut stream, 2),
        Err(Rejection::DecisionNotOpen {
            decision: id(2),
            ended: DecisionEnd::Answered
        })
    );
    assert_eq!(
        withdraw(&mut stream, 3),
        Err(Rejection::NoSuchDecision { decision: id(3) })
    );
}

#[test]
fn a_question_and_its_options_are_bounded() {
    let mut stream = worker();
    assert_eq!(
        raise(&mut stream, 1, " ", &[]),
        Err(Rejection::EmptyMessage)
    );
    assert_eq!(
        raise(&mut stream, 1, &"q".repeat(QUESTION_LIMIT + 1), &[]),
        Err(Rejection::TooLong {
            field: TextField::Question,
            limit: QUESTION_LIMIT
        })
    );
    assert_eq!(
        raise(&mut stream, 1, "Which?", &[&"o".repeat(OPTION_LIMIT + 1)]),
        Err(Rejection::TooLong {
            field: TextField::Option,
            limit: OPTION_LIMIT
        })
    );
    assert_eq!(
        raise(&mut stream, 1, "Which?", &["a", " "]),
        Err(Rejection::EmptyMessage)
    );
    let many: Vec<String> = (0..=MAX_OPTIONS).map(|n| n.to_string()).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(
        raise(&mut stream, 1, "Which?", &many),
        Err(Rejection::TooManyOptions { limit: MAX_OPTIONS })
    );
    assert_eq!(stream.thread().unwrap().decisions(), []);
    raise(
        &mut stream,
        1,
        &"q".repeat(QUESTION_LIMIT),
        &many[..MAX_OPTIONS],
    )
    .unwrap();
}

#[test]
fn a_thread_has_only_so_many_questions_open_and_an_answer_frees_a_place() {
    let mut stream = worker();
    for n in 0..MAX_OPEN_DECISIONS as u128 {
        raise(&mut stream, n, &format!("question {n}"), &[]).unwrap();
    }
    assert_eq!(
        raise(&mut stream, 100, "one more", &[]),
        Err(Rejection::TooManyDecisions {
            limit: MAX_OPEN_DECISIONS
        })
    );
    // Asking one that is open again is not asking another.
    assert_eq!(
        raise(&mut stream, 0, "question 0", &[]).unwrap(),
        Vec::new()
    );
    say(&mut stream, 0, "yes").unwrap();
    raise(&mut stream, 100, "one more", &[]).unwrap();
}

#[test]
fn an_attention_item_is_listed_once_per_cause_and_has_no_answer() {
    let mut stream = worker();
    assert_eq!(
        attention(&mut stream, 1, Attention::MemoryUnreachable).len(),
        1
    );
    // The cause is open: another item for it holds.
    assert_eq!(
        attention(&mut stream, 2, Attention::MemoryUnreachable),
        Vec::new()
    );
    assert_eq!(open(&stream), [id(1)]);
    assert_eq!(
        say(&mut stream, 1, "ok"),
        Err(Rejection::DecisionNotAnswerable { decision: id(1) })
    );
    // The agent cannot take it back either: botd clears it.
    assert_eq!(
        engine(
            &mut stream,
            EngineCommand::WithdrawDecision { decision: id(1) }
        ),
        Err(Rejection::DecisionNotAnswerable { decision: id(1) })
    );
    // It does not count against the questions an agent may have open.
    for n in 10..10 + MAX_OPEN_DECISIONS as u128 {
        raise(&mut stream, n, "question", &[]).unwrap();
    }
}

#[test]
fn an_attention_item_is_withdrawn_when_its_cause_is_gone() {
    let mut stream = worker();
    attention(&mut stream, 1, Attention::MemoryUnreachable);
    raise(&mut stream, 2, "Which branch?", &["main"]).unwrap();
    let scope = Withdraw::Attention {
        cause: Attention::MemoryUnreachable,
    };
    assert_eq!(
        engine(&mut stream, EngineCommand::WithdrawDecisions { scope })
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        open(&stream),
        [id(2)],
        "a question is not an attention item"
    );
    assert_eq!(
        engine(&mut stream, EngineCommand::WithdrawDecisions { scope }).unwrap(),
        Vec::new()
    );
    // The cause comes back: a new item is raised for it.
    assert_eq!(
        attention(&mut stream, 3, Attention::MemoryUnreachable).len(),
        1
    );
}

#[test]
fn the_questions_of_a_task_are_withdrawn_when_it_ends() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &[]).unwrap();
    engine(
        &mut stream,
        EngineCommand::RaiseDecision {
            decision: id(2),
            question: "Another task's".to_owned(),
            raise: Raise::Question {
                task: Some(TaskId::from_u128(0x7b)),
                options: vec![],
            },
        },
    )
    .unwrap();
    engine(
        &mut stream,
        EngineCommand::WithdrawDecisions {
            scope: Withdraw::Task { task: TASK },
        },
    )
    .unwrap();
    assert_eq!(open(&stream), [id(2)]);
}

#[test]
fn stopping_a_thread_withdraws_what_it_asked() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    raise(&mut stream, 2, "Which tag?", &[]).unwrap();
    choose(&mut stream, 1, "main").unwrap();
    engine(&mut stream, EngineCommand::StopWork).unwrap();
    assert_eq!(open(&stream), []);
    let thread = stream.thread().unwrap();
    assert_eq!(
        *thread.decision(id(2)).unwrap().state(),
        DecisionState::Withdrawn
    );
    // The answer that was recorded stays an answer.
    assert!(matches!(
        thread.decision(id(1)).unwrap().state(),
        DecisionState::Answered { .. }
    ));
    assert_eq!(
        engine(&mut stream, EngineCommand::StopWork).unwrap(),
        Vec::new()
    );
}

#[test]
fn a_thread_has_work_while_a_stop_would_change_it() {
    let mut stream = worker();
    assert!(!stream.thread().unwrap().has_work());
    raise(&mut stream, 1, "Which branch?", &[]).unwrap();
    assert!(stream.thread().unwrap().has_work());
    engine(&mut stream, EngineCommand::StopWork).unwrap();
    assert!(!stream.thread().unwrap().has_work());
}

#[test]
fn a_replaced_standing_thread_withdraws_what_it_asked() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &[]).unwrap();
    let events = engine(&mut stream, EngineCommand::ArchiveReplaced).unwrap();
    assert!(matches!(
        events.as_slice(),
        [
            ThreadEvent::ThreadArchived,
            ThreadEvent::DecisionWithdrawn { .. }
        ]
    ));
    assert_eq!(open(&stream), []);
    assert_eq!(
        engine(&mut stream, EngineCommand::ArchiveReplaced).unwrap(),
        Vec::new()
    );
}

#[test]
fn an_event_about_a_decision_that_does_not_fit_changes_nothing() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &[]).unwrap();
    let event = ThreadEvent::DecisionRaised {
        decision: id(1),
        kind: DecisionKind::Question,
        task: None,
        question: "again".to_owned(),
        options: vec![],
    };
    let before = stream.clone();
    assert!(stream.apply(&event, botd_domain::Timestamp(5)).is_err());
    assert_eq!(
        stream.thread().unwrap().decisions(),
        before.thread().unwrap().decisions()
    );
    let withdrawn = ThreadEvent::DecisionWithdrawn { decision: id(7) };
    assert!(stream.apply(&withdrawn, botd_domain::Timestamp(6)).is_err());
    apply(
        &mut stream,
        &ThreadEvent::DecisionWithdrawn { decision: id(1) },
    );
    assert!(
        stream
            .apply(&withdrawn_again(), botd_domain::Timestamp(7))
            .is_err(),
        "a decision ends once"
    );
}

fn withdrawn_again() -> ThreadEvent {
    ThreadEvent::DecisionWithdrawn { decision: id(1) }
}

#[test]
fn a_snapshot_keeps_open_decisions_and_its_window_leaves_out_ended_ones() {
    let mut stream = worker();
    raise(&mut stream, 1, "Which branch?", &["main"]).unwrap();
    raise(&mut stream, 2, "Which tag?", &[]).unwrap();
    attention(&mut stream, 3, Attention::MemoryUnreachable);
    choose(&mut stream, 1, "main").unwrap();
    let whole: ThreadStream =
        serde_json::from_value(serde_json::to_value(&stream).unwrap()).unwrap();
    assert_eq!(
        whole.thread().unwrap().decisions(),
        stream.thread().unwrap().decisions()
    );
    let window: ThreadStream =
        serde_json::from_value(serde_json::to_value(stream.window(1)).unwrap()).unwrap();
    assert_eq!(open(&window), [id(2), id(3)]);
    assert!(window.thread().unwrap().decision(id(1)).is_none());
}

fn gate() -> Gate {
    Gate {
        tool: GatedTool::MessageBot,
        arguments: serde_json::json!({"bot": "ops", "text": "hello"}),
        hops: Hops::new(1),
    }
}

fn raise_gated(stream: &mut ThreadStream, n: u128) -> Result<Vec<ThreadEvent>, Rejection> {
    engine(
        stream,
        EngineCommand::RaiseDecision {
            decision: id(n),
            question: "Send bot `ops` this message:\n\nhello".to_owned(),
            raise: Raise::Approval {
                task: None,
                gate: gate(),
            },
        },
    )
}

#[test]
fn an_approval_offers_approve_and_deny_and_keeps_its_step() {
    let mut stream = worker();
    raise_gated(&mut stream, 1).unwrap();
    let found = stream.thread().unwrap().decision(id(1)).unwrap();
    assert_eq!(found.options(), [APPROVE, DENY]);
    assert_eq!(found.kind().gate(), Some(&gate()));
    assert_eq!(found.gate(), Some(&gate()));
    assert!(!found.approved());
    // The same approval again holds, and another step under the id is refused.
    assert_eq!(raise_gated(&mut stream, 1), Ok(vec![]));
    assert_eq!(
        engine(
            &mut stream,
            EngineCommand::RaiseDecision {
                decision: id(1),
                question: "Send bot `ops` this message:\n\nhello".to_owned(),
                raise: Raise::Approval {
                    task: None,
                    gate: Gate {
                        tool: GatedTool::Escalate,
                        ..gate()
                    },
                },
            },
        ),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn only_choosing_approve_lets_the_step_happen_and_it_queues_nothing() {
    let mut stream = worker();
    raise_gated(&mut stream, 1).unwrap();
    let events = choose(&mut stream, 1, APPROVE).unwrap();
    // The step is done by botd, which tells the thread what came of it.
    assert!(matches!(
        events.as_slice(),
        [ThreadEvent::DecisionAnswered { .. }]
    ));
    assert!(stream.thread().unwrap().decision(id(1)).unwrap().approved());
}

#[test]
fn a_denial_and_any_other_words_tell_the_thread_nothing_was_done() {
    let mut stream = worker();
    raise_gated(&mut stream, 1).unwrap();
    raise_gated(&mut stream, 2).unwrap();
    for (n, answer) in [
        (1, choose(&mut stream, 1, DENY)),
        (2, say(&mut stream, 2, "yes, go ahead")),
    ] {
        let events = answer.unwrap();
        let [
            ThreadEvent::DecisionAnswered { .. },
            ThreadEvent::InboxQueued { text, source, .. },
        ] = events.as_slice()
        else {
            panic!("an answer and a message: {events:?}");
        };
        assert_eq!(*source, InboxSource::Answer { decision: id(n) });
        assert!(text.contains("did not approve"), "{text}");
        assert!(text.contains("Nothing was done"), "{text}");
        assert!(!stream.thread().unwrap().decision(id(n)).unwrap().approved());
    }
}

#[test]
fn an_attention_item_that_offers_an_option_is_dismissed_and_tells_nobody() {
    let mut stream = worker();
    attention(&mut stream, 1, Attention::HopLimit { bot: BOT });
    let found = stream.thread().unwrap().decision(id(1)).unwrap();
    assert_eq!(found.options(), ["ok"]);
    let events = choose(&mut stream, 1, "ok").unwrap();
    assert!(matches!(
        events.as_slice(),
        [ThreadEvent::DecisionAnswered { .. }]
    ));
    assert_eq!(open(&stream), []);
    // One that offers none is still not for the person to answer.
    attention(&mut stream, 2, Attention::MemoryUnreachable);
    assert_eq!(
        choose(&mut stream, 2, "ok"),
        Err(Rejection::DecisionNotAnswerable { decision: id(2) })
    );
}

#[test]
fn an_approval_counts_against_the_open_limit_and_ends_with_its_task() {
    let mut stream = worker();
    for n in 0..MAX_OPEN_DECISIONS as u128 {
        raise_gated(&mut stream, n + 1).unwrap();
    }
    assert_eq!(
        raise_gated(&mut stream, 100),
        Err(Rejection::TooManyDecisions {
            limit: MAX_OPEN_DECISIONS
        })
    );
    // An approval about the task is taken back with the task's questions.
    let mut stream = worker();
    engine(
        &mut stream,
        EngineCommand::RaiseDecision {
            decision: id(1),
            question: "Send it?".to_owned(),
            raise: Raise::Approval {
                task: Some(TASK),
                gate: gate(),
            },
        },
    )
    .unwrap();
    attention(&mut stream, 2, Attention::MemoryUnreachable);
    engine(
        &mut stream,
        EngineCommand::WithdrawDecisions {
            scope: Withdraw::Task { task: TASK },
        },
    )
    .unwrap();
    assert_eq!(open(&stream), [id(2)]);
}

#[test]
fn only_what_offers_the_person_an_answer_is_answerable() {
    assert!(DecisionKind::Question.answerable());
    assert!(DecisionKind::Approval { gate: gate() }.answerable());
    assert!(
        DecisionKind::Attention {
            cause: Attention::HopLimit { bot: BOT }
        }
        .answerable()
    );
    assert!(
        !DecisionKind::Attention {
            cause: Attention::MemoryUnreachable
        }
        .answerable()
    );
}

#[test]
fn an_approval_has_room_for_the_largest_step_that_passes_ungated() {
    let ungated = "x".repeat(INBOX_LIMIT);
    assert_eq!(TextField::Message.require(&ungated), Ok(()));
    let mut stream = worker();
    let raise = engine(
        &mut stream,
        EngineCommand::RaiseDecision {
            decision: id(1),
            question: format!("Message to bot `writer`:\n\n{ungated}"),
            raise: Raise::Approval {
                task: None,
                gate: gate(),
            },
        },
    );
    assert!(raise.is_ok(), "{raise:?}");
    assert_eq!(
        TextField::Approval.require(&"x".repeat(APPROVAL_LIMIT + 1)),
        Err(Rejection::TooLong {
            field: TextField::Approval,
            limit: APPROVAL_LIMIT
        })
    );
}
