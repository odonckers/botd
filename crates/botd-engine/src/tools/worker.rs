//! The tools that work a bot's tasks: starting a worker, messaging another
//! thread of the bot, filing a subtask and reporting a task.

use std::fmt::Write as _;

use botd_domain::{
    BotEngineCommand, EngineCommand, FirstTurn, InboxSource, ItemId, OrderKind, PermissionMode,
    ProjectId, ReportKind, TaskId, TaskLink, TaskReport, TextField, ThreadId, TurnId, UserMessage,
    title_of,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::gate::Verdict;
use super::plan::ThreadPlan;
use super::{AgentTool, Audience, Caller, ToolError, open_tasks, refuse};
use crate::presets;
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
    /// The tasks the subtask comes after, each with `kind` `start_after` (the
    /// default) or `finish_after`.
    #[serde(default)]
    pub(super) after: Vec<TaskLink>,
}

/// What `order_task` is asked.
#[derive(Deserialize, JsonSchema)]
pub(super) struct OrderTask {
    /// The task that comes after.
    pub(super) task: TaskId,
    /// The task it comes after.
    pub(super) after: TaskId,
    /// `start_after` (the default): no worker until `after` is done.
    /// `finish_after`: worked on at once, reported done only after `after`.
    #[serde(default)]
    pub(super) kind: OrderKind,
    /// True to take the link away.
    #[serde(default)]
    pub(super) remove: bool,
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

/// The only two values an owner task may ask the engine to use.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Proposal {
    preset: String,
    prompt: String,
}

impl Proposal {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let body = text.trim().strip_prefix("WORKER: ")?;
        if body.contains(['\n', '\r']) || body.len() > TextField::Prompt.limit() {
            return None;
        }
        let request: Self = serde_json::from_str(body).ok()?;
        TextField::Prompt.require(&request.prompt).ok()?;
        TextField::Prompt
            .no_control_in_prose(&request.prompt)
            .ok()?;
        Some(request)
    }

    fn call(self, task: TaskId) -> StartWorker {
        StartWorker {
            task: Some(task),
            preset: Some(self.preset),
            prompt: self.prompt,
            title: None,
            permission_mode: None,
        }
    }

    /// Derive the same ID as hold. A different turn or prompt cannot
    /// keep the task open on the strength of someone else's decision.
    pub(crate) fn held(self, parent: &botd_domain::Thread, turn: TurnId, task: TaskId) -> bool {
        let Ok(args) = serde_json::to_value(self.call(task)) else {
            return false;
        };
        let source = super::caller::CallKey::Turn(turn).source(
            parent.id(),
            &[
                AgentTool::StartWorker.name().as_bytes(),
                args.to_string().as_bytes(),
            ],
        );
        let id = effects::derived("approval", parent.id(), source);
        parent
            .decision(botd_domain::DecisionId::from_uuid(id.as_uuid()))
            .is_some_and(|d| {
                owner_gate(d)
                    && d.task() == Some(task)
                    && d.gate().is_some_and(|gate| gate.arguments == args)
            })
    }
}

pub(crate) fn owner_gate(d: &botd_domain::Decision) -> bool {
    d.gate()
        .is_some_and(|g| g.tool == botd_domain::GatedTool::StartWorker)
        && d.question().starts_with(OWNER_WORKER_REVIEW)
}

const OWNER_WORKER_REVIEW: &str =
    "Use the owner's sign-in for one text reply. No project access, tools or follow-ups.\n";

/// A release derives all three IDs from its decision. An ordinary worker,
/// even one from an older deployment with the same profile name, cannot
/// inherit permission from a different approval on the task.
pub(crate) fn worker_approval(
    parent: &botd_domain::Thread,
    task: TaskId,
    thread: ThreadId,
    first: &FirstTurn,
) -> Option<botd_domain::DecisionId> {
    parent.decisions().iter().rev().find_map(|d| {
        let key = super::caller::CallKey::Approved(d.id());
        (d.approved()
            && d.task() == Some(task)
            && owner_gate(d)
            && key.mint("worker") == thread.as_uuid()
            && key.mint("turn") == first.turn.as_uuid()
            && key.mint("prompt") == first.item.as_uuid())
        .then_some(d.id())
    })
}

impl Engine {
    pub(crate) async fn propose_worker(
        &self,
        parent: ThreadId,
        turn: TurnId,
        request: Proposal,
    ) -> Result<(), ToolError> {
        let seat = self.seat(parent).await?;
        let tool = AgentTool::StartWorker;
        if !seat.audience.allows(tool)
            || !self
                .shared
                .drivers
                .get(&seat.view.profile)
                .is_some_and(|d| {
                    d.requires_direct_owner()
                        && d.answers_owner_tasks()
                        && d.coordinates_owner_tasks()
                })
        {
            return refuse("This profile cannot propose a worker.");
        }
        let caller = seat.in_turn(self).await?;
        let Some(InboxSource::Task { task }) = caller
            .stream
            .thread()
            .filter(|_| caller.key == super::caller::CallKey::Turn(turn))
            .and_then(|t| t.carried_source(turn))
        else {
            return refuse("Only the original task turn can propose a worker.");
        };
        let args = serde_json::to_value(request.call(task)).map_err(|_| ToolError::Unavailable)?;
        self.run_tool(&caller, tool, Some(args)).await?;
        Ok(())
    }

