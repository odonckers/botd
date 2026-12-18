//! What an agent's tool calls do, and the tokens that say whose a call is.
//!
//! The server serves the agent tool endpoint and hands each call here, as
//! the thread whose token it carried. A tool acts as that thread and only
//! for its bot: which tools a thread may call, and the rules of who may
//! start a worker, message a thread, file a subtask or report a task, are
//! decided here, from the bot's stream and the thread's own row, so the
//! endpoint stays a transport. A refusal is a sentence for the agent, which
//! says what is wrong and what it can do.
//!
//! A token is made when a bot thread's provider session opens and stops
//! working when the session closes ([`Tokens::grant`]). It lives only in
//! memory, which is right: a restart closes every session.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use botd_config::value::AskStep;
use botd_domain::{
    BotEngineCommand, BotId, BotStream, CommandId, DecisionId, EngineCommand, FirstTurn,
    InboxSource, ItemId, PermissionMode, Rejection, ReportKind, TaskId, TaskReport, TextField,
    ThreadId, ThreadOrigin, ThreadSpec, ThreadStream, TurnId, UserMessage, title_of,
};
use botd_store::{Outcome, ThreadView};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::actor::Msg;
use crate::bots::BotDecl;
use crate::steps::Whose;
use crate::{Engine, EngineError, bots, effects, stream};

mod create;
mod decisions;
mod gate;
mod reach;

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d74_6f6c_7300_0000_0000_0001);

/// A tool of the agent tool endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentTool {
    StartWorker,
    MessageThread,
    CreateSubtask,
    ReportTask,
    RaiseDecision,
    WithdrawDecision,
    FileCapture,
    ListBots,
    MessageBot,
    HandOffTask,
    Escalate,
    CreateBot,
}

impl AgentTool {
    /// Every tool, in the order the endpoint lists them.
    pub const ALL: [Self; 12] = [
        Self::StartWorker,
        Self::MessageThread,
        Self::RaiseDecision,
        Self::WithdrawDecision,
        Self::CreateSubtask,
        Self::ReportTask,
        Self::FileCapture,
        Self::ListBots,
        Self::MessageBot,
        Self::HandOffTask,
        Self::Escalate,
        Self::CreateBot,
    ];

    /// Whether the tool reaches another bot, which only a bot's own thread
    /// may do.
    pub const fn reaches_bots(self) -> bool {
        matches!(
            self,
            Self::ListBots
                | Self::MessageBot
                | Self::HandOffTask
                | Self::Escalate
                | Self::CreateBot
        )
    }

    /// The step of a bot's `ask_before` that holds the tool for approval.
    const fn step(self) -> Option<AskStep> {
        match self {
            Self::StartWorker => Some(AskStep::StartWorker),
            Self::MessageBot => Some(AskStep::MessageBot),
            Self::HandOffTask => Some(AskStep::HandOffTask),
            Self::CreateBot => Some(AskStep::CreateBot),
            _ => None,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::StartWorker => "start_worker",
            Self::MessageThread => "message_thread",
            Self::CreateSubtask => "create_subtask",
            Self::ReportTask => "report_task",
            Self::RaiseDecision => "raise_decision",
            Self::WithdrawDecision => "withdraw_decision",
            Self::FileCapture => "file_capture",
            Self::ListBots => "list_bots",
            Self::MessageBot => "message_bot",
            Self::HandOffTask => "hand_off_task",
            Self::Escalate => "escalate",
            Self::CreateBot => "create_bot",
        }
    }

