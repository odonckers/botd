//! The tools that reach another bot: listing the bots, a message, a task
//! handed over, and a question taken to the manager.
//!
//! Each is checked against the bot's file as it is when the call arrives,
//! and against `max_hops`: a step counts one more than the turn it is taken
//! in, and a step past the limit is refused. A refusal says which key would
//! allow the step, changes nothing and is a step in the log. Nothing here
//! widens what a bot may do.

use std::collections::BTreeSet;

use botd_domain::StepKind;
use botd_domain::{
    Attention, BotEngineCommand, BotId, DecisionId, EngineCommand, InboxId, InboxSource, Raise,
    TaskId, TextField, ThreadId,
};
use botd_store::NewStep;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::decisions::RaiseDecision;
use super::{AgentTool, Caller, ToolError, call_source, refuse};
use crate::access::Directory;
use crate::bots::BotDecl;
use crate::{Engine, effects};

/// What `list_bots` is asked: nothing.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct ListBots {}

/// What `message_bot` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct MessageBot {
    /// The bot's name, as `list_bots` shows it.
    bot: String,
    /// The message.
    text: String,
    /// A task you and the bot share, when it is your manager or a bot you
    /// oversee, or the task was handed between you.
    task: Option<TaskId>,
    /// The id of a message from this bot that you are answering, as the
    /// message says. A bot may always answer.
    reply_to: Option<InboxId>,
}

/// What `hand_off_task` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct HandOffTask {
    /// The bot that takes the task, as `list_bots` shows it.
    bot: String,
    /// What the task is, as a whole assignment: the bot reads it and nothing
    /// else of this conversation.
    brief: String,
    /// A line to show for the task. Defaults to the first line of the brief.
    title: Option<String>,
    /// A task of yours this one is a part of. It is not done until this one
    /// ends.
    task: Option<TaskId>,
}

/// What kind of thing `escalate` takes to the manager.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum EscalateKind {
    Question,
    Blocker,
    Result,
}

/// What `escalate` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct Escalate {
    /// What kind of thing this is.
    kind: EscalateKind,
    /// What your manager reads: what you need, or what you found.
    text: String,
    /// The task it is about.
    task: Option<TaskId>,
}

impl Caller {
    pub(super) fn me(&self) -> &BotDecl {
        &self.decl
    }
}

/// The bot called `name`, or a refusal that says to ask `list_bots`.
fn peer_named<'d>(
    caller: &Caller,
    directory: &'d Directory,
    name: &str,
) -> Result<&'d BotDecl, ToolError> {
    match directory.named(name) {
        Some(found) if found.id != caller.bot_id() => Ok(found),
        Some(_) => refuse("A bot cannot reach itself."),
        None => refuse(format!(
            "No bot is called `{name}`. `list_bots` shows the bots there are."
        )),
    }
}

impl Engine {
    pub(super) fn directory(&self) -> Directory {
        Directory::new(self.shared.bots.all())
    }

    /// Refuses a step the bot's file does not allow, and records that it did.
    /// The sentence names the key that would allow it.
    pub(super) fn refuse_access<T>(&self, caller: &Caller, why: String) -> Result<T, ToolError> {
        self.shared.steps.record(
            caller
                .whose()
                .attach(NewStep::point(StepKind::BotAccessRefused, why.clone())),
        );
        refuse(why)
    }

    /// The count of the step the caller is about to take, or a refusal when
    /// it passes `max_hops`. The refusal raises an item for the person, once
    /// while one is open, and is a step in the log.
    pub(super) async fn next_hop(&self, caller: &Caller) -> Result<u32, ToolError> {
        let step = caller.hops + 1;
        let max = self.shared.bots.max_hops();
        if step <= max {
            return Ok(step);
        }
        let bot = caller.bot_id();
        let standing = caller
            .state
            .bot()
            .and_then(|b| b.standing())
            .map_or(caller.thread, |s| s.thread);
        let decision = DecisionId::from_uuid(
            effects::derived("hop_limit", standing, caller.bot_id().as_uuid()).as_uuid(),
        );
        let command = EngineCommand::RaiseDecision {
            decision,
            question: format!(
                "A chain of steps between bots reached {max} steps, the limit in `max_hops`, and \
                 {} refused to go on. Look at `bot log`, and dismiss this with `bot decide` once \
                 you have.",
                caller.decl.name
            ),
            raise: Raise::Attention {
                cause: Attention::HopLimit { bot },
            },
        };
        let id = effects::derived(
            "hop_limit",
            standing,
            Uuid::from_u128(u128::from(caller.state.version().0)),
        );
        self.thread_fact(caller, standing, id, command).await?;
        self.refuse_access(
            caller,
            format!(
                "This would be step {step} of a chain of steps between bots, and `max_hops` is \
                 {max}. The person was told. Take it to them yourself."
            ),
        )
    }

