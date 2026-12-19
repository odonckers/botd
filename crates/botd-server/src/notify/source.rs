//! What happened, as the hub's fold sees it: the notifications one log event
//! causes.

use std::collections::HashMap;

use botd_domain::{
    Event, ReadModel, RecordedEvent, RequestDetails, TaskId, TaskPhase, ThreadEvent, ThreadId,
    TurnOutcome,
};
use botd_protocol::{Ask, Notification, NotifiedEvent, ShellChange};

/// The longest title, in characters.
const TITLE: usize = 120;
/// The longest question or detail, in characters.
const TEXT: usize = 2000;

/// What the hub has seen of tasks, which says when one finishes.
#[derive(Default)]
pub(crate) struct Watch {
    phases: HashMap<TaskId, TaskPhase>,
}

impl Watch {
    /// The notifications `event` causes, given the shell changes it made.
    /// Call it for every event, so a task's phase is known when it ends.
    pub(crate) fn observe(
        &mut self,
        model: &ReadModel,
        event: &RecordedEvent,
        changes: &[ShellChange],
    ) -> Vec<Notification> {
        let mut out = Vec::new();
        for change in changes {
            match change {
                ShellChange::AgentDecisionOpened { decision: d } => out.push(Notification {
                    ask: Some(Ask::Decision {
                        id: d.decision,
                        question: clip(&d.question, TEXT),
                        choices: d.options.iter().map(|o| clip(o, TITLE)).collect(),
                    }),
                    ..asks(model, event, d.thread, d.task, &d.question)
                }),
                ShellChange::DecisionOpened { decision: d } => {
                    let (question, choices) = describe(&d.details);
                    out.push(Notification {
                        ask: Some(Ask::Request {
                            id: d.request,
                            question: clip(&question, TEXT),
                            choices,
                        }),
                        ..asks(model, event, d.thread, d.task, &question)
                    });
                }
                ShellChange::TaskUpserted { task } => {
                    let before = self.phases.insert(task.id, task.phase);
                    let kind = match task.phase {
                        TaskPhase::Done => NotifiedEvent::TaskFinished,
                        TaskPhase::Failed => NotifiedEvent::TaskFailed,
                        _ => continue,
                    };
                    if before == Some(task.phase) {
                        continue;
                    }
                    let bot = model.bot(task.bot);
                    let outcome = bot.and_then(|b| b.task(task.id)).and_then(|t| t.outcome());
                    let detail = outcome.map(|o| match o {
                        botd_domain::TaskOutcome::Done { summary } => summary.clone(),
                        botd_domain::TaskOutcome::Failed { reason } => reason.clone(),
                    });
                    let what = if kind == NotifiedEvent::TaskFinished {
                        "finished"
                    } else {
                        "failed"
                    };
                    out.push(Notification {
                        event: kind,
                        at: event.recorded_at,
                        title: title(&format!("Task {what}: {}", task.title)),
                        detail: detail.map(|d| clip(&d, TEXT)).filter(|d| !d.is_empty()),
                        bot: bot.map(|b| b.name().to_string()),
                        thread: None,
                        task: Some(task.id),
                        ask: None,
                    });
                }
                _ => {}
            }
        }
        if let Event::Thread { thread, event: e } = &event.event
            && let ThreadEvent::TurnFinishing { outcome, .. } = e
        {
            let (kind, detail, what) = match outcome {
                TurnOutcome::Completed => (NotifiedEvent::TurnFinished, None, "finished a turn"),
                TurnOutcome::Failed { message } => (
                    NotifiedEvent::TurnFailed,
                    Some(clip(message, TEXT)),
                    "had a turn fail",
                ),
                TurnOutcome::Interrupted => return out,
            };
            let (who, bot, task) = whose(model, *thread);
            out.push(Notification {
                event: kind,
                at: event.recorded_at,
                title: title(&format!("{who} {what}")),
                detail,
                bot,
                thread: Some(*thread),
                task,
                ask: None,
            });
        }
        out
    }
}

/// A `decision` notification without its ask.
fn asks(
    model: &ReadModel,
    event: &RecordedEvent,
    thread: ThreadId,
    task: Option<TaskId>,
    question: &str,
) -> Notification {
    let (who, bot, role_task) = whose(model, thread);
    Notification {
        event: NotifiedEvent::Decision,
        at: event.recorded_at,
        title: title(&format!("{who} needs your answer: {question}")),
        detail: None,
        bot,
        thread: Some(thread),
        task: task.or(role_task),
        ask: None,
    }
}

/// The name to show for a thread, the bot it belongs to, and the task it
/// serves.
fn whose(model: &ReadModel, thread: ThreadId) -> (String, Option<String>, Option<TaskId>) {
    let Some(t) = model.thread(thread) else {
        return ("A thread".to_owned(), None, None);
    };
    let bot = t
        .role()
        .bot()
        .and_then(|id| model.bot(id))
        .map(|b| b.name().to_string());
    let who = bot.clone().unwrap_or_else(|| t.title().to_owned());
    (who, bot, t.role().task())
}

/// A harness request as a question and the labels of its options.
fn describe(details: &RequestDetails) -> (String, Vec<String>) {
    match details {
        RequestDetails::Approval {
            summary, options, ..
        } => (
            summary.clone(),
            options.iter().map(|o| clip(&o.label, TITLE)).collect(),
        ),
        RequestDetails::Question { questions } => {
            let question = questions
                .iter()
                .map(|q| q.prompt.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let choices = match questions.as_slice() {
                [only] => only.options.iter().map(|o| clip(&o.label, TITLE)).collect(),
                _ => Vec::new(),
            };
            (question, choices)
        }
    }
}

/// A title: one line, at most [`TITLE`] characters.
fn title(text: &str) -> String {
    clip(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        TITLE,
    )
}

/// `text`, cut with `…` when it does not.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}
