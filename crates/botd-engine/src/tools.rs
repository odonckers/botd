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
//! A token is made when a bot thread's harness session opens and stops
//! working when the session closes ([`Tokens::grant`]). It lives only in
//! memory, which is right: a restart closes every session.
//!
//! The tools that reach another bot go through one executor, in
//! [`step`]: they are checked, held for the person when the bot's file says
//! so, counted as a step between bots, and then done.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use botd_config::value::AskStep;
use botd_domain::{GatedTool, TaskId, ThreadId};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{Engine, EngineError};

mod caller;
mod configure;
mod create;
mod decisions;
mod gate;
mod plan;
mod reach;
mod session;
mod step;
mod typed;
mod worker;

#[cfg(test)]
mod tests;

pub(crate) use caller::Caller;
use caller::open_tasks;
pub(crate) use worker::{Proposal, owner_gate, worker_approval};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d74_6f6c_7300_0000_0000_0001);

/// A tool of the agent tool endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentTool {
    StartWorker,
    MessageThread,
    CreateSubtask,
    OrderTask,
    ReportTask,
    RaiseDecision,
    WithdrawDecision,
    FileCapture,
    ListBots,
    MessageBot,
    HandOffTask,
    Escalate,
    CreateBot,
    /// A change to a setting, a bot's file or a soul. It is reached through
    /// `botd`, which the server answers as the bot, and is not on the endpoint.
    Configure,
    /// Opening a plain session. It is reached through `botd`, which the
    /// server answers as the bot, and is not on the endpoint.
    StartSession,
    /// Listing the plain sessions. It is reached through `botd`, as
    /// [`AgentTool::StartSession`] is.
    ListSessions,
    /// Reading a plain session, through `botd`.
    ReadSession,
    /// Sending a message into a plain session, through `botd`.
    MessageSession,
    /// Stopping a plain session's work, through `botd`.
    StopSession,
}

/// How an agent reaches a tool.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reach {
    /// On the agent tool endpoint.
    Endpoint,
    /// By running `botd`, which the server answers as the agent's bot.
    Command,
}

/// What the endpoint and the engine each need to know about a tool, in one
/// place: whose it is, and what holds it for the person.
struct Facts {
    name: &'static str,
    reach: Reach,
    /// Only the bot's own thread may call it, not a worker.
    bot_only: bool,
    /// The step of a bot's `ask_before` that holds it for approval, and the
    /// tool the approval releases.
    held_as: Option<(AskStep, GatedTool)>,
}

impl AgentTool {
    /// Every tool, in the order the endpoint lists them.
    pub const ALL: [Self; 19] = [
        Self::StartWorker,
        Self::MessageThread,
        Self::RaiseDecision,
        Self::WithdrawDecision,
        Self::CreateSubtask,
        Self::OrderTask,
        Self::ReportTask,
        Self::FileCapture,
        Self::ListBots,
        Self::MessageBot,
        Self::HandOffTask,
        Self::Escalate,
        Self::CreateBot,
        Self::Configure,
        Self::StartSession,
        Self::ListSessions,
        Self::ReadSession,
        Self::MessageSession,
        Self::StopSession,
    ];