    /// What an agent reads about the tool.
    pub const fn description(self) -> &'static str {
        match self {
            Self::StartWorker => {
                "Start a worker thread for a task and give it a prompt. The worker reads the \
                 prompt and nothing else of this conversation, so write the whole assignment. \
                 When its turn ends you are told what it said last; do not poll for it."
            }
            Self::MessageThread => {
                "Send a message to another thread of this bot. The bot's own thread may message \
                 a worker of one of its open tasks; a worker may message the thread that started \
                 it and the bot's own thread. It is read as the thread's next message, after its \
                 current turn, and says who sent it."
            }
            Self::CreateSubtask => {
                "File a part of a task as a task of its own. The parent is done only when every \
                 subtask is."
            }
            Self::ReportTask => {
                "Report a task's progress or end: `status` for a line of progress, `done` when \
                 the work is complete and `failed` when it cannot be. Done refuses while a \
                 subtask is open."
            }
            Self::RaiseDecision => {
                "Ask the person to decide something, and go on: the call returns at once. The \
                 person reads the question and the options, not this conversation. The answer \
                 arrives later as a message of its own, whether or not your turn is still running."
            }
            Self::WithdrawDecision => {
                "Take back a decision you raised and no longer need answered."
            }
            Self::FileCapture => {
                "File a thought the person handed you, once: as a `note` on an open task, as a \
                 `subtask` of one, or as a `task` of its own. Do not leave a thought unfiled."
            }
            Self::ListBots => {
                "List the bots you may reach: their names, what they do, and what you may do \
                 with each: message it, hand it a task, escalate to it or oversee it."
            }
            Self::MessageBot => {
                "Send a message to another bot. It reads it in its own thread, framed with who \
                 sent it. You may message the bots your access names, answer a bot that messaged \
                 you with `reply_to`, and reach your manager or a bot you oversee about a task \
                 you share."
            }
            Self::HandOffTask => {
                "Hand a task to another bot, which coordinates it from here. You are told how it \
                 ends, and a task of yours that you name with `task` is not done until it does."
            }
            Self::Escalate => {
                "Take a question, a blocker or a result to the bot you report to. A bot that \
                 reports to the person raises a decision for them instead."
            }
            Self::CreateBot => {
                "Write a new bot's file. It reports to you or to a bot below you, and never has \
                 more access than you. It never replaces a bot that exists."
            }
        }
    }

    /// The names of the tool's arguments, as a sentence part that marks the
    /// ones it needs.
    fn arguments_line(self) -> String {
        let schema = self.input_schema();
        let required: Vec<&str> = schema["required"]
            .as_array()
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let names = schema["properties"].as_object().map(|p| p.keys());
        names
            .into_iter()
            .flatten()
            .map(|name| {
                if required.contains(&name.as_str()) {
                    format!("`{name}` (required)")
                } else {
                    format!("`{name}`")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The JSON Schema of the tool's arguments, which the struct that reads
    /// them says.
    pub fn input_schema(self) -> Value {
        match self {
            Self::StartWorker => schema_of::<StartWorker>(),
            Self::MessageThread => schema_of::<MessageThread>(),
            Self::CreateSubtask => schema_of::<CreateSubtask>(),
            Self::ReportTask => schema_of::<ReportTask>(),
            Self::RaiseDecision => schema_of::<decisions::RaiseDecision>(),
            Self::WithdrawDecision => schema_of::<decisions::WithdrawDecision>(),
            Self::FileCapture => schema_of::<decisions::FileCapture>(),
            Self::ListBots => schema_of::<reach::ListBots>(),
            Self::MessageBot => schema_of::<reach::MessageBot>(),
            Self::HandOffTask => schema_of::<reach::HandOffTask>(),
            Self::Escalate => schema_of::<reach::Escalate>(),
            Self::CreateBot => schema_of::<create::CreateBot>(),
        }
    }
}

fn schema_of<T: JsonSchema>() -> Value {
    let schema = SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>();
    let mut schema = schema.to_value();
    if let Value::Object(map) = &mut schema {
        map.remove("$schema");
        map.remove("title");
    }
    schema
}

/// Who a thread is to its bot, which decides the tools it may call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Audience {
    /// The bot's standing thread: every tool.
    Bot,
    /// A worker thread, started for this task: it starts workers for its own
    /// task, sends messages and asks the person for decisions about its task,
    /// and reports by its last message.
    Worker(TaskId),
}

impl Audience {
    pub const fn allows(self, tool: AgentTool) -> bool {
        match self {
            Self::Bot => true,
            Self::Worker(_) => {
                !(tool.reaches_bots()
                    || matches!(
                        tool,
                        AgentTool::CreateSubtask | AgentTool::ReportTask | AgentTool::FileCapture
                    ))
            }
        }
    }

    /// The tools a thread of this audience may call, in the order they are
    /// listed.
    pub fn tools(self) -> impl Iterator<Item = AgentTool> {
        AgentTool::ALL.into_iter().filter(move |t| self.allows(*t))
    }
}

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
    /// The engine could not do it now. What failed is in botd's log, not in
    /// what the agent reads.
    Unavailable,
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => f.write_str(why),
            Self::Unavailable => f.write_str("botd could not do that now. Try again in a moment."),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<EngineError> for ToolError {
    fn from(error: EngineError) -> Self {
        tracing::warn!(%error, "an agent's tool call could not be done");
        Self::Unavailable
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, ToolError> {
    Err(ToolError::Refused(why.into()))
}

/// What `start_worker` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
struct StartWorker {
    /// What the worker should do, as a whole assignment.
    prompt: String,
    /// The task the worker serves. Leave it out when you are a worker.
    task: Option<TaskId>,
    /// A line to show for the thread. Defaults to the prompt's first line.
    title: Option<String>,
    /// The worker's permission mode. It may not be wider than yours.
    permission_mode: Option<PermissionMode>,
}

/// What `message_thread` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
struct MessageThread {
    /// The thread to message.
    thread: ThreadId,
    /// The message.
    text: String,
}

/// What `create_subtask` is asked.
#[derive(Deserialize, JsonSchema)]
struct CreateSubtask {
    /// The open task this one is a part of.
    parent: TaskId,
    /// A line to show for the subtask.
    title: String,
    /// What the subtask is.
    brief: String,
}

/// What `report_task` is asked.
#[derive(Deserialize, JsonSchema)]
struct ReportTask {
    /// The task.
    task: TaskId,
    /// What kind of report this is.
    report: ReportKind,
    /// The status line, the summary of what was done, or the reason it failed.
    text: String,
}

/// The arguments of a call, read as the struct the tool takes. A call with
/// none is a call with an empty object.
fn read<T: DeserializeOwned>(tool: AgentTool, arguments: Option<Value>) -> Result<T, ToolError> {
    let arguments = match arguments {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(object @ Value::Object(_)) => object,
        Some(_) => return refuse("The arguments must be an object."),
    };
    serde_json::from_value(arguments).map_err(|error| {
        ToolError::Refused(format!(
            "The arguments of `{}` are not valid: {error}. It takes {}.",
            tool.name(),
            tool.arguments_line()
        ))
    })
}

/// The thread a tool call acts as, and the bot it belongs to.
struct Caller {
    thread: ThreadId,
    view: ThreadView,
    state: BotStream,
    audience: Audience,
    /// The bot's file, as it is now.
    decl: BotDecl,
    /// The thread's own stream, which holds its inbox.
    stream: ThreadStream,
    /// How many bot-to-bot steps led to the turn the call is made in.
    hops: u32,
    /// The approval this call carries out, when the person gave it.
    released: Option<DecisionId>,
}

impl Caller {
    fn bot_id(&self) -> BotId {
        self.state.id()
    }

    /// The steps of this caller's thread, as the log names them.
    fn whose(&self) -> Whose {
        self.stream.thread().map_or_else(
            || Whose::of_thread(self.thread),
            |t| Whose::new(self.thread, t.role()),
        )
    }
}

impl Engine {
    /// Whose token this is, while the session it was made for is open.
    pub fn tool_thread(&self, token: &str) -> Option<ThreadId> {
        self.shared.tokens.thread(token)
    }

    /// Which tools the thread may call, or why it may call none.
    pub async fn tool_audience(&self, thread: ThreadId) -> Result<Audience, ToolError> {
        Ok(self.caller(thread).await?.audience)
    }

    /// Calls `tool` as `thread`, with the arguments the agent sent, and
    /// answers what the agent reads when it worked. The thread's audience is
    /// checked here, once, whichever the tool.
    pub async fn call_tool(
        &self,
        thread: ThreadId,
        tool: AgentTool,
        arguments: Option<Value>,
    ) -> Result<Value, ToolError> {
        let caller = self.caller(thread).await?;
        if !caller.audience.allows(tool) {
            return refuse(format!(
                "Only the bot's own thread can call `{}`. A worker reports by its last message, \
                 which the bot reads.",
                tool.name()
            ));
        }
        self.run_tool(&caller, tool, arguments).await
    }

    /// Does what `tool` is asked, once its audience is checked.
    async fn run_tool(
        &self,
        caller: &Caller,
        tool: AgentTool,
        arguments: Option<Value>,
    ) -> Result<Value, ToolError> {
        match tool {
            AgentTool::ListBots => Ok(self.list_bots(caller, read(tool, arguments)?)),
            AgentTool::MessageBot => self.message_bot(caller, read(tool, arguments)?).await,
            AgentTool::HandOffTask => self.hand_off_task(caller, read(tool, arguments)?).await,
            AgentTool::Escalate => self.escalate(caller, read(tool, arguments)?).await,
            AgentTool::CreateBot => self.create_bot(caller, read(tool, arguments)?).await,
            AgentTool::StartWorker => self.start_worker(caller, read(tool, arguments)?).await,
            AgentTool::MessageThread => self.message_thread(caller, read(tool, arguments)?).await,
            AgentTool::CreateSubtask => self.create_subtask(caller, read(tool, arguments)?).await,
            AgentTool::ReportTask => self.report_task(caller, read(tool, arguments)?).await,
            AgentTool::RaiseDecision => self.raise_decision(caller, read(tool, arguments)?).await,
            AgentTool::WithdrawDecision => {
                self.withdraw_decision(caller, read(tool, arguments)?).await
            }
            AgentTool::FileCapture => self.file_capture(caller, read(tool, arguments)?).await,
        }
    }

    /// Starts a worker thread as `caller`, for a task of its bot.
    async fn start_worker(&self, caller: &Caller, call: StartWorker) -> Result<Value, ToolError> {
        let task = match (caller.audience, call.task) {
            (Audience::Worker(own), None) => own,
            (Audience::Worker(own), Some(named)) if named == own => named,
            (Audience::Worker(own), Some(_)) => {
                return refuse(format!(
                    "This worker serves task {own} and starts workers for it only. Leave `task` out."
                ));
            }
            (Audience::Bot, Some(named)) => named,
            (Audience::Bot, None) => {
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
                "This thread runs in {} mode and cannot start a worker in the wider {mode} mode.",
                caller.view.permission_mode,
            ));
        }
        let asked = format!(
            "Start a worker thread for task {task} ({}):\n\n{}",
            found.title(),
            call.prompt
        );
        if let Some(waiting) = self
            .gated(caller, AgentTool::StartWorker, &call, Some(task), asked)
            .await?
        {
            return Ok(waiting);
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
        let fact = BotEngineCommand::StartWorker {
            task,
            thread,
            parent: caller.thread,
            spec,
            first,
            hops: caller.hops,
        };
        self.tool_fact(caller, fact).await?;
        Ok(json!({"thread": thread, "task": task}))
    }

    /// Sends a message from `caller` to a thread of its bot it may reach:
    /// the bot's own thread may message the workers of its open tasks, and
    /// a worker the thread that started it and the bot's own thread. The
    /// thread reads it framed, so it says who sent it and is not taken for a
    /// person's words.
    async fn message_thread(
        &self,
        caller: &Caller,
        call: MessageThread,
    ) -> Result<Value, ToolError> {
        let MessageThread { thread, text } = call;
        if thread == caller.thread {
            return refuse("A thread cannot message itself.");
        }
        let Some(bot) = caller.state.bot() else {
            return refuse("This bot no longer exists.");
        };
        let standing = bot.standing().map(|s| s.thread);
        let reachable = match caller.audience {
            Audience::Bot => bot
                .open_tasks()
                .any(|t| t.workers().iter().any(|w| w.thread == thread)),
            Audience::Worker(_) => {
                standing == Some(thread)
                    || bot
                        .worker(caller.thread)
                        .is_some_and(|(_, w)| w.parent == thread)
            }
        };
        if !reachable {
            return refuse(match caller.audience {
                Audience::Bot => {
                    format!("Thread {thread} is not a worker of one of this bot's open tasks.")
                }
                Audience::Worker(_) => format!(
                    "A worker may message only the thread that started it and the bot's own \
                     thread, and {thread} is neither."
                ),
            });
        }
        // The framed text is what the thread's stream checks, so the words
        // are checked here: they are the person's or the agent's to shorten.
        if let Err(rejection) = TextField::Message.require(&text) {
            return refuse(format!("The {rejection}."));
        }
        let from = caller.thread;
        let framed = match caller.audience {
            Audience::Bot => format!("Message from the bot's standing thread {from}:\n\n{text}"),
            Audience::Worker(task) => {
                format!("Message from worker thread {from} (task {task}):\n\n{text}")
            }
        };
        // The same words from the same thread in the same turn are one
        // message, however often the call is sent again.
        let source = call_source(caller, &[text.as_bytes()]);
        let command = EngineCommand::QueueInbox {
            item: effects::inbox_id(thread, "message", source),
            source: InboxSource::Message {
                from,
                hops: caller.hops,
            },
            text: framed,
        };
        let id = effects::derived("message", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(json!({"queued": true}))
    }

    /// Files `brief` as a part of `parent`, a task of the caller's bot.
    async fn create_subtask(
        &self,
        caller: &Caller,
        call: CreateSubtask,
    ) -> Result<Value, ToolError> {
        if call.title.trim().is_empty() {
            return refuse("The title is empty. Give the subtask a line to show.");
        }
        let task = TaskId::from_uuid(Uuid::now_v7());
        let fact = BotEngineCommand::CreateSubtask {
            task,
            parent: call.parent,
            title: call.title,
            brief: call.brief,
        };
        self.tool_fact(caller, fact).await?;
        Ok(json!({"task": task}))
    }

    /// Reports on a task of the caller's bot, and answers with the phase it
    /// is in afterwards.
    async fn report_task(&self, caller: &Caller, call: ReportTask) -> Result<Value, ToolError> {
        let task = call.task;
        let report = TaskReport::of(call.report, call.text);
        self.tool_fact(caller, BotEngineCommand::ReportTask { task, report })
            .await?;
        let state = self.bot_state(caller.bot_id()).await?;
        match state.bot().and_then(|b| b.task(task)) {
            Some(found) => Ok(json!({"phase": found.phase()})),
            None => refuse(format!("Task {task} is not one of this bot's.")),
        }
    }

    /// The thread's row and its bot's stream, and what the thread is to the
    /// bot. A thread that is no longer the bot's current one, such as a
    /// standing thread a new provider replaced, is refused, and so is a
    /// worker whose task has ended: it has stopped.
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
                    let stream: ThreadStream = r.load(thread)?;
                    Ok(Some((view, state, stream)))
                })
            })
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let Some((view, state, stream)) = found else {
            return refuse("This thread belongs to no bot, so it has no tasks to act on.");
        };
        let audience = match state.bot() {
            Some(bot) if bot.standing().is_some_and(|s| s.thread == thread) => Audience::Bot,
            Some(bot) => match bot.worker(thread) {
                Some((task, _)) if task.phase().is_open() => Audience::Worker(task.id()),
                Some((task, _)) => {
                    return refuse(format!(
                        "Task {} is {}, so this worker has stopped.",
                        task.id(),
                        task.phase()
                    ));
                }
                None => {
                    return refuse("This thread is no longer one of the bot's current threads.");
                }
            },
            None => return refuse("This bot no longer exists."),
        };
        let Some(decl) = self.shared.bots.decl(state.id()) else {
            return refuse("This bot's file is gone, so it cannot act.");
        };
        let hops = turn_hops(&view, &state, &stream, thread);
        Ok(Caller {
            thread,
            view,
            state,
            audience,
            decl,
            stream,
            hops,
            released: None,
        })
    }

    /// Records a fact on the bot's stream for a tool, and says why when the
    /// stream refuses it.
    async fn tool_fact(&self, caller: &Caller, command: BotEngineCommand) -> Result<(), ToolError> {
        let outcome = stream::bot_fact(&self.shared, caller.bot_id(), bots::fresh_id(), move |s| {
            s.decide(&command)
        })
        .await?;
        match outcome {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(refusal(&rejection, &caller.state)),
        }
    }

    /// Commits a fact on `thread`'s stream, under `id`, and says why the
    /// stream refuses it. The thread's actor decides it, so it is durable
    /// when this returns.
    async fn thread_fact(
        &self,
        caller: &Caller,
        thread: ThreadId,
        id: CommandId,
        command: EngineCommand,
    ) -> Result<(), ToolError> {
        let (reply, rx) = oneshot::channel();
        self.shared.send(thread, Msg::Engine { id, command, reply });
        match rx.await.map_err(|_| EngineError::Unavailable)?? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(refusal(&rejection, &caller.state)),
        }
    }
}

