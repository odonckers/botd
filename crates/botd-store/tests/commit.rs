//! Commit semantics through the public API: idempotency, version checks,
//! refusing events the reducer ignores, pending effects, and paged reads.

mod support;

use std::thread;

use botd_domain::{
    ClosedStatus, CommandId, EngineCommand, HarnessContent, Ignored, ItemContent, ItemOutcome,
    ItemResult, ItemStatus, ProjectCommand, ProjectStream, Rejection, Sequence, StreamId,
    StreamVersion, ThreadCommand, ThreadEvent, ThreadStream, Timestamp, TurnId,
};
use botd_store::{Batch, CommitError, Committed, Decision, Outcome, ResultSummary, Store};
use support::{
    PROJECT, TestDatabase, assert_log_intact, batch, commit, create_project, create_thread, effect,
    high_water, load_project, load_thread, message, next_turn_step, open, thread_id,
};

fn cmd(n: u128) -> CommandId {
    CommandId::from_u128(n)
}

#[test]
fn duplicate_accepted_command_writes_nothing_and_returns_first_outcome() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);

    let fresh = ThreadStream::new(t);
    let decided = fresh.decide(&create_thread());
    let (state, first) = commit(
        &mut store,
        fresh.clone(),
        batch(cmd(1), 10, decided.clone()),
    );
    assert_eq!(
        first,
        Outcome::Accepted {
            events: Sequence(1)..Sequence(2)
        }
    );

    // Other events land after it.
    let rename = state.decide(&ThreadCommand::Rename { title: "x".into() });
    let (state, _) = commit(&mut store, state, batch(cmd(2), 20, rename));
    assert_eq!(high_water(&mut store), Some(Sequence(2)));

    // Retried with the stale state it was first decided against.
    let again = store
        .commit(fresh.clone(), batch(cmd(1), 30, decided.clone()))
        .unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, first);
    assert_eq!(
        again.state, fresh,
        "a duplicate returns the state unchanged"
    );
    assert_eq!(high_water(&mut store), Some(Sequence(2)));

    // A retry whose decision differs is still the same command.
    let other = Batch {
        command: cmd(1),
        recorded_at: Timestamp(40),
        origin: botd_store::testing::origin(),
        steps: vec![],
        decision: Decision::Accept {
            events: vec![ThreadEvent::ThreadArchived],
            effects: vec![effect(cmd(99), StreamId::Thread(t))],
        },
    };
    let again = store.commit(state.clone(), other.clone()).unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, first);
    assert_eq!(high_water(&mut store), Some(Sequence(2)));
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);

    drop(store);
    let mut store = open(&db);
    let again = store.commit(state, other).unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, first);
    assert_eq!(high_water(&mut store), Some(Sequence(2)));
    assert_eq!(
        store
            .read(|r| r.receipt(cmd(1)))
            .unwrap()
            .unwrap()
            .recorded_at,
        Timestamp(10)
    );
    assert_log_intact(&db);
}

#[test]
fn duplicate_rejected_command_returns_the_same_rejection() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);

    let fresh = ThreadStream::new(t);
    let refused = fresh.decide(&ThreadCommand::Rename { title: "x".into() });
    assert_eq!(refused, Err(Rejection::NotCreated));
    let (fresh, first) = commit(&mut store, fresh, batch(cmd(1), 10, refused));
    assert_eq!(first, Outcome::Rejected(Rejection::NotCreated));
    assert_eq!(high_water(&mut store), None);

    // The thread is created, so the same command would now be accepted.
    let created = fresh.decide(&create_thread());
    let (state, _) = commit(&mut store, fresh, batch(cmd(2), 20, created));
    let now = state.decide(&ThreadCommand::Rename { title: "x".into() });
    assert!(now.is_ok());
    let again = store
        .commit(state.clone(), batch(cmd(1), 30, now.clone()))
        .unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, first);
    assert_eq!(high_water(&mut store), Some(Sequence(1)));

    drop(store);
    let mut store = open(&db);
    let again = store.commit(state, batch(cmd(1), 30, now)).unwrap();
    assert!(again.duplicate);
    assert_eq!(again.outcome, Outcome::Rejected(Rejection::NotCreated));
    assert_eq!(high_water(&mut store), Some(Sequence(1)));
}

