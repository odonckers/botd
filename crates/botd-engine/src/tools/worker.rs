//! The tools that work a bot's tasks: starting a worker, messaging another
//! thread of the bot, filing a subtask and reporting a task.

use botd_domain::{
    BotEngineCommand, EngineCommand, FirstTurn, InboxSource, ItemId, PermissionMode, ReportKind,
    TaskId, TaskReport, TextField, ThreadId, ThreadOrigin, ThreadSpec, TurnId, UserMessage,
    title_of,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::preset::Applied;
use super::{AgentTool, Audience, Caller, ToolError, open_tasks, refuse};
use crate::{Engine, effects};

/// What `start_worker` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct StartWorker {
    /// What the worker should do, as a whole assignment.
    pub(super) prompt: String,
    /// The task the worker serves. Leave it out when you are a worker.
    pub(super) task: Option<TaskId>,
    /// A line to show for the thread. Defaults to the prompt's first line.
    pub(super) title: Option<String>,
    /// The worker's permission mode. It may not be wider than yours.
    pub(super) permission_mode: Option<PermissionMode>,
    /// A preset to start the worker from, by name: its model, permission
    /// mode, kinds of tool and instructions, and the steps it holds for
    /// approval. It gives the worker no more than you have.
    pub(super) preset: Option<String>,
}

/// What `message_thread` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct MessageThread {
    /// The thread to message.
    pub(super) thread: ThreadId,
    /// The message.
    pub(super) text: String,
}

/// What `create_subtask` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct CreateSubtask {
    /// The open task this one is a part of.
    pub(super) parent: TaskId,
    /// A line to show for the subtask.
    pub(super) title: String,
    /// What the subtask is.
    pub(super) brief: String,
}

/// What `report_task` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct ReportTask {
    /// The task.
    pub(super) task: TaskId,
    /// What kind of report this is.
    pub(super) report: ReportKind,
    /// The status line, the summary of what was done, or the reason it failed.
    pub(super) text: String,
}

impl Engine {
    /// Starts a worker thread as `caller`, for a task of its bot.
    pub(super) async fn start_worker(
        &self,
        caller: &Caller,
        call: StartWorker,
    ) -> Result<Value, ToolError> {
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
        // The approval of a held start shows the whole prompt, so a prompt
        // too long to be shown is refused before it is held.
        if let Err(rejection) = TextField::Prompt.require(&call.prompt) {
            return refuse(format!("The {rejection}."));
        }
        let (preset, mode, prompt) = self.worker_plan(caller, &call).await?;
        let asked = format!(
            "Start a worker thread for task {task} ({}){}:\n\n{prompt}",
            found.title(),
            call.preset
                .as_deref()
                .map_or_else(String::new, |name| format!(" from the preset `{name}`")),
        );
        if let Some(held) = self
            .gated(caller, AgentTool::StartWorker, &call, Some(task), asked)
            .await?
        {
            return Ok(held.reply());
        }
        // A worker the person approved is the same worker each time the step
        // is tried, so a try after one that died halfway starts no second.
        let thread = ThreadId::from_uuid(caller.mint("worker"));
        let spec = ThreadSpec {
            project: found.project().unwrap_or(caller.view.project),
            title: call
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| title_of(&call.prompt)),
            profile: preset
                .as_ref()
                .map_or_else(|| caller.view.profile.clone(), |p| p.profile.clone()),
            model: preset
                .as_ref()
                .map_or_else(|| caller.view.model.clone(), |p| p.model.clone()),
            permission_mode: mode,
            tools: preset
                .as_ref()
                .map_or_else(|| caller.view.tools.clone(), |p| p.tools.clone()),
            origin: ThreadOrigin::Session,
            ask_before: preset.map(|p| p.ask_before).unwrap_or_default(),
        };
        let first = FirstTurn {
            turn: TurnId::from_uuid(caller.mint("turn")),
            item: ItemId::from_uuid(caller.mint("prompt")),
            message: UserMessage {
                text: prompt,
                attachments: Vec::new(),
            },
            // The worker's first turn follows from the steps that led to the
            // turn that started it.
            hops: caller.hops,
        };
        let fact = BotEngineCommand::StartWorker {
            task,
            thread,
            parent: caller.thread,
            spec,
            first,
        };
        self.tool_fact(caller, fact).await?;
        Ok(json!({"thread": thread, "task": task}))
    }

    /// The preset a worker starts from, if any, the permission mode it runs
    /// in and the prompt it is given, with the preset's instructions ahead.
    async fn worker_plan(
        &self,
        caller: &Caller,
        call: &StartWorker,
    ) -> Result<(Option<Applied>, PermissionMode, String), ToolError> {
        let preset = match call.preset.as_deref() {
            Some(name) => Some(caller.preset(name).await?),
            None => None,
        };
        let mode = call
            .permission_mode
            .or(preset.as_ref().map(|p| p.permission_mode))
            .unwrap_or(caller.view.permission_mode);
        if mode > caller.view.permission_mode {
            return refuse(format!(
                "This thread runs in {} mode and cannot start a worker in the wider {mode} mode.",
                caller.view.permission_mode,
            ));
        }
        let prompt = match preset.as_ref().map(|p| p.instructions.trim()) {
            Some(instructions) if !instructions.is_empty() => {
                format!("{instructions}\n\n{}", call.prompt)
            }
            _ => call.prompt.clone(),
        };
        if let Err(rejection) = TextField::Prompt.require(&prompt) {
            return refuse(format!("The {rejection}, with the preset's instructions."));
        }
        Ok((preset, mode, prompt))
    }

    /// Sends a message from `caller` to a thread of its bot it may reach:
    /// the bot's own thread may message the workers of its open tasks, and
    /// a worker the thread that started it and the bot's own thread. The
    /// thread reads it framed, so it says who sent it and is not taken for a
    /// person's words.
    pub(super) async fn message_thread(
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
        let source = caller.source(&[text.as_bytes()]);
        let command = EngineCommand::QueueInbox {
            item: effects::inbox_id(thread, "message", source),
            source: InboxSource::Message { from },
            text: framed,
            hops: caller.hops,
        };
        let id = effects::derived("message", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(json!({"queued": true}))
    }

    /// Files `brief` as a part of `parent`, a task of the caller's bot.
    pub(super) async fn create_subtask(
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
    pub(super) async fn report_task(
        &self,
        caller: &Caller,
        call: ReportTask,
    ) -> Result<Value, ToolError> {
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
}
