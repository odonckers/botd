//! The tools that put something before the person: a decision to answer, and
//! the filing of a thought the person handed the bot.

use botd_domain::{
    BotEngineCommand, CommandId, DecisionId, DecisionKind, EngineCommand, FileAs, InboxId, TaskId,
    ThreadId, title_of,
};
use botd_store::Outcome;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Audience, Caller, NAMESPACE, ToolError, open_tasks, refuse};
use crate::actor::Msg;
use crate::{Engine, EngineError, effects};

/// What `raise_decision` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct RaiseDecision {
    /// What the person is asked. They read this and the options, not your
    /// conversation, so say what they need to decide.
    question: String,
    /// The choices, at most 8. The person picks one or answers in their own
    /// words.
    options: Option<Vec<String>>,
    /// The task the decision is about. Leave it out when you are a worker.
    task: Option<TaskId>,
}

/// What `withdraw_decision` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct WithdrawDecision {
    /// A decision this thread raised.
    decision: DecisionId,
}

/// How a thought is filed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Filing {
    /// A line in the journal of an open task.
    Note,
    /// A part of an open task, started at once.
    Subtask,
    /// A task of its own, started at once.
    Task,
}

/// What `file_capture` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct FileCapture {
    /// The capture, as the message that carried it says.
    capture: InboxId,
    /// How to file it.
    filing: Filing,
    /// The open task a note goes on or a subtask is a part of.
    task: Option<TaskId>,
    /// The note, or the brief of the subtask or task. Defaults to the
    /// thought's own words.
    text: Option<String>,
    /// A line to show for the subtask or task. Defaults to the first line of
    /// the text.
    title: Option<String>,
}

/// An id for what the same call from the same thread in the same turn is.
/// The turn is part of it, so the same words asked in another turn are
/// another call.
fn call_source(caller: &Caller, parts: &[&[u8]]) -> Uuid {
    let turn = caller
        .view
        .active_turn
        .map_or(Uuid::nil(), |(t, _)| t.as_uuid());
    let mut name = caller.thread.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(turn.as_bytes());
    for part in parts {
        name.push(0);
        name.extend_from_slice(part);
    }
    Uuid::new_v5(&NAMESPACE, &name)
}

impl Engine {
    /// Raises a decision on the caller's own thread, which is durable before
    /// this returns. The decision belongs to a task of the caller's bot.
    pub(super) async fn raise_decision(
        &self,
        caller: &Caller,
        call: RaiseDecision,
    ) -> Result<Value, ToolError> {
        let RaiseDecision {
            question,
            options,
            task,
        } = call;
        let task = match (caller.audience, task) {
            (Audience::Worker(own), None) => Some(own),
            (Audience::Worker(own), Some(named)) if named == own => Some(own),
            (Audience::Worker(own), Some(_)) => {
                return refuse(format!(
                    "This worker serves task {own}, and its decisions belong to it. Leave `task` out."
                ));
            }
            (Audience::Bot, None) => None,
            (Audience::Bot, Some(named)) => {
                let open = caller
                    .state
                    .bot()
                    .and_then(|b| b.task(named))
                    .is_some_and(|t| t.phase().is_open());
                if !open {
                    return refuse(format!(
                        "Task {named} is not one of this bot's open tasks. {}",
                        open_tasks(&caller.state)
                    ));
                }
                Some(named)
            }
        };
        let options = options.unwrap_or_default();
        let task_part = task.map(|t| t.to_string()).unwrap_or_default();
        let mut parts = vec![question.as_bytes(), task_part.as_bytes()];
        parts.extend(options.iter().map(String::as_bytes));
        let source = call_source(caller, &parts);
        let decision =
            DecisionId::from_uuid(effects::derived("decision", caller.thread, source).as_uuid());
        let command = EngineCommand::RaiseDecision {
            decision,
            kind: DecisionKind::Question,
            task,
            question,
            options,
        };
        let id = effects::derived("raise", caller.thread, source);
        self.thread_fact(caller.thread, id, command).await?;
        Ok(json!({"decision": decision, "task": task}))
    }