#[test]
fn stale_stream_version_is_refused_without_writing() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    let (state, _) = commit(&mut store, ThreadStream::new(t), batch(cmd(1), 1, created));
    let stale_state = state.clone();
    let rename = state.decide(&ThreadCommand::Rename { title: "a".into() });
    commit(&mut store, state, batch(cmd(2), 2, rename));

    let late = stale_state.decide(&ThreadCommand::Rename { title: "b".into() });
    let err = store
        .commit(stale_state, batch(cmd(3), 3, late))
        .unwrap_err();
    assert!(
        matches!(
            err,
            CommitError::VersionConflict {
                expected: StreamVersion(1),
                actual: StreamVersion(2),
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(high_water(&mut store), Some(Sequence(2)));
    assert_eq!(store.read(|r| r.receipt(cmd(3))).unwrap(), None);
    assert_eq!(store.read(|r| r.thread(t)).unwrap().unwrap().title, "a");
}

#[test]
fn rejection_decided_against_a_stale_version_is_refused() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    commit(&mut store, ThreadStream::new(t), batch(cmd(1), 1, created));
    let err = store
        .commit(
            ThreadStream::new(t),
            batch::<ThreadEvent>(cmd(2), 2, Err(Rejection::NotCreated)),
        )
        .unwrap_err();
    assert!(
        matches!(err, CommitError::VersionConflict { .. }),
        "{err:?}"
    );
    assert_eq!(store.read(|r| r.receipt(cmd(2))).unwrap(), None);
}

#[test]
fn two_handles_on_one_file_cannot_both_write_one_stream() {
    let db = TestDatabase::new();
    let mut a = open(&db);
    let mut b = open(&db);
    assert_eq!(a.log_id(), b.log_id());

    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    commit(&mut a, ThreadStream::new(t), batch(cmd(1), 1, created));

    let in_a = load_thread(&mut a, t);
    let in_b = load_thread(&mut b, t);
    let rename_a = in_a.decide(&ThreadCommand::Rename { title: "a".into() });
    let rename_b = in_b.decide(&ThreadCommand::Rename { title: "b".into() });
    commit(&mut a, in_a, batch(cmd(2), 2, rename_a));
    let err = b.commit(in_b, batch(cmd(3), 3, rename_b)).unwrap_err();
    assert!(
        matches!(err, CommitError::VersionConflict { .. }),
        "{err:?}"
    );
    assert_eq!(b.read(|r| r.thread(t)).unwrap().unwrap().title, "a");
}

#[test]
fn concurrent_handles_on_different_streams_wait_for_each_other() {
    let db = TestDatabase::new();
    open(&db);
    let writers: Vec<_> = (0..4_u8)
        .map(|w| {
            let target = db.target().clone();
            thread::spawn(move || {
                let mut store = Store::open(&target, botd_store::Durability::Normal).unwrap();
                let t = thread_id(w);
                let mut state = ThreadStream::new(t);
                for n in 0..100_u128 {
                    let id = (u128::from(w) << 64) | n;
                    let decided = next_turn_step(&state, id);
                    let committed = store
                        .commit(state, batch(cmd(id), 1, decided))
                        .expect("commit while another handle writes");
                    state = committed.state;
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    assert_log_intact(&db);
    let mut store = open(&db);
    assert_eq!(high_water(&mut store), Some(Sequence(400)));
}

#[test]
fn a_batch_the_reducer_ignores_is_refused_without_writing() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let created = ThreadStream::new(t).decide(&create_thread());
    let (state, _) = commit(&mut store, ThreadStream::new(t), batch(cmd(1), 1, created));

    let bogus = Batch {
        command: cmd(2),
        recorded_at: Timestamp(2),
        origin: botd_store::testing::origin(),
        steps: vec![],
        decision: Decision::Accept {
            events: vec![
                ThreadEvent::ThreadRenamed { title: "ok".into() },
                ThreadEvent::TurnRunning {
                    turn: TurnId::from_u128(5),
                },
            ],
            effects: vec![effect(cmd(3), StreamId::Thread(t))],
        },
    };
    let err = store.commit(state, bogus).unwrap_err();
    assert!(
        matches!(
            err,
            CommitError::Ignored {
                index: 1,
                reason: Ignored::TurnNotFound(_)
            }
        ),
        "{err:?}"
    );
    assert_eq!(high_water(&mut store), Some(Sequence(1)));
    assert_eq!(store.read(|r| r.receipt(cmd(2))).unwrap(), None);
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
    assert_eq!(
        store.read(|r| r.thread(t)).unwrap().unwrap().title,
        "fix the parser"
    );
}

#[test]
fn pending_effects_are_added_with_events_and_removed_by_their_receipt() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let p = PROJECT;
    let t = thread_id(1);

    let created = ProjectStream::new(p).decide(&create_project());
    let mut with_effects = batch(cmd(1), 1, created);
    if let Decision::Accept { effects, .. } = &mut with_effects.decision {
        effects.push(effect(cmd(100), StreamId::Thread(t)));
        effects.push(effect(cmd(101), StreamId::Thread(t)));
    }
    let (project, _) = commit(&mut store, ProjectStream::new(p), with_effects);

    let pending = store.read(|r| r.pending_effects(None, 10)).unwrap();
    assert_eq!(
        pending.iter().map(|e| e.command).collect::<Vec<_>>(),
        [cmd(100), cmd(101)]
    );
    assert_eq!(pending[0].source_command, cmd(1));
    assert_eq!(pending[0].target, StreamId::Thread(t));
    assert_eq!(pending[0].kind.0, "test.deliver");
    assert_eq!(pending[0].attempts, 0);
    assert!(pending[0].position < pending[1].position);
    assert_eq!(
        store
            .read(|r| r.pending_effects(Some(pending[0].position), 10))
            .unwrap(),
        pending[1..]
    );

    assert!(
        store
            .record_effect_attempt(cmd(100), Timestamp(5), Some("harness down"))
            .unwrap()
    );
    let first = &store.read(|r| r.pending_effects(None, 1)).unwrap()[0];
    assert_eq!(first.attempts, 1);
    assert_eq!(first.last_attempt_at, Some(Timestamp(5)));
    assert_eq!(first.last_error.as_deref(), Some("harness down"));

    // A reused effect id is refused and nothing of the batch is written.
    let rename = project.decide(&ProjectCommand::Rename { title: "y".into() });
    let mut reuse = batch(cmd(2), 2, rename.clone());
    if let Decision::Accept { effects, .. } = &mut reuse.decision {
        effects.push(effect(cmd(101), StreamId::Thread(t)));
    }
    let err = store.commit(project.clone(), reuse).unwrap_err();
    assert!(
        matches!(err, CommitError::EffectIdTaken(id) if id == cmd(101)),
        "{err:?}"
    );
    assert_eq!(store.read(|r| r.receipt(cmd(2))).unwrap(), None);

    // Carrying out effect 100 is a command with its id; its receipt removes it.
    let thread = ThreadStream::new(t).decide(&create_thread());
    let (thread, _) = commit(&mut store, ThreadStream::new(t), batch(cmd(100), 3, thread));
    let pending = store.read(|r| r.pending_effects(None, 10)).unwrap();
    assert_eq!(
        pending.iter().map(|e| e.command).collect::<Vec<_>>(),
        [cmd(101)]
    );
    assert!(
        !store
            .record_effect_attempt(cmd(100), Timestamp(6), None)
            .unwrap()
    );

    // A rejected carrying-out command also has a receipt, so it completes too.
    let refused = thread.decide(&ThreadCommand::Interrupt {
        turn: TurnId::from_u128(1),
    });
    assert!(refused.is_err());
    commit(&mut store, thread, batch(cmd(101), 4, refused));
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);

    // An effect whose command already ran is refused.
    let mut done = batch(cmd(3), 5, rename);
    if let Decision::Accept { effects, .. } = &mut done.decision {
        effects.push(effect(cmd(100), StreamId::Thread(t)));
    }
    let err = store.commit(project, done).unwrap_err();
    assert!(
        matches!(err, CommitError::EffectIdTaken(id) if id == cmd(100)),
        "{err:?}"
    );
    assert_log_intact(&db);
}

#[test]
fn an_accepted_no_op_has_an_empty_range_at_the_high_water_mark() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let p = PROJECT;
    let created = ProjectStream::new(p).decide(&create_project());
    let (project, _) = commit(&mut store, ProjectStream::new(p), batch(cmd(1), 1, created));
    let same = project.decide(&create_project());
    assert_eq!(same, Ok(vec![]));
    let (project, outcome) = commit(&mut store, project, batch(cmd(2), 2, same));
    assert_eq!(
        outcome,
        Outcome::Accepted {
            events: Sequence(2)..Sequence(2)
        }
    );
    assert_eq!(project.version(), StreamVersion(1));
    assert_eq!(load_project(&mut store, p), project);
}

#[test]
fn commit_returns_the_state_a_reload_produces() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let mut state = ThreadStream::new(t);
    for n in 1..=60 {
        let decided = next_turn_step(&state, n);
        (state, _) = commit(
            &mut store,
            state,
            batch(cmd(n), i64::try_from(n).unwrap(), decided),
        );
    }
    assert_eq!(load_thread(&mut store, t), state);
}

#[test]
fn reads_are_paged_and_the_transcript_is_a_window() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let mut state = ThreadStream::new(t);
    let created = state.decide(&create_thread());
    (state, _) = commit(&mut store, state, batch(cmd(1), 1, created));
    for n in 0..25_u128 {
        let send = state.decide(&ThreadCommand::SendMessage {
            turn: TurnId::from_u128(1000 + n),
            item: botd_domain::ItemId::from_u128(2000 + n),
            message: message(&format!("m{n}")),
        });
        (state, _) = commit(&mut store, state, batch(cmd(10 + n), 2, send));
    }

    let (newest, older, thread) = store
        .read(|r| {
            Ok((
                r.items(t, None, 10)?,
                r.items(t, Some(15), 10)?,
                r.thread(t)?,
            ))
        })
        .unwrap();
    assert_eq!(
        newest.iter().map(|i| i.position).collect::<Vec<_>>(),
        (15..25).collect::<Vec<_>>()
    );
    assert_eq!(
        older.iter().map(|i| i.position).collect::<Vec<_>>(),
        (5..15).collect::<Vec<_>>()
    );
    assert!(matches!(&newest[9].content, ItemContent::UserMessage(m) if m.text == "m24"));
    let thread = thread.unwrap();
    assert_eq!(
        (thread.turn_count, thread.queued_turns, thread.item_count),
        (25, 25, 25)
    );

    let turns = store.read(|r| r.turns(t, Some(3), 10)).unwrap();
    assert_eq!(turns.iter().map(|t| t.ordinal).collect::<Vec<_>>(), [1, 2]);

    let mut after = None;
    let mut seen = Vec::new();
    loop {
        let page = store.read(|r| r.events_after(after, 7)).unwrap();
        let Some(last) = page.last() else { break };
        after = Some(last.sequence);
        seen.extend(page.iter().map(|e| e.sequence.0));
    }
    assert_eq!(seen, (1..=26).collect::<Vec<_>>());
    let tail = store
        .read(|r| r.stream_events(StreamId::Thread(t), StreamVersion(24), 100))
        .unwrap();
    assert_eq!(
        tail.iter().map(|e| e.version.0).collect::<Vec<_>>(),
        [25, 26]
    );
    assert_eq!(
        store
            .read(|r| r.events_after(None, usize::MAX))
            .unwrap()
            .len(),
        26,
        "a huge limit is capped, not refused"
    );
}

