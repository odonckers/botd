//! What happened, as the hub's fold sees it: the notifications one log event
//! causes.

use botd_domain::{
    Event, NotifiedEvent, ReadModel, RecordedEvent, RequestDetails, TITLE_LIMIT, TaskId,
    TaskOutcome, TaskPhase, ThreadEvent, ThreadId, TurnOutcome, clip,
};
use botd_protocol::{Ask, Notification, ShellChange};

use crate::summary::Update;

/// The longest question or detail, in characters.
const TEXT: usize = 2000;

/// The notifications `event` causes, given what it did to the shell.
pub(crate) fn notices(
    model: &ReadModel,
    event: &RecordedEvent,
    update: &Update,
) -> Vec<Notification> {
    let mut out = Vec::new();
    for change in &update.changes {
        match change {
            ShellChange::AgentDecisionOpened { decision: d } => out.push(Notification {
                ask: Some(Ask::Decision {
                    id: d.decision,
                    question: clip(&d.question, TEXT),
                    choices: d.options.iter().map(|o| clip(o, TITLE_LIMIT)).collect(),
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
            _ => {}
        }
    }
    for task in &update.ended {
        let (kind, what) = if task.phase == TaskPhase::Done {
            (NotifiedEvent::TaskFinished, "finished")
        } else {
            (NotifiedEvent::TaskFailed, "failed")
        };
        let bot = model.bot(task.bot);
        let detail = bot
            .and_then(|b| b.task(task.id))
            .and_then(|t| t.outcome())
            .map(|o| match o {
                TaskOutcome::Done { summary } => summary.clone(),
                TaskOutcome::Failed { reason } => reason.clone(),
            });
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
            options
                .iter()
                .map(|o| clip(&o.label, TITLE_LIMIT))
                .collect(),
        ),
        RequestDetails::Question { questions } => {
            let question = questions
                .iter()
                .map(|q| q.prompt.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let choices = match questions.as_slice() {
                [only] => only
                    .options
                    .iter()
                    .map(|o| clip(&o.label, TITLE_LIMIT))
                    .collect(),
                _ => Vec::new(),
            };
            (question, choices)
        }
    }
}

/// A title: one line, at most [`TITLE_LIMIT`] characters.
fn title(text: &str) -> String {
    clip(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        TITLE_LIMIT,
    )
}
