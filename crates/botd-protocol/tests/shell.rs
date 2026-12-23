//! How the shell's changes fold, for the tasks a client lists.

use botd_domain::{BotId, TaskId, TaskPhase, ThreadId, Timestamp};
use botd_protocol::{ShellChange, ShellSnapshot, TaskSummary};

fn task(n: u128, title: &str, phase: TaskPhase) -> TaskSummary {
    TaskSummary {
        journal_len: 0,
        after: Vec::new(),
        waiting_on: Vec::new(),
        id: TaskId::from_u128(n),
        bot: BotId::from_u128(1),
        title: title.to_owned(),
        phase,
        doing: None,
        parent: None,
        project: None,
        open_decisions: 0,
        needs_user: false,
        threads: vec![ThreadId::from_u128(9)],
        created_at: Timestamp(1_000),
        updated_at: Timestamp(2_000),
    }
}

#[test]
fn a_task_upserted_replaces_the_one_with_its_id_and_removed_drops_it() {
    let mut shell = ShellSnapshot::default();
    shell.apply(&ShellChange::TaskUpserted {
        task: task(2, "second", TaskPhase::Queued),
    });
    shell.apply(&ShellChange::TaskUpserted {
        task: task(1, "first", TaskPhase::Queued),
    });
    assert_eq!(
        shell
            .tasks
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"],
        "by id"
    );
    let mut working = task(1, "first", TaskPhase::Working);
    working.journal_len = 2;
    working.doing = Some("Reading the code.".to_owned());
    let change = ShellChange::TaskUpserted {
        task: working.clone(),
    };
    let encoded = serde_json::to_vec(&change).unwrap();
    shell.apply(&serde_json::from_slice(&encoded).unwrap());
    assert_eq!(shell.tasks.len(), 2);
    assert_eq!(shell.task(TaskId::from_u128(1)), Some(&working));
    shell.apply(&ShellChange::TaskRemoved {
        task: TaskId::from_u128(1),
    });
    assert_eq!(shell.task(TaskId::from_u128(1)), None);
    assert_eq!(shell.tasks.len(), 1);
}

#[test]
fn a_snapshot_from_a_server_before_tasks_reads_with_none() {
    let old = r#"{"projects":[],"threads":[],"decisions":[],"bots":[]}"#;
    let shell: ShellSnapshot = serde_json::from_str(old).unwrap();
    assert_eq!(shell.tasks.len(), 0);
}

#[test]
fn an_older_task_summary_without_a_journal_length_is_still_readable() {
    let summary = task(1, "Build", TaskPhase::Working);
    let mut value = serde_json::to_value(&summary).unwrap();
    assert_eq!(
        value.as_object_mut().unwrap().remove("journal_len"),
        Some(serde_json::json!(0))
    );
    assert_eq!(
        serde_json::from_value::<TaskSummary>(value).unwrap(),
        summary
    );
}