#[test]
fn item_rows_carry_a_result_summary_and_the_body_is_fetched_alone() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let t = thread_id(1);
    let (turn, prompt, cmd_item) = (
        TurnId::from_u128(1),
        botd_domain::ItemId::from_u128(2),
        botd_domain::ItemId::from_u128(3),
    );
    let mut state = ThreadStream::new(t);
    let created = state.decide(&create_thread());
    (state, _) = commit(&mut store, state, batch(cmd(1), 1, created));
    let send = state.decide(&ThreadCommand::SendMessage {
        turn,
        item: prompt,
        message: message("run the tests"),
    });
    (state, _) = commit(&mut store, state, batch(cmd(2), 1, send));
    let start = state.decide_engine(&EngineCommand::StartTurn { turn });
    (state, _) = commit(&mut store, state, batch(cmd(3), 1, start));
    let record = state.decide_engine(&EngineCommand::RecordItem {
        turn,
        item: cmd_item,
        content: HarnessContent::Command {
            command: "cargo test".into(),
        },
        outcome: None,
    });
    (state, _) = commit(&mut store, state, batch(cmd(4), 1, record));
    let open_row = store.read(|r| r.items(t, None, 10)).unwrap();
    assert_eq!(open_row[1].result, None);
    assert_eq!(store.read(|r| r.item_result(t, cmd_item)).unwrap(), None);

    let output = ItemResult::Command {
        output: "test result: ok".repeat(1000),
        exit_code: Some(101),
    };
    let close = state.decide_engine(&EngineCommand::CloseItem {
        turn,
        item: cmd_item,
        outcome: ItemOutcome {
            status: ClosedStatus::Failed,
            result: Some(output.clone()),
        },
    });
    (state, _) = commit(&mut store, state, batch(cmd(9), 2, close));
    let (rows, body, none) = store
        .read(|r| {
            Ok((
                r.items(t, None, 10)?,
                r.item_result(t, cmd_item)?,
                r.item_result(t, prompt)?,
            ))
        })
        .unwrap();
    assert_eq!(rows[1].status, ItemStatus::Failed);
    assert_eq!(
        rows[1].result,
        Some(ResultSummary::Command {
            exit_code: Some(101)
        })
    );
    assert_eq!(rows[0].result, None);
    assert_eq!(body, Some(output));
    assert_eq!(none, None);

    let tool_item = botd_domain::ItemId::from_u128(4);
    let failed_tool = ItemResult::Tool {
        output: serde_json::json!("permission denied"),
        is_error: true,
    };
    let record = state.decide_engine(&EngineCommand::RecordItem {
        turn,
        item: tool_item,
        content: HarnessContent::Tool {
            name: "Read".into(),
            input: serde_json::json!({"file_path": "/etc/shadow"}),
        },
        outcome: Some(ItemOutcome {
            status: ClosedStatus::Failed,
            result: Some(failed_tool.clone()),
        }),
    });
    commit(&mut store, state, batch(cmd(10), 1, record));
    let (rows, body) = store
        .read(|r| Ok((r.items(t, None, 10)?, r.item_result(t, tool_item)?)))
        .unwrap();
    assert_eq!(rows[2].status, ItemStatus::Failed);
    assert_eq!(rows[2].result, Some(ResultSummary::Tool { is_error: true }));
    assert_eq!(body, Some(failed_tool));
    support::assert_rebuild_equal(&db);
}