/// The tool's refusal for what a stream refused. One about a task goes on to
/// list the tasks the bot may name.
fn refusal(rejection: &Rejection, state: &BotStream) -> ToolError {
    match rejection {
        Rejection::NoSuchTask { .. } | Rejection::TaskNotOpen { .. } => {
            ToolError::Refused(format!(
                "{rejection}, so it is not one of this bot's open tasks. {}",
                open_tasks(state)
            ))
        }
        _ => ToolError::Refused(format!("{rejection}.")),
    }
}

/// An id for what the same call from the same thread in the same turn is.
/// The turn is part of it, so the same words asked in another turn are
/// another call. Each part comes with its length, so parts cannot run
/// together into the same call as other parts.
fn call_source(caller: &Caller, parts: &[&[u8]]) -> Uuid {
    // A step the person approved is one call, whatever turn it is carried out in.
    if let Some(decision) = caller.released {
        return Uuid::new_v5(&NAMESPACE, decision.as_uuid().as_bytes());
    }
    let turn = caller
        .view
        .active_turn
        .map_or(Uuid::nil(), |(t, _)| t.as_uuid());
    let mut name = caller.thread.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(turn.as_bytes());
    for part in parts {
        name.extend_from_slice(&(part.len() as u64).to_le_bytes());
        name.extend_from_slice(part);
    }
    Uuid::new_v5(&NAMESPACE, &name)
}

