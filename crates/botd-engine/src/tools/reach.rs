//! The tools that reach another bot: listing the bots, a message, a task
//! handed over, and a question taken to the manager.
//!
//! Each is checked against the bot's file as it is when the call arrives,
//! and answers with the step it plans, which [`step`](super::step) holds,
//! counts against `max_hops` and does. A refusal says which key would allow
//! the step, changes nothing and is a step in the log. A bot the caller
//! may do nothing with is not told to exist: the refusal says no bot it can
//! reach is called that. Nothing here widens what a bot may do.

use botd_domain::{InboxId, InboxSource, TEXT_LIMIT, TaskId, TextField, title_of};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::caller::refusal;
use super::decisions::RaiseDecision;
use super::step::{BotStep, Peer, Plan};
use super::{AgentTool, Caller, ToolError, refuse};
use crate::Engine;
use crate::access::{Context, Messaging};
use crate::bots::BotDecl;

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

impl EscalateKind {
    pub(super) const fn word(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Blocker => "blocker",
            Self::Result => "result",
        }
    }
}

/// What `escalate` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct Escalate {
    /// What kind of thing this is. A question when left out.
    kind: Option<EscalateKind>,
    /// What your manager reads: what you need, or what you found.
    text: String,
    /// The task it is about.
    task: Option<TaskId>,
}

/// What one bot says to another: some words, and no more than
/// [`TEXT_LIMIT`] characters, so that they fit the other bot's inbox once
/// framed, and the person's approval of the step that sends them once
/// described.
fn words(text: &str) -> Result<(), ToolError> {
    if text.trim().is_empty() {
        return refuse("The text is empty. Say what you want the other bot to read.");
    }
    if text.chars().count() > TEXT_LIMIT {
        return refuse(format!(
            "The text holds more than {TEXT_LIMIT} characters. Shorten it, or put the rest in a \
             task."
        ));
    }
    Ok(())
}

/// The sentence for a bot that is not one the caller can reach.
fn no_such_bot(name: &str) -> String {
    format!("No bot you can reach is called `{name}`. `list_bots` shows the bots you can.")
}

/// The bot called `name`, or a refusal that says to ask `list_bots`.
fn peer_named<'d>(caller: &'d Caller, name: &str) -> Result<&'d BotDecl, ToolError> {
    match caller.directory.named(name) {
        Some(found) if found.id != caller.bot_id() => Ok(found),
        Some(_) => refuse("A bot cannot reach itself."),
        None => refuse(no_such_bot(name)),
    }
}

fn peer(bot: &BotDecl) -> Peer {
    Peer {
        id: bot.id,
        name: bot.name.clone(),
    }
}

impl Engine {
    /// Refuses a step towards `target` that the caller's file does not
    /// allow. A bot it may do nothing at all with is refused as one it
    /// cannot reach, so the refusal does not say that bot exists.
    fn refuse_towards<T>(
        &self,
        caller: &Caller,
        target: &BotDecl,
        why: String,
    ) -> Result<T, ToolError> {
        if caller.directory.reach(&caller.decl, target).any() {
            self.refuse_access(caller, why)
        } else {
            self.refuse_access_as(caller, why, no_such_bot(target.name.as_str()))
        }
    }

    /// Lists the bots the caller may reach in any way, and what it may do
    /// with each. A bot it may not reach is not listed, so the list is not a
    /// way to learn which bots exist.
    pub(super) fn list_bots(caller: &Caller) -> Value {
        let directory = &caller.directory;
        let me = &caller.decl;
        let bots: Vec<Value> = directory
            .all()
            .iter()
            .filter(|b| b.id != me.id)
            .filter_map(|b| {
                let reach = directory.reach(me, b);
                let may: Vec<&str> = [
                    (reach.message == Messaging::Always, "message"),
                    (
                        reach.message == Messaging::AboutSharedTask,
                        "message_about_task",
                    ),
                    (reach.hand_off, "hand_off"),
                    (reach.escalate, "escalate"),
                    (reach.oversee, "oversee"),
                ]
                .into_iter()
                .filter_map(|(yes, what)| yes.then_some(what))
                .collect();
                (!may.is_empty()).then(|| {
                    json!({
                        "name": b.name.as_str(),
                        "description": b.description,
                        "may": may,
                    })
                })
            })
            .collect();
        let reports_to = me.access.reports_to.as_str();
        json!({
            "you": {
                "name": me.name.as_str(),
                "reports_to": (!reports_to.is_empty()).then_some(reports_to),
            },
            "bots": bots,
        })
    }

    /// Sends a message to another bot's thread.
    pub(super) async fn message_bot(
        &self,
        caller: &Caller,
        call: MessageBot,
    ) -> Result<Value, ToolError> {
        let target = peer_named(caller, &call.bot)?;
        words(&call.text)?;
        let context = self.message_context(caller, target, &call).await?;
        if !caller.directory.may_message(&caller.decl, target, context) {
            return self.refuse_towards(
                caller,
                target,
                format!(
                    "You may not message `{}`: it is not in your `talk_to`, you are not answering \
                     a message from it, and it is not your manager or a bot you oversee with a \
                     task you share. Ask the person to change your `[access]` table, or send it \
                     through a bot you may reach.",
                    target.name
                ),
            );
        }
        let mut details: Vec<String> = Vec::new();
        details.extend(call.task.map(|t| format!("about task {t}")));
        details.extend(call.reply_to.map(|m| format!("answering message {m}")));
        let details = if details.is_empty() {
            String::new()
        } else {
            format!(" ({})", details.join(", "))
        };
        let plan = Plan {
            tool: AgentTool::MessageBot,
            arguments: serde_json::to_value(&call).map_err(|_| ToolError::Unavailable)?,
            task: call.task,
            asked: format!(
                "Message to bot `{}`{details}:\n\n{}",
                target.name, call.text
            ),
            step: BotStep::Message {
                to: peer(target),
                text: call.text,
                task: call.task,
            },
        };
        self.run_step(caller, plan).await
    }