#[test]
fn a_command_id_used_on_another_stream_is_refused() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let (a, b) = (thread_id(1), thread_id(2));
    let created = ThreadStream::new(a).decide(&create_thread());
    commit(&mut store, ThreadStream::new(a), batch(cmd(1), 1, created));
    let refused = ThreadStream::new(a).decide(&ThreadCommand::Rename { title: "x".into() });
    commit(&mut store, ThreadStream::new(b), batch(cmd(2), 2, refused));

    // An accepted and a rejected receipt, each reused on another stream.
    for (id, owner, other) in [(cmd(1), a, b), (cmd(2), b, a)] {
        let other_state = load_thread(&mut store, other);
        let decided = other_state.decide(&create_thread());
        let err = store
            .commit(other_state, batch(id, 3, decided))
            .unwrap_err();
        assert!(
            matches!(
                err,
                CommitError::CommandIdTaken { command, stream }
                    if command == id && stream == StreamId::Thread(owner)
            ),
            "{err:?}"
        );
    }
    assert_eq!(high_water(&mut store), Some(Sequence(1)));
    assert_eq!(
        store.read(|r| r.thread(b)).unwrap(),
        None,
        "B was not created"
    );
    assert_log_intact(&db);
}

fn rename(state: &ThreadStream, title: &str) -> Result<Vec<ThreadEvent>, Rejection> {
    state.decide(&ThreadCommand::Rename {
        title: title.to_owned(),
    })
}

