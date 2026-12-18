//! What an agent's tool calls do, and the tokens that say whose a call is.
//!
//! The server serves the agent tool endpoint and hands each call here, as
//! the thread whose token it carried. A tool acts as that thread and only
//! for its bot: the rules of who may start a worker, message a thread, file
//! a subtask or report a task are decided here, from the bot's stream and
//! the thread's own row, so the endpoint stays a transport. A refusal is a
//! sentence for the agent, which says what is wrong and what it can do.
//!
//! A token is made when a bot thread's provider session opens and stops
//! working when the session closes ([`Tokens::grant`]). It lives only in
//! memory, which is right: a restart closes every session.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use botd_domain::{
    BotEngineCommand, BotId, BotStream, EngineCommand, FirstTurn, InboxId, InboxSource, ItemId,
    PermissionMode, TaskId, TaskPhase, TaskReport, ThreadId, ThreadOrigin, ThreadSpec, TurnId,
    UserMessage,
};
use botd_store::{Outcome, ThreadView};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::actor::Msg;
use crate::{Engine, EngineError};

/// The longest a title made from a prompt is, in characters.
pub(crate) const TITLE_LIMIT: usize = 120;

/// The tokens of the sessions that are open, and whose each is.
#[derive(Default)]
pub(crate) struct Tokens {
    threads: Mutex<HashMap<String, ThreadId>>,
}

impl Tokens {
    /// Makes a token for `thread`, void when the grant is dropped. The token
    /// is 244 random bits, so it is not guessed, and it is looked up by its
    /// hash, so a request cannot learn it a byte at a time.
    pub(crate) fn grant(self: &Arc<Self>, thread: ThreadId) -> ToolGrant {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        self.threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token.clone(), thread);
        ToolGrant {
            tokens: Arc::clone(self),
            token,
        }
    }

    pub(crate) fn thread(&self, token: &str) -> Option<ThreadId> {
        self.threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(token)
            .copied()
    }
}

/// A token that works until it is dropped.
pub(crate) struct ToolGrant {
    tokens: Arc<Tokens>,
    token: String,
}

impl ToolGrant {
    pub(crate) fn token(&self) -> &str {
        &self.token
    }
}

impl Drop for ToolGrant {
    fn drop(&mut self) {
        self.tokens
            .threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.token);
    }
}

/// Why a tool did not do what it was asked.
#[derive(Debug)]
pub enum ToolError {
    /// The tool refused. The sentence tells the agent what is wrong and what
    /// it can do.
    Refused(String),
    /// The engine could not do it now.
    Unavailable(EngineError),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => f.write_str(why),
            Self::Unavailable(error) => write!(f, "botd could not do that now: {error}"),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<EngineError> for ToolError {
    fn from(error: EngineError) -> Self {
        Self::Unavailable(error)
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, ToolError> {
    Err(ToolError::Refused(why.into()))
}

/// What `start_worker` is asked.
#[derive(Clone, Debug)]
pub struct StartWorker {
    pub prompt: String,
    pub task: Option<TaskId>,
    pub title: Option<String>,
    pub permission_mode: Option<PermissionMode>,
}

/// The worker `start_worker` started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Started {
    pub thread: ThreadId,
    pub task: TaskId,
}

/// Who a thread is to its bot, which decides the tools it may call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Audience {
    /// The bot's standing thread: every tool.
    Bot,
    /// A worker thread: it starts workers for its own task and sends
    /// messages, and reports by its last message.
    Worker,
}

/// What a thread is to its bot.
enum Standing {
    /// The bot's current standing thread.
    Bot,
    /// A worker thread, started for this task.
    Worker(TaskId),
}

/// The thread a tool call acts as, and the bot it belongs to.
struct Caller {
    thread: ThreadId,
    view: ThreadView,
    state: BotStream,
    standing: Standing,
}

impl Caller {
    fn audience(&self) -> Audience {
        match self.standing {
            Standing::Bot => Audience::Bot,
            Standing::Worker(_) => Audience::Worker,
        }
    }

    fn bot_id(&self) -> BotId {
        self.state.id()
    }

    fn only_standing(&self, what: &str) -> Result<(), ToolError> {
        match self.standing {
            Standing::Bot => Ok(()),
            Standing::Worker(_) => refuse(format!(
                "Only the bot's own thread can {what}. A worker reports by its last message, \
                 which the bot reads."
            )),
        }
    }
}

/// A title for a thread or a task: the first line of `text`, cut short.
pub(crate) fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("");
    match line.char_indices().nth(TITLE_LIMIT) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line.to_owned(),
    }
}