    async fn worker_review(
        &self,
        caller: &Caller,
        task: &botd_domain::Task,
        plan: &ThreadPlan,
        asked: &mut String,
    ) -> Result<Verdict, ToolError> {
        let coordinator = self
            .shared
            .drivers
            .get(&caller.view.profile)
            .is_some_and(|d| d.coordinates_owner_tasks());
        let worker = self
            .shared
            .drivers
            .get(&plan.profile)
            .filter(|d| d.requires_owner_worker_approval());
        if coordinator
            && (worker.is_none_or(|d| !d.requires_direct_owner()) || !task.workers().is_empty())
        {
            return refuse("A coordinator may request only one owner-approved worker.");
        }
        if worker.is_none() {
            return Ok(match plan.elsewhere(caller) {
                Some(why) if plan.preset.is_some() => Verdict::Waits(why),
                _ => Verdict::Free,
            });
        }
        if plan.preset.is_none()
            || plan.tools.iter().next().is_some()
            || plan.permission_mode != PermissionMode::ApprovalRequired
            || !plan.model.options.is_empty()
        {
            return refuse(
                "Name a preset with tools = [], approval_required mode and no model options.",
            );
        }
        let item = effects::inbox_id(caller.thread, "task", task.id().as_uuid());
        let local = Some(self.shared.identity.local_origin());
        if !matches!(caller.audience, Audience::Bot)
            || task.parent().is_some()
            || task.handed_from().is_some()
            || task.peer_command().is_some()
            || self
                .shared
                .origin_of(caller.thread, botd_store::EventRef::InboxQueued(item))
                .await?
                != local
        {
            return refuse(
                "Only the standing bot can request this worker for a task submitted directly by the local owner.",
            );
        }
        if let super::caller::CallKey::Approved(id) = caller.key
            && self
                .shared
                .origin_of(caller.thread, botd_store::EventRef::DecisionAnswered(id))
                .await?
                != local
        {
            return refuse("This worker requires approval on the local owner's socket.");
        }
        asked.insert_str(
            0,
            &format!(
                "{OWNER_WORKER_REVIEW}The answer returns to {}.\n",
                caller.decl.name
            ),
        );
        if coordinator {
            asked.insert_str(OWNER_WORKER_REVIEW.len(),
                "Your signed-in coordinator receives this task and worker result for one final reply.\n");
        }
        Ok(Verdict::Waits(
            "this worker uses your signed-in profile".into(),
        ))
    }

    /// `plan` for a worker with no preset, of a bot whose file names no
    /// model, on the model the folder of its task's `project` gives it, as a
    /// session there would take. A task with no project runs in the bot's
    /// home, which no folder entry is meant for.
    async fn follow_folder(
        &self,
        caller: &Caller,
        mut plan: ThreadPlan,
        project: Option<ProjectId>,
    ) -> ThreadPlan {
        if plan.preset.is_none()
            && let Some(project) = project
            && let Some((profile, model)) = self.project_model(&caller.decl, project).await
        {
            plan.profile = profile;
            plan.model = model;
        }
        plan
    }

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
        let Some(found) = caller.state.bot().and_then(|b| b.local_task(task)) else {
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
        let plan = caller
            .plan(call.preset.as_deref(), call.permission_mode)
            .await?;
        let prompt = presets::with_instructions(&plan.instructions, &call.prompt);
        if let Err(rejection) = TextField::Prompt.require(&prompt) {
            return refuse(format!("The {rejection}, with the preset's instructions."));
        }
        let mut asked = format!(
            "Start a worker thread for task {task} ({}):\n\n",
            found.title()
        );
        let plan = self.follow_folder(caller, plan, found.project()).await;
        let verdict = self.worker_review(caller, found, &plan, &mut asked).await?;
        if plan.preset.is_some() {
            asked.push_str(&plan.shown());
            asked.push_str("\nPrompt:\n");
        }
        asked.push_str(&call.prompt);
        if let Verdict::Waits(why) = &verdict {
            let _ = write!(asked, "\n\nThis waits for your yes because {why}.");
        }
        if let Some(held) = self
            .hold(
                caller,
                AgentTool::StartWorker,
                &call,
                Some(task),
                asked,
                verdict,
            )
            .await?
        {
            return Ok(held.reply());
        }
        // A worker the person approved is the same worker each time the step
        // is tried, so a try after one that died halfway starts no second.
        let thread = ThreadId::from_uuid(caller.mint("worker"));
        let title = call
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&call.prompt));
        let spec = plan.spec(found.project().unwrap_or(caller.view.project), title, None);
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
            after: call.after,
            task,
            parent: call.parent,
            title: call.title,
            brief: call.brief,
        };
        self.tool_fact(caller, fact).await?;
        Ok(json!({"task": task}))
    }

    /// Adds or takes away a link between two tasks of the caller's bot, and
    /// answers with what the task comes after and what still holds it back.
    pub(super) async fn order_task(
        &self,
        caller: &Caller,
        call: OrderTask,
    ) -> Result<Value, ToolError> {
        let task = call.task;
        let fact = if call.remove {
            BotEngineCommand::UnorderTask {
                task,
                after: call.after,
            }
        } else {
            BotEngineCommand::OrderTask {
                task,
                after: call.after,
                kind: call.kind,
            }
        };
        self.tool_fact(caller, fact).await?;
        let state = self.bot_state(caller.bot_id()).await?;
        let Some(bot) = state.bot() else {
            return refuse(format!("Task {task} is not one of this bot's."));
        };
        match bot.local_task(task) {
            Some(found) => Ok(json!({
                "after": found.after().collect::<Vec<_>>(),
                "waiting_on": bot.waiting_on(task),
            })),
            None => refuse(format!("Task {task} is not one of this bot's.")),
        }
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
        match state.bot().and_then(|b| b.local_task(task)) {
            Some(found) => Ok(json!({"phase": found.phase()})),
            None => refuse(format!("Task {task} is not one of this bot's.")),
        }
    }
}