/// `state` with `decided` folded in, as the engine holds it after deciding.
fn folded(state: &ThreadStream, decided: &Result<Vec<ThreadEvent>, Rejection>) -> ThreadStream {
    let mut next = state.clone();
    for event in decided.as_ref().unwrap() {
        next.apply(event, Timestamp(5)).unwrap();
    }
    next
}

/// The outcomes `a_group_commits_each_batch_on_its_own` expects, batch by batch.
fn assert_group_outcomes(results: &[Result<Committed<ThreadStream>, CommitError>]) {
    assert_eq!(results.len(), 8);
    let ok = |n: usize| results[n].as_ref().unwrap();
    assert_eq!(
        ok(0).outcome,
        Outcome::Accepted {
            events: Sequence(3)..Sequence(4)
        }
    );
    assert!(
        matches!(results[1], Err(CommitError::VersionConflict { .. })),
        "{:?}",
        results[1]
    );
    assert!(
        matches!(results[2], Err(CommitError::Ignored { index: 0, .. })),
        "{:?}",
        results[2]
    );
    assert_eq!(
        ok(3).outcome,
        Outcome::Accepted {
            events: Sequence(4)..Sequence(5)
        }
    );
    assert!(
        matches!(results[4], Err(CommitError::EffectIdTaken(id)) if id == cmd(1)),
        "{:?}",
        results[4]
    );
    assert!(ok(5).duplicate);
    assert_eq!(ok(5).outcome, ok(0).outcome);
    assert!(
        matches!(results[6], Err(CommitError::CommandIdTaken { .. })),
        "{:?}",
        results[6]
    );
    assert_eq!(
        ok(7).outcome,
        Outcome::Accepted {
            events: Sequence(5)..Sequence(6)
        }
    );
}