    const fn facts(self) -> Facts {
        const fn facts(
            name: &'static str,
            bot_only: bool,
            held_as: Option<(AskStep, GatedTool)>,
        ) -> Facts {
            Facts {
                name,
                reach: Reach::Endpoint,
                bot_only,
                held_as,
            }
        }
        /// A tool reached through `botd` and the wire protocol, which checks
        /// the same access, so the endpoint does not mirror it.
        const fn command(name: &'static str, held_as: Option<(AskStep, GatedTool)>) -> Facts {
            Facts {
                reach: Reach::Command,
                ..facts(name, true, held_as)
            }
        }
        match self {
            Self::StartWorker => facts(
                "start_worker",
                false,
                Some((AskStep::StartWorker, GatedTool::StartWorker)),
            ),
            Self::MessageThread => facts("message_thread", false, None),
            Self::CreateSubtask => facts("create_subtask", true, None),
            Self::OrderTask => facts("order_task", true, None),
            Self::ReportTask => facts("report_task", true, None),
            Self::RaiseDecision => facts("raise_decision", false, None),
            Self::WithdrawDecision => facts("withdraw_decision", false, None),
            Self::FileCapture => facts("file_capture", true, None),
            Self::ListBots => facts("list_bots", true, None),
            Self::MessageBot => facts(
                "message_bot",
                true,
                Some((AskStep::MessageBot, GatedTool::MessageBot)),
            ),
            Self::HandOffTask => facts(
                "hand_off_task",
                true,
                Some((AskStep::HandOffTask, GatedTool::HandOffTask)),
            ),
            // An escalation to a bot is a message to a bot, so the step that
            // holds messages holds it.
            Self::Escalate => facts(
                "escalate",
                true,
                Some((AskStep::MessageBot, GatedTool::Escalate)),
            ),
            Self::CreateBot => facts(
                "create_bot",
                true,
                Some((AskStep::CreateBot, GatedTool::CreateBot)),
            ),
            Self::Configure => command(
                botd_domain::CONFIGURE,
                Some((AskStep::Configure, GatedTool::Configure)),
            ),
            Self::StartSession => command(
                botd_domain::START_SESSION,
                Some((AskStep::StartSession, GatedTool::StartSession)),
            ),
            Self::ListSessions => command(botd_domain::LIST_SESSIONS, None),
            Self::ReadSession => command(
                botd_domain::READ_SESSION,
                Some((AskStep::ReadSession, GatedTool::ReadSession)),
            ),
            Self::MessageSession => command(
                botd_domain::MESSAGE_SESSION,
                Some((AskStep::MessageSession, GatedTool::MessageSession)),
            ),
            Self::StopSession => command(
                botd_domain::STOP_SESSION,
                Some((AskStep::StopSession, GatedTool::StopSession)),
            ),
        }
    }

    /// Whether the agent tool endpoint serves the tool.
    pub const fn on_endpoint(self) -> bool {
        matches!(self.facts().reach, Reach::Endpoint)
    }

    /// The tool an approval of `gated` releases, or `None` for a step a newer
    /// botd wrote that this one does not know.
    fn released(gated: GatedTool) -> Option<Self> {
        Some(match gated {
            GatedTool::StartWorker => Self::StartWorker,
            GatedTool::MessageBot => Self::MessageBot,
            GatedTool::HandOffTask => Self::HandOffTask,
            GatedTool::Escalate => Self::Escalate,
            GatedTool::CreateBot => Self::CreateBot,
            GatedTool::Configure => Self::Configure,
            GatedTool::StartSession => Self::StartSession,
            GatedTool::ReadSession => Self::ReadSession,
            GatedTool::MessageSession => Self::MessageSession,
            GatedTool::StopSession => Self::StopSession,
            GatedTool::Unknown => return None,
        })
    }