impl Engine {
    /// Whose token this is, while the session it was made for is open.
    pub fn tool_thread(&self, token: &str) -> Option<ThreadId> {
        self.shared.tokens.thread(token)
    }

    /// Which tools the thread may call, or why it may call none.
    pub async fn tool_audience(&self, thread: ThreadId) -> Result<Audience, ToolError> {
        Ok(self.caller(thread).await?.audience())
    }

    /// Starts a worker thread as `caller`, for a task of its bot.
    pub async fn start_worker(
        &self,
        caller: ThreadId,
        call: StartWorker,
    ) -> Result<Started, ToolError> {
        let caller = self.caller(caller).await?;
        let task = match (&caller.standing, call.task) {
            (Standing::Worker(own), None) => *own,
            (Standing::Worker(own), Some(named)) if named == *own => named,
            (Standing::Worker(own), Some(_)) => {
                return refuse(format!(
                    "This worker serves task {own} and starts workers for it only. Leave `task` out."
                ));
            }
            (Standing::Bot, Some(named)) => named,
            (Standing::Bot, None) => {
                return refuse(format!(
                    "Name the task the worker serves, with `task`. {}",
                    open_tasks(&caller.state)
                ));
            }
        };
        let Some(found) = caller.state.bot().and_then(|b| b.task(task)) else {
            return refuse(format!(
                "Task {task} is not one of this bot's. {}",
                open_tasks(&caller.state)
            ));
        };
        if !found.phase().is_open() {
            return refuse(format!(
                "Task {task} is {}, so no worker starts for it.",
                found.phase()
            ));
        }
        if call.prompt.trim().is_empty() {
            return refuse("The prompt is empty. Say what the worker should do.");
        }
        let mode = call.permission_mode.unwrap_or(caller.view.permission_mode);
        if mode > caller.view.permission_mode {
            return refuse(format!(
                "This thread runs in {} mode and cannot start a worker in the wider {} mode.",
                mode_name(caller.view.permission_mode),
                mode_name(mode),
            ));
        }
        let thread = ThreadId::from_uuid(Uuid::now_v7());
        let spec = ThreadSpec {
            project: found.project().unwrap_or(caller.view.project),
            title: call
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| title_of(&call.prompt)),
            provider: caller.view.provider.clone(),
            model: caller.view.model.clone(),
            permission_mode: mode,
            tools: caller.view.tools.clone(),
            origin: ThreadOrigin::Session,
        };
        let first = FirstTurn {
            turn: TurnId::from_uuid(Uuid::now_v7()),
            item: ItemId::from_uuid(Uuid::now_v7()),
            message: UserMessage {
                text: call.prompt,
                attachments: Vec::new(),
            },
        };
        self.bot_tool_fact(
            caller.bot_id(),
            BotEngineCommand::StartWorker {
                task,
                thread,
                parent: caller.thread,
                spec,
                first,
            },
        )
        .await?;
        self.wake_pending().await;
        Ok(Started { thread, task })
    }

    /// Sends `text` to a thread of the caller's bot: its standing thread, or
    /// a worker of one of its open tasks.
    pub async fn message_thread(
        &self,
        caller: ThreadId,
        thread: ThreadId,
        text: String,
    ) -> Result<(), ToolError> {
        let caller = self.caller(caller).await?;
        if thread == caller.thread {
            return refuse("A thread cannot message itself.");
        }
        let reachable = caller.state.bot().is_some_and(|bot| {
            bot.standing().is_some_and(|s| s.thread == thread)
                || bot
                    .open_tasks()
                    .any(|t| t.workers().iter().any(|w| w.thread == thread))
        });
        if !reachable {
            return refuse(format!(
                "Thread {thread} is not the bot's own thread or a worker of one of its open tasks."
            ));
        }
        if text.trim().is_empty() {
            return refuse("The message is empty.");
        }
        let (reply, rx) = oneshot::channel();
        self.shared.send(
            thread,
            Msg::Engine {
                id: botd_domain::CommandId::from_uuid(Uuid::now_v7()),
                command: EngineCommand::QueueInbox {
                    item: InboxId::from_uuid(Uuid::now_v7()),
                    source: InboxSource::Message {
                        from: caller.thread,
                    },
                    text,
                },
                reply,
            },
        );
        match rx.await.map_err(|_| EngineError::Unavailable)?? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => {
                refuse(format!("Thread {thread} refused it: {rejection}."))
            }
        }
    }

    /// Files `brief` as a part of `parent`, a task of the caller's bot.
    pub async fn create_subtask(
        &self,
        caller: ThreadId,
        parent: TaskId,
        title: String,
        brief: String,
    ) -> Result<TaskId, ToolError> {
        let caller = self.caller(caller).await?;
        caller.only_standing("file a subtask")?;
        if title.trim().is_empty() {
            return refuse("The title is empty. Give the subtask a line to show.");
        }
        let task = TaskId::from_uuid(Uuid::now_v7());
        self.bot_tool_fact(
            caller.bot_id(),
            BotEngineCommand::CreateSubtask {
                task,
                parent,
                title,
                brief,
            },
        )
        .await?;
        Ok(task)
    }

    /// Reports on a task of the caller's bot, and answers with the phase it
    /// is in afterwards.
    pub async fn report_task(
        &self,
        caller: ThreadId,
        task: TaskId,
        report: TaskReport,
    ) -> Result<TaskPhase, ToolError> {
        let caller = self.caller(caller).await?;
        caller.only_standing("report on a task")?;
        let bot = caller.bot_id();
        self.bot_tool_fact(bot, BotEngineCommand::ReportTask { task, report })
            .await?;
        // A task that ended stops its workers.
        self.wake_pending().await;
        let state = self.bot_state(bot).await?;
        state
            .bot()
            .and_then(|b| b.task(task))
            .map(botd_domain::Task::phase)
            .ok_or_else(|| ToolError::Refused(format!("Task {task} is not one of this bot's.")))
    }

    /// The thread's row and its bot's stream, and what the thread is to the
    /// bot. A thread that is no longer the bot's current one, such as a
    /// standing thread a new provider replaced, is refused.
    async fn caller(&self, thread: ThreadId) -> Result<Caller, ToolError> {
        let found = self
            .shared
            .store
            .run(move |s| {
                s.read(|r| {
                    let Some(view) = r.thread(thread)? else {
                        return Ok(None);
                    };
                    let Some(bot) = view.bot else {
                        return Ok(None);
                    };
                    let state: BotStream = r.load(bot)?;
                    Ok(Some((view, state)))
                })
            })
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let Some((view, state)) = found else {
            return refuse("This thread belongs to no bot, so it has no tasks to act on.");
        };
        let standing = match state.bot() {
            Some(bot) if bot.standing().is_some_and(|s| s.thread == thread) => Standing::Bot,
            Some(bot) => match bot.worker(thread) {
                Some((task, _)) => Standing::Worker(task.id()),
                None => {
                    return refuse("This thread is no longer one of the bot's current threads.");
                }
            },
            None => return refuse("This bot no longer exists."),
        };
        Ok(Caller {
            thread,
            view,
            state,
            standing,
        })
    }

    /// Records a fact on the bot's stream for a tool, and says why when the
    /// stream refuses it.
    async fn bot_tool_fact(&self, bot: BotId, command: BotEngineCommand) -> Result<(), ToolError> {
        match self.bot_fact(bot, crate::bots::fresh_id(), command).await? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => refuse(format!("{rejection}.")),
        }
    }
}