#[test]
fn a_group_commits_each_batch_on_its_own() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let (a, b, c, d) = (thread_id(1), thread_id(2), thread_id(3), thread_id(4));
    let created = ThreadStream::new(a).decide(&create_thread());
    let (a_state, _) = commit(&mut store, ThreadStream::new(a), batch(cmd(1), 1, created));
    let created = ThreadStream::new(b).decide(&create_thread());
    let (b_state, _) = commit(&mut store, ThreadStream::new(b), batch(cmd(2), 1, created));

    let a1 = rename(&a_state, "a1");
    let a_after_1 = folded(&a_state, &a1);
    let a2 = rename(&a_after_1, "a2");
    let mut owing = batch(cmd(14), 5, ThreadStream::new(c).decide(&create_thread()));
    if let Decision::Accept { effects, .. } = &mut owing.decision {
        effects.push(effect(cmd(1), StreamId::Thread(a)));
    }
    let mut ignored = batch(
        cmd(12),
        5,
        Ok(vec![ThreadEvent::TurnRunning {
            turn: TurnId::from_u128(9),
        }]),
    );
    if let Decision::Accept { effects, .. } = &mut ignored.decision {
        effects.push(effect(cmd(99), StreamId::Thread(a)));
    }
    let group = vec![
        (a_state.clone(), batch(cmd(10), 5, a1)),
        // Decided against a version B has moved past.
        (
            ThreadStream::new(b),
            batch(cmd(11), 5, rename(&b_state, "stale")),
        ),
        (b_state.clone(), ignored),
        // The same stream again, decided against the state batch 0 leads to.
        (a_after_1, batch(cmd(13), 5, a2)),
        // Owes an effect whose command already ran.
        (ThreadStream::new(c), owing),
        // A retry of batch 0 inside the same group.
        (a_state, batch(cmd(10), 6, Ok(vec![]))),
        // A command id thread A's create already used.
        (
            ThreadStream::new(d),
            batch(cmd(1), 5, ThreadStream::new(d).decide(&create_thread())),
        ),
        (b_state.clone(), batch(cmd(17), 5, rename(&b_state, "b1"))),
    ];
    let results = store.commit_group(group).unwrap();
    assert_group_outcomes(&results);
    let ok = |n: usize| results[n].as_ref().unwrap();
    assert_eq!(ok(3).state, load_thread(&mut store, a));
    assert_eq!(ok(7).state, load_thread(&mut store, b));

    assert_eq!(high_water(&mut store), Some(Sequence(5)));
    let (ta, tb, tc, td) = store
        .read(|r| Ok((r.thread(a)?, r.thread(b)?, r.thread(c)?, r.thread(d)?)))
        .unwrap();
    assert_eq!(
        (ta.unwrap().title, tb.unwrap().title),
        ("a2".into(), "b1".into())
    );
    assert_eq!((tc, td), (None, None));
    assert_eq!(store.read(|r| r.pending_effects(None, 10)).unwrap(), []);
    for refused in [11, 12, 14] {
        assert_eq!(store.read(|r| r.receipt(cmd(refused))).unwrap(), None);
    }
    assert_eq!(store.commit_group::<ThreadStream>(vec![]).unwrap().len(), 0);
    drop(store);
    assert_log_intact(&db);
    support::assert_rebuild_equal(&db);
}

