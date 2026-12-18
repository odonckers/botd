//! The decision queue's second list, and the journal's kinds, as a client
//! folds and reads them.

use botd_domain::{Attention, DecisionId, DecisionKind, ProjectId, TaskId, ThreadId, Timestamp};
use botd_protocol::{AgentDecision, JournalEntry, JournalKind, ShellChange, ShellSnapshot};

fn raised(n: u128, kind: DecisionKind) -> AgentDecision {
    AgentDecision {
        decision: DecisionId::from_u128(n),
        thread: ThreadId::from_u128(9),
        project: ProjectId::from_u128(3),
        task: Some(TaskId::from_u128(1)),
        kind,
        question: "Ship it?".to_owned(),
        options: vec!["yes".to_owned(), "no".to_owned()],
        gate: None,
        raised_at: Timestamp(1_500),
    }
}

#[test]
fn an_agent_decision_joins_the_end_once_and_leaves_when_closed() {
    let mut shell = ShellSnapshot::default();
    for n in [2, 1, 2] {
        shell.apply(&ShellChange::AgentDecisionOpened {
            decision: raised(n, DecisionKind::Question),
        });
    }
    assert_eq!(
        shell
            .agent_decisions
            .iter()
            .map(|d| d.decision)
            .collect::<Vec<_>>(),
        [DecisionId::from_u128(1), DecisionId::from_u128(2)],
        "oldest first: the second open of 2 moved it to the end"
    );
    shell.apply(&ShellChange::AgentDecisionClosed {
        decision: DecisionId::from_u128(1),
    });
    assert_eq!(shell.agent_decisions.len(), 1);
    shell.apply(&ShellChange::AgentDecisionClosed {
        decision: DecisionId::from_u128(7),
    });
    assert_eq!(
        shell.agent_decisions.len(),
        1,
        "an unknown id changes nothing"
    );
}

#[test]
fn an_agent_decision_reads_as_the_frames_page_writes_it() {
    let text = r#"{"decision":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01","thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","project":"0193b0a0-1111-7000-8000-000000000001","kind":{"kind":"attention","cause":"capture_unfiled","capture":"0193b0a3-2222-7000-8000-000000000002"},"question":"chief has not filed it","options":[],"raised_at":1700000000000}"#;
    let read: AgentDecision = serde_json::from_str(text).unwrap();
    assert!(read.task.is_none() && read.options.is_empty());
    assert!(matches!(
        read.kind,
        DecisionKind::Attention {
            cause: Attention::CaptureUnfiled { .. }
        }
    ));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(text).unwrap(),
        serde_json::to_value(&read).unwrap()
    );
    let change =
        r#"{"kind":"agent_decision_closed","decision":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01"}"#;
    assert!(matches!(
        serde_json::from_str::<ShellChange>(change).unwrap(),
        ShellChange::AgentDecisionClosed { .. }
    ));
}

#[test]
fn a_journal_line_is_a_status_line_unless_it_says_it_is_a_note() {
    let status: JournalEntry = serde_json::from_str(r#"{"at":1,"line":"Reading."}"#).unwrap();
    assert_eq!(status.kind, JournalKind::Status);
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"at":1,"line":"Reading."}"#
    );
    let note: JournalEntry =
        serde_json::from_str(r#"{"at":2,"kind":"note","line":"Mind the cache."}"#).unwrap();
    assert_eq!(note.kind, JournalKind::Note);
}

#[test]
fn a_snapshot_from_a_server_before_agent_decisions_reads_with_none() {
    let old = r#"{"projects":[],"threads":[],"decisions":[],"bots":[],"tasks":[]}"#;
    let shell: ShellSnapshot = serde_json::from_str(old).unwrap();
    assert_eq!(shell.agent_decisions, []);
}