    /// What the caller knows of the ways to message `target` that its file
    /// does not say: the message it answers, a task handed between them, a
    /// task they share.
    async fn message_context(
        &self,
        caller: &Caller,
        target: &BotDecl,
        call: &MessageBot,
    ) -> Result<Context, ToolError> {
        let replying_to = call
            .reply_to
            .and_then(|item| caller.stream.thread()?.inbox_entry(item))
            .and_then(|entry| match entry.source() {
                InboxSource::BotMessage { from } | InboxSource::Escalation { from } => Some(from),
                _ => None,
            });
        let (Some(task), Some(mine)) = (call.task, caller.state.bot()) else {
            return Ok(Context {
                replying_to,
                ..Context::default()
            });
        };
        // A task handed between the two of us, either way.
        let handed_by_me = mine
            .open_handed()
            .any(|(id, h)| (id == task || h.spec.task == Some(task)) && h.spec.to == target.id);
        let handed_to_me = mine
            .open_task(task)
            .ok()
            .and_then(botd_domain::Task::handed_from)
            .is_some_and(|o| o.bot == target.id);
        // Only a manager or a bot it oversees is reached by a task it shares,
        // so only then is the other bot's stream read.
        let shares_task = if caller.directory.reach(&caller.decl, target).message
            == Messaging::AboutSharedTask
        {
            let theirs = self.bot_state(target.id).await?;
            mine.open_task(task).is_ok() || theirs.bot().is_some_and(|b| b.open_task(task).is_ok())
        } else {
            false
        };
        Ok(Context {
            replying_to,
            handed: handed_by_me || handed_to_me,
            shares_task,
        })
    }

    /// Hands a task to another bot, which coordinates it from its own thread.
    pub(super) async fn hand_off_task(
        &self,
        caller: &Caller,
        call: HandOffTask,
    ) -> Result<Value, ToolError> {
        let target = peer_named(caller, &call.bot)?;
        if !caller.directory.reach(&caller.decl, target).hand_off {
            return self.refuse_towards(
                caller,
                target,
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
        let back = mine.chain_of_open_tasks();
        if back.contains(&target.id) {
            return refuse(format!(
                "`{}` handed you a task you are working on, so handing a task back to it would \
                 make a loop. Take the question to it with `escalate` or `message_bot`.",
                target.name
            ));
        }
        if let Some(task) = call.task
            && let Err(rejection) = mine.open_task(task)
        {
            return Err(refusal(&rejection, &caller.state));
        }
        TextField::Brief
            .require(&call.brief)
            .map_err(|rejection| ToolError::Refused(format!("The {rejection}.")))?;
        // The other bot must have a thread to read the task, or the task
        // would be handed to nobody.
        self.peer_standing(target.id).await?;
        let title = call
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&call.brief));
        let chain: Vec<_> = std::iter::once(caller.bot_id()).chain(back).collect();
        let plan = Plan {
            tool: AgentTool::HandOffTask,
            arguments: serde_json::to_value(&call).map_err(|_| ToolError::Unavailable)?,
            task: call.task,
            asked: format!(
                "Hand a task to bot `{}` ({title}):\n\n{}",
                target.name, call.brief
            ),
            step: BotStep::HandOff {
                to: peer(target),
                title,
                brief: call.brief,
                task: call.task,
                chain,
            },
        };
        self.run_step(caller, plan).await
    }

    /// Takes a question, a blocker or a result to the manager. A bot that
    /// reports to the person raises a decision for them instead.
    pub(super) async fn escalate(
        &self,
        caller: &Caller,
        call: Escalate,
    ) -> Result<Value, ToolError> {
        if !caller.decl.access.escalate {
            return self.refuse_access(
                caller,
                "Your `escalate` is off, so you may not take this to a manager. Ask the person \
                 with `raise_decision`."
                    .to_owned(),
            );
        }
        words(&call.text)?;
        let kind = call.kind.unwrap_or(EscalateKind::Question);
        let Some(manager) = caller.directory.manager_of(&caller.decl) else {
            // It reports to the person, so the person is the one to ask.
            let question = format!("{} ({}): {}", caller.decl.name, kind.word(), call.text);
            let raised = RaiseDecision::of(question, call.task);
            return self.raise_decision(caller, raised).await;
        };
        if !caller.directory.admits(caller.bot_id(), manager.id) {
            return self.refuse_towards(
                caller,
                manager,
                "Internal escalation requires individual approval and a literal talk_to entry."
                    .into(),
            );
        }
        if let Some(task) = call.task
            && caller
                .state
                .bot()
                .is_none_or(|b| b.open_task(task).is_err())
        {
            return refuse(format!(
                "Task {task} is not one of this bot's open tasks, so it cannot be escalated."
            ));
        }
        let about = call
            .task
            .map_or_else(String::new, |t| format!(" about task {t}"));
        let plan = Plan {
            tool: AgentTool::Escalate,
            arguments: serde_json::to_value(&call).map_err(|_| ToolError::Unavailable)?,
            task: call.task,
            asked: format!(
                "Escalation ({}) to bot `{}`{about}:\n\n{}",
                kind.word(),
                manager.name,
                call.text
            ),
            step: BotStep::Escalate {
                to: peer(manager),
                kind,
                text: call.text,
                task: call.task,
            },
        };
        self.run_step(caller, plan).await
    }
}