    /// The gates `steps` of an `ask_before` list hold, each once, in the
    /// order the steps name them. A step holds every tool it is the step of:
    /// `message_bot` holds an escalation too.
    pub(crate) fn gates(steps: &[AskStep]) -> Vec<GatedTool> {
        let mut gates = Vec::new();
        for step in steps {
            for tool in Self::ALL {
                if let Some((held, gate)) = tool.facts().held_as
                    && held == *step
                    && !gates.contains(&gate)
                {
                    gates.push(gate);
                }
            }
        }
        gates
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tool| tool.on_endpoint() && tool.name() == name)
    }

    /// The tool `botd` reaches under this name, which is on no endpoint.
    pub fn command(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tool| !tool.on_endpoint() && tool.name() == name)
    }

    pub const fn name(self) -> &'static str {
        self.facts().name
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
                 subtask is. Name in `after` the tasks it comes after, when it must wait for them."
            }
            Self::OrderTask => {
                "Make a task come after another of your tasks: `start_after` when it may not \
                 start until the other is done, `finish_after` when it may be worked on at once \
                 but reported done only after the other, as a pull request stacked on another \
                 one's branch. `remove` takes the link away. You are told when a task may start \
                 or finish; do not poll for it."
            }
            Self::ReportTask => {
                "Report a task's progress or end: `status` for a line of progress, `done` when \
                 the work is complete and `failed` when it cannot be. Done refuses while a \
                 subtask is open or the task waits on a task that is not done."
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
            Self::Configure => {
                "Change a setting, a key of a bot's file or a bot's soul, as far as your \
                 `configure` reaches. Run through `botd config` and `botd soul`, not on the endpoint."
            }
            Self::StartSession => {
                "Open a plain session on a project, as far as your `sessions` reaches. Run \
                 through `botd new`, not on the endpoint."
            }
            Self::ListSessions => {
                "List the plain sessions, as far as your `sessions` reaches. Run through \
                 `botd sessions`, not on the endpoint."
            }
            Self::ReadSession => {
                "Read the latest messages of a plain session, as far as your `sessions` reaches. \
                 Run through `botd session show`, not on the endpoint."
            }
            Self::MessageSession => {
                "Send a message into a plain session, as far as your `sessions` reaches. Run \
                 through `botd session send`, not on the endpoint."
            }
            Self::StopSession => {
                "Stop a plain session's work, as far as your `sessions` reaches. Run through \
                 `botd session stop`, not on the endpoint."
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
            Self::StartWorker => schema_of::<worker::StartWorker>(),
            Self::MessageThread => schema_of::<worker::MessageThread>(),
            Self::CreateSubtask => schema_of::<worker::CreateSubtask>(),
            Self::OrderTask => schema_of::<worker::OrderTask>(),
            Self::ReportTask => schema_of::<worker::ReportTask>(),
            Self::RaiseDecision => schema_of::<decisions::RaiseDecision>(),
            Self::WithdrawDecision => schema_of::<decisions::WithdrawDecision>(),
            Self::FileCapture => schema_of::<decisions::FileCapture>(),
            Self::ListBots | Self::ListSessions => schema_of::<reach::ListBots>(),
            Self::MessageBot => schema_of::<reach::MessageBot>(),
            Self::HandOffTask => schema_of::<reach::HandOffTask>(),
            Self::Escalate => schema_of::<reach::Escalate>(),
            Self::CreateBot => schema_of::<create::CreateBot>(),
            Self::Configure => schema_of::<botd_domain::ConfigChange>(),
            Self::StartSession => schema_of::<botd_domain::StartSession>(),
            Self::ReadSession => schema_of::<botd_domain::ReadSession>(),
            Self::MessageSession => schema_of::<botd_domain::MessageSession>(),
            Self::StopSession => schema_of::<botd_domain::StopSession>(),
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
            Self::Worker(_) => !tool.facts().bot_only,
        }
    }

    /// The tools a thread of this audience may call, in the order they are
    /// listed.
    pub fn tools(self) -> impl Iterator<Item = AgentTool> {
        AgentTool::ALL
            .into_iter()
            .filter(move |t| t.on_endpoint() && self.allows(*t))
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

/// Why a tool did not do what it was asked. Each sentence tells the agent
/// what is wrong and what it can do. The variant says what kind of refusal it
/// is, which the wire turns into one code for every command of `botd`.
#[derive(Debug)]
pub enum ToolError {
    /// The caller's access, or the kind of thread asking, does not allow it,
    /// or a limit stops it.
    Refused(String),
    /// What the call says is not valid: a text over its limit, arguments that
    /// do not fit the tool.
    Invalid(String),
    /// A change to a setting that is not valid, or that a file changed under.
    InvalidConfig(String),
    /// The project is not a folder on the server's machine.
    ProjectNotFound(String),
    /// The engine could not do it now. What failed is in botd's log, not in
    /// what the agent reads.
    Unavailable,
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why)
            | Self::Invalid(why)
            | Self::InvalidConfig(why)
            | Self::ProjectNotFound(why) => f.write_str(why),
            Self::Unavailable => f.write_str("botd could not do that now. Try again in a moment."),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<crate::configure::ConfigError> for ToolError {
    fn from(error: crate::configure::ConfigError) -> Self {
        use crate::configure::ConfigError;
        match error {
            ConfigError::Invalid(why) | ConfigError::Usage(why) | ConfigError::Stale(why) => {
                Self::InvalidConfig(why)
            }
            ConfigError::Forbidden(why) => Self::Refused(why),
            ConfigError::Unavailable => Self::Unavailable,
        }
    }
}

impl From<EngineError> for ToolError {
    fn from(error: EngineError) -> Self {
        tracing::warn!(%error, "an agent's tool call could not be done");
        Self::Unavailable
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, ToolError> {
    Err(ToolError::Refused(why.into()))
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

impl Engine {
    /// Whose token this is, while the session it was made for is open.
    pub fn tool_thread(&self, token: &str) -> Option<ThreadId> {
        self.shared.tokens.thread(token)
    }

    /// Which tools the thread may call, or why it may call none.
    pub async fn tool_audience(&self, thread: ThreadId) -> Result<Audience, ToolError> {
        Ok(self.seat(thread).await?.audience)
    }

    /// Calls `tool` as `thread`, with the arguments the agent sent, and
    /// answers what the agent reads when it worked. The thread's audience is
    /// checked here, once, whichever the tool, and the turn the call is made
    /// in is where its count of steps between bots comes from.
    pub async fn call_tool(
        &self,
        thread: ThreadId,
        tool: AgentTool,
        arguments: Option<Value>,
    ) -> Result<Value, ToolError> {
        let seat = self.seat(thread).await?;
        if !seat.audience.allows(tool) {
            return refuse(if tool.on_endpoint() {
                format!(
                    "Only the bot's own thread can call `{}`. A worker reports by its last \
                     message, which the bot reads.",
                    tool.name()
                )
            } else {
                format!(
                    "This command is the bot's own: a worker cannot run `{}`. Say in your last \
                     message what should happen, and your bot decides.",
                    tool.name()
                )
            });
        }
        let caller = seat.in_turn(self).await?;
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
            AgentTool::ListBots => {
                read::<reach::ListBots>(tool, arguments)?;
                Ok(Self::list_bots(caller))
            }
            AgentTool::MessageBot => self.message_bot(caller, read(tool, arguments)?).await,
            AgentTool::HandOffTask => self.hand_off_task(caller, read(tool, arguments)?).await,
            AgentTool::Escalate => self.escalate(caller, read(tool, arguments)?).await,
            AgentTool::CreateBot => self.create_bot(caller, read(tool, arguments)?).await,
            AgentTool::Configure => {
                let outcome = self.configure(caller, read(tool, arguments)?).await?;
                serde_json::to_value(outcome).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::StartSession => {
                let outcome = self.start_session(caller, read(tool, arguments)?).await?;
                serde_json::to_value(outcome).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::ListSessions => {
                read::<reach::ListBots>(tool, arguments)?;
                let list = self.list_sessions(caller).await?;
                serde_json::to_value(list).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::ReadSession => {
                let answer = self.read_session(caller, read(tool, arguments)?).await?;
                serde_json::to_value(answer).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::MessageSession => {
                let answer = self.message_session(caller, read(tool, arguments)?).await?;
                serde_json::to_value(answer).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::StopSession => {
                let answer = self.stop_session(caller, read(tool, arguments)?).await?;
                serde_json::to_value(answer).map_err(|_| ToolError::Unavailable)
            }
            AgentTool::StartWorker => self.start_worker(caller, read(tool, arguments)?).await,
            AgentTool::MessageThread => self.message_thread(caller, read(tool, arguments)?).await,
            AgentTool::CreateSubtask => self.create_subtask(caller, read(tool, arguments)?).await,
            AgentTool::OrderTask => self.order_task(caller, read(tool, arguments)?).await,
            AgentTool::ReportTask => self.report_task(caller, read(tool, arguments)?).await,
            AgentTool::RaiseDecision => self.raise_decision(caller, read(tool, arguments)?).await,
            AgentTool::WithdrawDecision => {
                self.withdraw_decision(caller, read(tool, arguments)?).await
            }
            AgentTool::FileCapture => self.file_capture(caller, read(tool, arguments)?).await,
        }
    }
}