/// How many bot-to-bot steps led to the turn `thread` has in flight: what
/// the inbox item the turn reads says, or, for a worker's first turn, what
/// the turn that started the worker said. A turn the person started follows
/// none.
fn turn_hops(view: &ThreadView, state: &BotStream, stream: &ThreadStream, thread: ThreadId) -> u32 {
    let carried = view
        .active_turn
        .and_then(|(turn, _)| stream.thread()?.carried_source(turn));
    let bot = state.bot();
    match carried {
        Some(
            InboxSource::Message { hops, .. }
            | InboxSource::BotMessage { hops, .. }
            | InboxSource::Escalation { hops, .. }
            | InboxSource::HandedOff { hops, .. },
        ) => hops,
        Some(InboxSource::Task { task }) => bot
            .and_then(|b| b.task(task))
            .map_or(0, botd_domain::Task::hops),
        Some(InboxSource::WorkerResult { thread: worker, .. }) => bot
            .and_then(|b| b.worker(worker))
            .map_or(0, |(_, w)| w.hops),
        Some(InboxSource::Capture { .. } | InboxSource::Answer { .. } | InboxSource::Restart) => 0,
        None => bot
            .and_then(|b| b.worker(thread))
            .map_or(0, |(_, w)| w.hops),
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_worker_is_offered_only_the_tools_it_may_call() {
        let worker = Audience::Worker(TaskId::from_uuid(Uuid::now_v7()));
        assert_eq!(
            worker.tools().collect::<Vec<_>>(),
            [
                AgentTool::StartWorker,
                AgentTool::MessageThread,
                AgentTool::RaiseDecision,
                AgentTool::WithdrawDecision
            ]
        );
        assert_eq!(Audience::Bot.tools().collect::<Vec<_>>(), AgentTool::ALL);
        for tool in AgentTool::ALL {
            assert_eq!(AgentTool::named(tool.name()), Some(tool));
        }
        assert_eq!(AgentTool::named("rm"), None);
    }

    #[test]
    fn a_tools_arguments_are_described_by_the_struct_that_reads_them() {
        let required = |tool: AgentTool| {
            let schema = tool.input_schema();
            assert_eq!(schema["type"], "object", "{tool:?}");
            assert!(schema.get("$schema").is_none(), "{tool:?}");
            let mut required: Vec<String> = schema["required"]
                .as_array()
                .map(|r| {
                    r.iter()
                        .filter_map(|n| n.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            required.sort();
            let mut properties: Vec<String> = schema["properties"]
                .as_object()
                .map(|p| p.keys().cloned().collect())
                .unwrap_or_default();
            properties.sort();
            (required, properties)
        };
        assert_eq!(
            required(AgentTool::StartWorker),
            (
                vec!["prompt".to_owned()],
                vec![
                    "permission_mode".to_owned(),
                    "prompt".to_owned(),
                    "task".to_owned(),
                    "title".to_owned()
                ]
            )
        );
        assert_eq!(
            required(AgentTool::ReportTask).0,
            ["report", "task", "text"]
        );
        assert_eq!(required(AgentTool::MessageThread).0, ["text", "thread"]);
        assert_eq!(
            required(AgentTool::CreateSubtask).0,
            ["brief", "parent", "title"]
        );
        let report = AgentTool::ReportTask.input_schema();
        assert_eq!(
            report["properties"]["report"]["enum"],
            json!(["status", "done", "failed"])
        );
    }

    #[test]
    fn arguments_that_do_not_fit_say_which_tool_and_why() {
        let nothing = read::<MessageThread>(AgentTool::MessageThread, None);
        let Err(ToolError::Refused(why)) = nothing else {
            panic!("no arguments for a tool that needs some");
        };
        assert!(
            why.contains("message_thread") && why.contains("thread"),
            "{why}"
        );
        let Err(ToolError::Refused(why)) =
            read::<MessageThread>(AgentTool::MessageThread, Some(json!("text")))
        else {
            panic!("arguments that are not an object");
        };
        assert_eq!(why, "The arguments must be an object.");
        let args = read::<StartWorker>(
            AgentTool::StartWorker,
            Some(json!({"prompt": "go", "unknown": 1, "title": null})),
        );
        assert!(args.is_ok_and(|a| a.prompt == "go" && a.title.is_none()));
    }

    #[test]
    fn what_failed_is_not_what_the_agent_reads() {
        let error = ToolError::from(EngineError::Refused("/home/user/secret/path".to_owned()));
        assert!(!error.to_string().contains("secret"));
    }
}