    /// The standing thread of another bot, read from its stream.
    async fn peer_standing(&self, bot: BotId) -> Result<ThreadId, ToolError> {
        let state = self.bot_state(bot).await?;
        match state
            .bot()
            .filter(|b| !b.is_removed())
            .and_then(|b| b.standing())
        {
            Some(standing) => Ok(standing.thread),
            None => refuse("That bot has no thread to read it now."),
        }
    }

    /// Lists the other bots and what the caller may do with each.
    pub(super) fn list_bots(&self, caller: &Caller, _: ListBots) -> Value {
        let directory = self.directory();
        let me = caller.me();
        let talk = directory.talks_to(me);
        let delegate = directory.delegates_to(me);
        let manager = directory.manager_of(me).map(|m| m.id);
        let overseen = directory.overseen(me);
        let bots: Vec<Value> = self
            .shared
            .bots
            .all()
            .iter()
            .filter(|b| b.id != me.id)
            .map(|b| {
                json!({
                    "bot": b.name.as_str(),
                    "description": b.description,
                    "reports_to": b.access.reports_to.as_str(),
                    "message": talk.contains(&b.id),
                    "hand_off": delegate.contains(&b.id),
                    "manager": manager == Some(b.id),
                    "overseen": overseen.contains(&b.id),
                })
            })
            .collect();
        json!({"bots": bots})
    }

    /// Sends a message to another bot's thread.
    pub(super) async fn message_bot(
        &self,
        caller: &Caller,
        call: MessageBot,
    ) -> Result<Value, ToolError> {
        let directory = self.directory();
        let target = peer_named(caller, &directory, &call.bot)?;
        if let Err(rejection) = TextField::Message.require(&call.text) {
            return refuse(format!("The {rejection}."));
        }
        if !self.may_message(caller, &directory, target, &call).await? {
            return self.refuse_access(
                caller,
                format!(
                    "You may not message `{}`: it is not in your `talk_to`, you are not answering \
                     a message from it, and it is not your manager or a bot you oversee with a \
                     task you share. Ask the person to change your `[access]` table, or send it \
                     through a bot you may reach.",
                    target.name
                ),
            );
        }
        let step = self.next_hop(caller).await?;
        let max = self.shared.bots.max_hops();
        let asked = format!("Message to bot `{}`:\n\n{}", target.name, call.text);
        if let Some(waiting) = self
            .gated(caller, AgentTool::MessageBot, &call, call.task, asked)
            .await?
        {
            return Ok(waiting);
        }
        let thread = self.peer_standing(target.id).await?;
        let source = call_source(
            caller,
            &[target.name.as_str().as_bytes(), call.text.as_bytes()],
        );
        let item = effects::inbox_id(thread, "bot_message", source);
        let framed = format!(
            "Message from bot {} (message {item}, step {step} of {max}):\n\n{}",
            caller.decl.name, call.text
        );
        let command = EngineCommand::QueueInbox {
            item,
            source: InboxSource::BotMessage {
                from: caller.bot_id(),
                hops: step,
            },
            text: framed,
        };
        let id = effects::derived("bot_message", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(json!({"queued": true}))
    }

    /// Whether the caller may message `target`: by `talk_to`, as a reply, or
    /// about a task it shares with its manager or a bot it oversees.
    async fn may_message(
        &self,
        caller: &Caller,
        directory: &Directory,
        target: &BotDecl,
        call: &MessageBot,
    ) -> Result<bool, ToolError> {
        if directory.talks_to(caller.me()).contains(&target.id) {
            return Ok(true);
        }
        if let Some(item) = call.reply_to {
            let heard = caller
                .stream
                .thread()
                .and_then(|t| t.inbox_entry(item))
                .map(botd_domain::InboxEntry::source);
            if matches!(
                heard,
                Some(InboxSource::BotMessage { from, .. } | InboxSource::Escalation { from, .. })
                    if from == target.id
            ) {
                return Ok(true);
            }
        }
        let Some(task) = call.task else {
            return Ok(false);
        };
        let Some(mine) = caller.state.bot() else {
            return Ok(false);
        };
        // A task handed between the two of us, either way.
        let handed_by_me = mine
            .open_handed()
            .any(|(id, h)| (id == task || h.task == Some(task)) && h.to == target.id);
        let handed_to_me = mine
            .open_task(task)
            .ok()
            .and_then(botd_domain::Task::origin)
            .is_some_and(|o| o.bot == target.id);
        if handed_by_me || handed_to_me {
            return Ok(true);
        }
        let related: BTreeSet<BotId> = directory
            .manager_of(caller.me())
            .map(|m| m.id)
            .into_iter()
            .chain(directory.overseen(caller.me()))
            .collect();
        if !related.contains(&target.id) {
            return Ok(false);
        }
        let theirs = self.bot_state(target.id).await?;
        Ok(mine.open_task(task).is_ok() || theirs.bot().is_some_and(|b| b.open_task(task).is_ok()))
    }

    /// Hands a task to another bot, which coordinates it from its own thread.
    pub(super) async fn hand_off_task(
        &self,
        caller: &Caller,
        call: HandOffTask,
    ) -> Result<Value, ToolError> {
        let directory = self.directory();
        let target = peer_named(caller, &directory, &call.bot)?;
        if !directory.delegates_to(caller.me()).contains(&target.id) {
            return self.refuse_access(
                caller,
                format!(
                    "You may not hand a task to `{}`: it is not in your `delegate_to`. Ask the \
                     person to change your `[access]` table, or hand it to a bot you may.",
                    target.name
                ),
            );
        }
        let Some(mine) = caller.state.bot() else {
            return refuse("This bot no longer exists.");
        };
        let mut chain = vec![caller.bot_id()];
        chain.extend(mine.chain_of_open_tasks());
        if mine.chain_of_open_tasks().contains(&target.id) {
            return refuse(format!(
                "`{}` handed you a task you are working on, so handing a task back to it would \
                 make a loop. Take the question to it with `escalate` or `message_bot`.",
                target.name
            ));
        }
        TextField::Brief
            .require(&call.brief)
            .map_err(|rejection| ToolError::Refused(format!("The {rejection}.")))?;
        let step = self.next_hop(caller).await?;
        let title = call
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| botd_domain::title_of(&call.brief));
        let asked = format!(
            "Hand a task to bot `{}` ({title}):\n\n{}",
            target.name, call.brief
        );
        if let Some(waiting) = self
            .gated(caller, AgentTool::HandOffTask, &call, call.task, asked)
            .await?
        {
            return Ok(waiting);
        }
        let source = call_source(
            caller,
            &[target.name.as_str().as_bytes(), call.brief.as_bytes()],
        );
        let handed = TaskId::from_uuid(effects::derived("handed", caller.thread, source).as_uuid());
        let fact = BotEngineCommand::HandOffTask {
            handed,
            to: target.id,
            task: call.task,
            title,
            brief: call.brief,
            hops: step,
            chain,
        };
        self.tool_fact(caller, fact).await?;
        Ok(json!({"task": handed, "bot": target.name.as_str()}))
    }