#[test]
fn an_uncertain_attempt_survives_reopen_and_blocks_even_an_unmarked_retry() {
    let db = TestDatabase::new();
    let mut store = open(&db);
    let created = ProjectStream::new(PROJECT).decide(&create_project());
    let mut request = batch(cmd(1), 1, created);
    let id = cmd(100);
    if let Decision::Accept { effects, .. } = &mut request.decision {
        effects.push(effect(id, StreamId::Thread(thread_id(1))));
    }
    commit(&mut store, ProjectStream::new(PROJECT), request);
    let marker = "unknown outcome";
    assert!(
        store
            .claim_effect_attempt(id, Timestamp(2), marker, true)
            .unwrap()
    );
    drop(store);
    let mut store = open(&db);
    assert!(!store.clear_effect_error(id, "other").unwrap());
    for mark in [true, false] {
        assert!(
            !store
                .claim_effect_attempt(id, Timestamp(3), marker, mark)
                .unwrap()
        );
    }
    let pending = store.read(|r| r.pending_effects(None, 1)).unwrap();
    assert_eq!(pending[0].attempts, 1);
    assert_eq!(pending[0].last_error.as_deref(), Some(marker));
    assert!(store.clear_effect_error(id, marker).unwrap());
    assert!(!store.clear_effect_error(id, marker).unwrap());
    assert!(
        store
            .claim_effect_attempt(id, Timestamp(4), marker, false)
            .unwrap()
    );
    let pending = store.read(|r| r.pending_effects(None, 1)).unwrap();
    assert_eq!(pending[0].attempts, 2);
    assert_eq!(pending[0].last_error, None);
}
