//! What a client sends a bot, and reads of the tasks it files.

use botd_domain::{
    BotCommand, BotId, BotName, CommandId, DecisionAnswer, DecisionId, InboxId, TaskId, ThreadId,
};
use botd_protocol::{CommandOutcome, ProjectSelector, RequestBody, ResponseBody, TaskDetail};

use crate::{Client, CommandError, outcome, unexpected};

/// The work a client hands a bot with [`Client::submit_task`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewTask {
    /// The work, in the person's words.
    pub prompt: String,
    /// The bot's name. `None` is the server's default bot.
    pub bot: Option<BotName>,
    /// Where the work happens. `None` is the bot's home.
    pub project: Option<ProjectSelector>,
    /// A line to show for the task. `None` is the prompt's first line.
    pub title: Option<String>,
}

/// The thought a client hands a bot with [`Client::capture`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewCapture {
    /// The thought, in the person's words.
    pub text: String,
    /// The bot's name. `None` is the server's default bot.
    pub bot: Option<BotName>,
    /// Where a task made from the thought runs. `None` is the bot's home.
    pub project: Option<ProjectSelector>,
}

impl Client {
    /// Sends a command to a bot, with the same retry rule.
    pub async fn bot_command(
        &self,
        bot: BotId,
        id: CommandId,
        command: BotCommand,
    ) -> Result<CommandOutcome, CommandError> {
        let body = RequestBody::BotCommand {
            bot,
            command_id: id,
            command,
        };
        outcome(self.request(body).await?)
    }

    /// Hands a bot work, which it files as a task, and returns the task and
    /// the bot that took it. The task's id comes from `id`, so a retry under
    /// the same one files no second. With no `bot`, the server's default bot
    /// takes it.
    pub async fn submit_task(
        &self,
        id: CommandId,
        task: NewTask,
    ) -> Result<(TaskId, BotId), CommandError> {
        let body = RequestBody::SubmitTask {
            command_id: id,
            prompt: task.prompt,
            bot: task.bot,
            project: task.project,
            title: task.title,
        };
        match self.request(body).await? {
            ResponseBody::TaskSubmitted { task, bot } => Ok((task, bot)),
            other => Err(unexpected(&other)),
        }
    }

    /// Reads one task in full.
    pub async fn read_task(&self, task: TaskId) -> Result<TaskDetail, CommandError> {
        match self.request(RequestBody::ReadTask { task }).await? {
            ResponseBody::Task { task } => Ok(*task),
            other => Err(unexpected(&other)),
        }
    }

    /// Hands a bot a loose thought, which it files as a note, a subtask or a
    /// task, and returns the capture and the bot that took it. The capture's
    /// id comes from `id`, so a retry under the same one stores no second.
    /// With no `bot`, the server's default bot takes it.
    pub async fn capture(
        &self,
        id: CommandId,
        capture: NewCapture,
    ) -> Result<(InboxId, BotId), CommandError> {
        let body = RequestBody::Capture {
            command_id: id,
            text: capture.text,
            bot: capture.bot,
            project: capture.project,
        };
        match self.request(body).await? {
            ResponseBody::CaptureStored { capture, bot } => Ok((capture, bot)),
            other => Err(unexpected(&other)),
        }
    }

    /// Answers a decision an agent raised on `thread`, with the same retry
    /// rule as a command.
    pub async fn answer_decision(
        &self,
        thread: ThreadId,
        decision: DecisionId,
        id: CommandId,
        answer: DecisionAnswer,
    ) -> Result<CommandOutcome, CommandError> {
        let body = RequestBody::AnswerDecision {
            thread,
            decision,
            command_id: id,
            answer,
        };
        outcome(self.request(body).await?)
    }
}