    /// Takes a question, a blocker or a result to the manager. A bot that
    /// reports to the person raises a decision for them instead.
    pub(super) async fn escalate(
        &self,
        caller: &Caller,
        call: Escalate,
    ) -> Result<Value, ToolError> {
        if !caller.me().access.escalate {
            return self.refuse_access(
                caller,
                "Your `escalate` is off, so you may not take this to a manager. Ask the person \
                 with `raise_decision`."
                    .to_owned(),
            );
        }
        if let Err(rejection) = TextField::Message.require(&call.text) {
            return refuse(format!("The {rejection}."));
        }
        let directory = self.directory();
        let Some(manager) = directory.manager_of(caller.me()) else {
            // It reports to the person, so the person is the one to ask.
            let question = format!("{} ({:?}): {}", caller.decl.name, call.kind, call.text);
            let raised = RaiseDecision::of(question, call.task);
            return self.raise_decision(caller, raised).await;
        };
        let step = self.next_hop(caller).await?;
        let thread = self.peer_standing(manager.id).await?;
        let kind = match call.kind {
            EscalateKind::Question => "question",
            EscalateKind::Blocker => "blocker",
            EscalateKind::Result => "result",
        };
        let source = call_source(caller, &[kind.as_bytes(), call.text.as_bytes()]);
        let item = effects::inbox_id(thread, "escalation", source);
        let max = self.shared.bots.max_hops();
        let about = call
            .task
            .map_or_else(String::new, |t| format!(" about task {t}"));
        let framed = format!(
            "Escalation ({kind}) from bot {}{about} (message {item}, step {step} of {max}):\n\n{}",
            caller.decl.name, call.text
        );
        let command = EngineCommand::QueueInbox {
            item,
            source: InboxSource::Escalation {
                from: caller.bot_id(),
                hops: step,
            },
            text: framed,
        };
        let id = effects::derived("escalation", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(json!({"queued": true, "to": manager.name.as_str()}))
    }
}
