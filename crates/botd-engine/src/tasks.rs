//! Handing a bot work and ending it: what a client's `submit_task` and
//! `cancel_task` do.
//!
//! A task lives on its bot's stream. Filing one commits `TaskSubmitted`
//! with the effect that puts it in the standing thread's inbox, so the work
//! is durable the moment the call returns, whether or not the bot's thread
//! is running. The thread's actor carries the effect out when it is woken,
//! at boot, or when it starts.

use botd_domain::{
    BotCommand, BotEngineCommand, BotId, BotName, BotStream, CommandId, Origin, ProjectSelector,
    Rejection, TaskId, title_of,
};
use botd_store::Outcome;
use uuid::Uuid;

use crate::{Engine, EngineError, effects, stream};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d74_736b_7300_0000_0000_0001);

/// A task a client hands a bot.
#[derive(Clone, Debug)]
pub struct TaskRequest {
    pub bot: BotName,
    /// The work, in the person's words.
    pub prompt: String,
    /// A line to show for the task. Defaults to the prompt's first line.
    pub title: Option<String>,
    pub project: Option<ProjectSelector>,
    /// The bot's tasks the new one comes after.
    pub after: Vec<botd_domain::TaskLink>,
}

/// The task a bot took, and the bot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submitted {
    pub task: TaskId,
    pub bot: BotId,
}

/// Why a task was not filed.
#[derive(Debug)]
pub enum SubmitError {
    /// The server has no bot called `name`. `known` names the ones it has.
    NoSuchBot {
        name: BotName,
        known: Vec<String>,
    },
    /// No project has that title, or the path is not a folder.
    ProjectNotFound(String),
    /// The stream refused what `what` handed it: the bot was removed, has
    /// no standing thread yet, or the words are empty or too long.
    Rejected {
        what: Handed,
        rejection: Rejection,
    },
    Engine(EngineError),
}

/// What a person handed the server, for the sentence that says it was
/// refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handed {
    Task,
    Thought,
    Project,
}

impl Handed {
    fn noun(self) -> &'static str {
        match self {
            Self::Task => "the prompt",
            Self::Thought => "the thought",
            Self::Project => "the project",
        }
    }
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchBot { name, known } if known.is_empty() => {
                write!(f, "no bot is called {name}, and the server has none")
            }
            Self::NoSuchBot { name, known } => {
                write!(
                    f,
                    "no bot is called {name}; the bots are {}",
                    known.join(", ")
                )
            }
            Self::ProjectNotFound(why) => f.write_str(why),
            Self::Rejected {
                what,
                rejection: Rejection::EmptyMessage,
            } => write!(f, "{} is empty", what.noun()),
            Self::Rejected { what, rejection } => {
                write!(f, "{} was refused: {rejection}", what.noun())
            }
            Self::Engine(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SubmitError {}

impl From<EngineError> for SubmitError {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

impl Engine {
    /// Files a task with a bot. The task's id comes from `command`, so
    /// sending the same request again files nothing more and answers the
    /// same task. The bot's thread reads it from its inbox, which the call
    /// wakes; whether it has is the task's phase.
    pub async fn submit_task(
        &self,
        command: CommandId,
        origin: Origin,
        request: TaskRequest,
    ) -> Result<Submitted, SubmitError> {
        if effects::is_derived(command) {
            return Err(EngineError::ReservedCommandId(command).into());
        }
        let bot = self.bot_named(&request.bot).await?;
        let project = match &request.project {
            Some(selector) => Some(self.resolve_project(selector, &origin).await?),
            None => None,
        };
        let task = TaskId::from_uuid(Uuid::new_v5(&NAMESPACE, command.as_uuid().as_bytes()));
        let title = request
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&request.prompt));
        let fact = BotEngineCommand::SubmitTask {
            after: request.after,
            task,
            title,
            brief: request.prompt,
            project,
        };
        let shared = std::sync::Arc::clone(&self.shared);
        match stream::bot_fact(&self.shared, bot, command, origin, move |s| {
            if !shared.bots.directory().human_target(bot) {
                return Err(botd_domain::Rejection::NotCreated);
            }
            s.decide(&fact)
        })
        .await?
        {
            Outcome::Accepted { .. } => Ok(Submitted { task, bot }),
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected {
                what: Handed::Task,
                rejection,
            }),
        }
    }

    /// Applies a client's command to a bot. Like a thread's command, one
    /// seen before answers its first outcome, and a version 5 id is
    /// refused. A task that ends stops its workers.
    pub async fn bot_command(
        &self,
        bot: BotId,
        id: CommandId,
        origin: Origin,
        command: BotCommand,
    ) -> Result<Outcome, EngineError> {
        if effects::is_derived(id) {
            return Err(EngineError::ReservedCommandId(id));
        }
        if self.shared.stopping() {
            return Err(EngineError::Unavailable);
        }
        stream::bot_fact(&self.shared, bot, id, origin, move |s| {
            s.decide_client(&command)
        })
        .await
    }

    /// The id of the bot of this name that is not removed.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the reader's lifetime"
    )]
    pub(crate) async fn bot_named(&self, name: &BotName) -> Result<BotId, SubmitError> {
        let rows = self.read(|r| r.bots()).await?;
        let directory = self.directory();
        let bots = rows
            .into_iter()
            .filter(|b| {
                !b.removed
                    && directory
                        .unique(b.id)
                        .is_some_and(|d| !d.internal() && d.name.as_str() == b.name)
            })
            .collect::<Vec<_>>();
        bots.iter()
            .find(|b| b.name == name.as_str())
            .map(|b| b.id)
            .ok_or_else(|| SubmitError::NoSuchBot {
                name: name.clone(),
                known: bots.into_iter().map(|b| b.name).collect(),
            })
    }

    /// The bot's stream, as the log has it.
    pub(crate) async fn bot_state(&self, bot: BotId) -> Result<BotStream, EngineError> {
        self.read(move |r| r.load(bot)).await
    }
}