/// A sentence that lists the bot's open tasks, for a refusal that names a
/// task that is not one.
fn open_tasks(state: &BotStream) -> String {
    let Some(bot) = state.bot() else {
        return String::new();
    };
    let open: Vec<String> = bot
        .open_tasks()
        .map(|t| format!("{} ({})", t.id(), t.title()))
        .collect();
    if open.is_empty() {
        "The bot has no open tasks.".to_owned()
    } else {
        format!("Its open tasks are: {}.", open.join(", "))
    }
}

const fn mode_name(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::ApprovalRequired => "approval_required",
        PermissionMode::AutoAcceptEdits => "auto_accept_edits",
        PermissionMode::Auto => "auto",
        PermissionMode::FullAccess => "full_access",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_first_line_cut_short() {
        assert_eq!(
            title_of("Fix the build\n\nIt fails on main."),
            "Fix the build"
        );
        assert_eq!(title_of("\n  \n  Second  \n"), "Second");
        assert_eq!(title_of(""), "");
        let long = "x".repeat(300);
        let title = title_of(&long);
        assert_eq!(title.chars().count(), TITLE_LIMIT + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn a_token_works_until_its_grant_is_dropped() {
        let tokens = Arc::new(Tokens::default());
        let thread = ThreadId::from_uuid(Uuid::now_v7());
        let grant = tokens.grant(thread);
        let other = tokens.grant(ThreadId::from_uuid(Uuid::now_v7()));
        assert_ne!(grant.token(), other.token());
        assert_eq!(tokens.thread(grant.token()), Some(thread));
        let token = grant.token().to_owned();
        drop(grant);
        assert_eq!(tokens.thread(&token), None);
        assert!(tokens.thread("nope").is_none());
    }
}
