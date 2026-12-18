//! Handing a bot work and ending it: what a client's `submit_task` and
//! `cancel_task` do.
//!
//! A task lives on its bot's stream. Filing one commits `TaskSubmitted`
//! with the effect that puts it in the standing thread's inbox, so the work
//! is durable the moment the call returns, whether or not the bot's thread
//! is running. The thread's actor carries the effect out when it is woken,
//! at boot, or when it starts.

use std::path::PathBuf;

use botd_domain::{
    BotCommand, BotEngineCommand, BotId, BotName, BotStream, CommandId, Rejection, TaskId,
};
use botd_domain::{ProjectCommand, ProjectId, ProjectStream};
use botd_store::{MAX_PAGE, Outcome};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::actor::Msg;
use crate::effects::Effect;
use crate::tools::title_of;
use crate::{Engine, EngineError, effects, stream};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d74_736b_7300_0000_0000_0001);

/// Where a task's work happens, as a client names it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProjectRef {
    /// The title of a project the server knows. The oldest such project
    /// when several share it.
    Name(String),
    /// An absolute path to a folder on the server's machine. It names the
    /// project whose root it is, and opens one when there is none.
    Path(PathBuf),
}

/// A task a client hands a bot.
#[derive(Clone, Debug)]
pub struct TaskRequest {
    pub bot: BotName,
    /// The work, in the person's words.
    pub prompt: String,
    /// A line to show for the task. Defaults to the prompt's first line.
    pub title: Option<String>,
    pub project: Option<ProjectRef>,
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
    /// The bot's stream refused the task: the bot was removed, has no
    /// standing thread yet, or the prompt is empty.
    Rejected(Rejection),
    Engine(EngineError),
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
            Self::Rejected(rejection) => write!(f, "the bot refused the task: {rejection}"),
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
        request: TaskRequest,
    ) -> Result<Submitted, SubmitError> {
        if effects::is_derived(command) {
            return Err(EngineError::ReservedCommandId(command).into());
        }
        let bot = self.bot_named(&request.bot).await?;
        let project = match &request.project {
            Some(project) => Some(self.resolve_project(project).await?),
            None => None,
        };
        let task = TaskId::from_uuid(Uuid::new_v5(&NAMESPACE, command.as_uuid().as_bytes()));
        let title = request
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&request.prompt));
        let fact = BotEngineCommand::SubmitTask {
            task,
            title,
            brief: request.prompt,
            project,
        };
        match self.bot_fact(bot, command, fact).await? {
            Outcome::Accepted { .. } => {
                self.wake_pending().await;
                Ok(Submitted { task, bot })
            }
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected(rejection)),
        }
    }

    /// Applies a client's command to a bot. Like a thread's command, one
    /// seen before answers its first outcome, and a version 5 id is
    /// refused. A task that ends stops its workers.
    pub async fn bot_command(
        &self,
        bot: BotId,
        id: CommandId,
        command: BotCommand,
    ) -> Result<Outcome, EngineError> {
        if effects::is_derived(id) {
            return Err(EngineError::ReservedCommandId(id));
        }
        if self.shared.stopping() {
            return Err(EngineError::Unavailable);
        }
        let outcome = stream::dispatch::<BotStream>(&self.shared, bot, id, move |s| {
            let events = s.decide_client(&command)?;
            let owed = effects::bot_owed(s, &events);
            Ok((events, owed))
        })
        .await?;
        self.wake_pending().await;
        Ok(outcome)
    }

    /// The id of the bot of this name that is not removed.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the reader's lifetime"
    )]
    async fn bot_named(&self, name: &BotName) -> Result<BotId, SubmitError> {
        let bots = self
            .read(|r| r.bots())
            .await?
            .into_iter()
            .filter(|b| !b.removed)
            .collect::<Vec<_>>();
        bots.iter()
            .find(|b| b.name == name.as_str())
            .map(|b| b.id)
            .ok_or_else(|| SubmitError::NoSuchBot {
                name: name.clone(),
                known: bots.into_iter().map(|b| b.name).collect(),
            })
    }

    /// The project a client names, opening one for a path that has none.
    async fn resolve_project(&self, project: &ProjectRef) -> Result<ProjectId, SubmitError> {
        match project {
            ProjectRef::Name(name) => {
                let wanted = name.clone();
                let mut found = Vec::new();
                let mut after = None;
                loop {
                    let wanted = wanted.clone();
                    let page = self.read(move |r| r.projects(after, MAX_PAGE)).await?;
                    let Some(last) = page.last().map(|p| p.id) else {
                        break;
                    };
                    after = Some(last);
                    found.extend(page.into_iter().filter(|p| !p.removed && p.title == wanted));
                }
                found
                    .into_iter()
                    .min_by_key(|p| (p.created_at, p.id))
                    .map(|p| p.id)
                    .ok_or_else(|| {
                        SubmitError::ProjectNotFound(format!("no project is titled `{name}`"))
                    })
            }
            ProjectRef::Path(path) => self.project_at(path).await,
        }
    }

    /// The project whose root is `path`, made if there is none. The path
    /// must be an absolute path to a folder.
    async fn project_at(&self, path: &std::path::Path) -> Result<ProjectId, SubmitError> {
        let not_found =
            |why: &str| SubmitError::ProjectNotFound(format!("{}: {why}", path.display()));
        if !path.is_absolute() {
            return Err(not_found("the path is not absolute"));
        }
        let folder = {
            let path = path.to_owned();
            tokio::task::spawn_blocking(move || path.is_dir())
                .await
                .map_err(|e| EngineError::Ledger(std::io::Error::other(e)))?
        };
        if !folder {
            return Err(not_found("not a folder on the server's machine"));
        }
        let root = path.to_string_lossy().into_owned();
        let known = {
            let root = root.clone();
            let mut found = Vec::new();
            let mut after = None;
            loop {
                let page = self.read(move |r| r.projects(after, MAX_PAGE)).await?;
                let Some(last) = page.last().map(|p| p.id) else {
                    break;
                };
                after = Some(last);
                found.extend(page.into_iter().filter(|p| !p.removed && p.root == root));
            }
            found
                .into_iter()
                .min_by_key(|p| (p.created_at, p.id))
                .map(|p| p.id)
        };
        if let Some(id) = known {
            return Ok(id);
        }
        // The same folder always makes the same project, so two requests
        // that race to open it open one.
        let id = ProjectId::from_uuid(Uuid::new_v5(&NAMESPACE, root.as_bytes()));
        let title = path
            .file_name()
            .map_or_else(|| root.clone(), |n| n.to_string_lossy().into_owned());
        let create = ProjectCommand::Create {
            title,
            root: root.clone(),
        };
        let command = CommandId::from_uuid(Uuid::new_v5(
            &NAMESPACE,
            [b"create:".as_slice(), root.as_bytes()].concat().as_slice(),
        ));
        let outcome = stream::dispatch::<ProjectStream>(&self.shared, id, command, move |s| {
            Ok((s.decide(&create)?, Vec::new()))
        })
        .await?;
        match outcome {
            Outcome::Accepted { .. } => Ok(id),
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected(rejection)),
        }
    }

    /// Commits a fact on the bot's stream under `id`, with the effects it
    /// owes. A refusal is an answer, not an error.
    pub(crate) async fn bot_fact(
        &self,
        bot: BotId,
        id: CommandId,
        command: BotEngineCommand,
    ) -> Result<Outcome, EngineError> {
        stream::dispatch::<BotStream>(&self.shared, bot, id, move |s| {
            let events = s.decide(&command)?;
            let owed = effects::bot_owed(s, &events);
            Ok((events, owed))
        })
        .await
    }

    /// The bot's stream, as the log has it.
    pub(crate) async fn bot_state(&self, bot: BotId) -> Result<BotStream, EngineError> {
        self.read(move |r| r.load(bot)).await
    }

    /// Wakes the actor of every thread that owes an effect, so what a bot's
    /// stream just owed is carried out now and not when the thread next
    /// starts. Does not wait for it.
    pub(crate) async fn wake_pending(&self) {
        let mut threads = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let page = match self.read(move |r| r.pending_effects(after, MAX_PAGE)).await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(%error, "could not read the pending effects to wake their threads");
                    return;
                }
            };
            let Some(last) = page.last() else { break };
            after = Some(last.position);
            // Only what another stream owes: a thread wakes for its own.
            threads.extend(
                page.iter()
                    .filter_map(Effect::from_pending)
                    .filter(|e| e.kind.crosses_streams())
                    .map(|e| e.target),
            );
        }
        for thread in threads {
            let (done, _) = oneshot::channel();
            self.shared.send(thread, Msg::Resume { done });
        }
    }
}