    /// Takes back a decision the caller's thread raised.
    pub(super) async fn withdraw_decision(
        &self,
        caller: &Caller,
        call: WithdrawDecision,
    ) -> Result<Value, ToolError> {
        let id = effects::derived("withdraw", caller.thread, call.decision.as_uuid());
        let command = EngineCommand::WithdrawDecision {
            decision: call.decision,
        };
        self.thread_fact(caller.thread, id, command).await?;
        Ok(json!({"withdrawn": true}))
    }

    /// Files a thought of the caller's bot, once, as a note, a subtask or a
    /// task. Filing it the same way again answers the same task.
    pub(super) async fn file_capture(
        &self,
        caller: &Caller,
        call: FileCapture,
    ) -> Result<Value, ToolError> {
        let FileCapture {
            capture,
            filing,
            task,
            text,
            title,
        } = call;
        let Some(record) = caller.state.bot() else {
            return refuse("This bot no longer exists.");
        };
        let Some(held) = record.capture(capture) else {
            return refuse(format!(
                "Capture {capture} is not one of this bot's. Use the id the message that carried \
                 it gave."
            ));
        };
        let text = text
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| held.text().to_owned());
        // Where a note or a subtask goes must be a task that is open, which
        // the bot can choose from the ones it is told of. A capture that is
        // filed already answers from the record instead.
        let open = |named: TaskId| {
            record.task(named).is_some_and(|t| t.phase().is_open()) || held.filed().is_some()
        };
        let parent = match (filing, task) {
            (Filing::Note | Filing::Subtask, None) => {
                return refuse(format!(
                    "A {} needs the task it goes with: name it with `task`. {}",
                    if filing == Filing::Note {
                        "note"
                    } else {
                        "subtask"
                    },
                    open_tasks(&caller.state)
                ));
            }
            (Filing::Note | Filing::Subtask, Some(named)) if !open(named) => {
                return refuse(format!(
                    "Task {named} is not one of this bot's open tasks. {}",
                    open_tasks(&caller.state)
                ));
            }
            (_, named) => named,
        };
        let made = |tag: &str, parent: Option<TaskId>| {
            let mut name = capture.as_uuid().as_bytes().to_vec();
            name.extend_from_slice(tag.as_bytes());
            if let Some(parent) = parent {
                name.extend_from_slice(parent.as_uuid().as_bytes());
            }
            TaskId::from_uuid(Uuid::new_v5(&NAMESPACE, &name))
        };
        let title = title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&text));
        let (how, went) = match (filing, parent) {
            (Filing::Note, Some(task)) => (FileAs::Note { task, note: text }, task),
            (Filing::Subtask, Some(parent)) => {
                let task = made("subtask", Some(parent));
                (
                    FileAs::Subtask {
                        task,
                        parent,
                        title,
                        brief: text,
                    },
                    task,
                )
            }
            (Filing::Task, _) => {
                let task = made("task", None);
                (
                    FileAs::Task {
                        task,
                        title,
                        brief: text,
                    },
                    task,
                )
            }
            (Filing::Note | Filing::Subtask, None) => unreachable!("refused above"),
        };
        self.tool_fact(
            caller,
            BotEngineCommand::FileCapture {
                capture,
                filing: how,
            },
        )
        .await?;
        Ok(json!({"filed": filing, "task": went}))
    }

    /// Commits a fact on `thread`'s own stream, under `id`, and says why the
    /// stream refuses it. The thread's actor decides it, so it is durable when
    /// this returns.
    async fn thread_fact(
        &self,
        thread: ThreadId,
        id: CommandId,
        command: EngineCommand,
    ) -> Result<(), ToolError> {
        let (reply, rx) = oneshot::channel();
        self.shared.send(thread, Msg::Engine { id, command, reply });
        match rx.await.map_err(|_| EngineError::Unavailable)?? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => refuse(format!("{rejection}.")),
        }
    }
}
