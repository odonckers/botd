//! The steps one bot takes towards another, and the one place they are done.
//!
//! A tool that reaches another bot reads its arguments, checks them and what
//! the bot's file allows, and answers with a [`Plan`]: the step, written out.
//! [`Engine::run_step`] then does every plan the same way, in this order:
//! hold it for the person when the bot's file says so, count it as a step
//! between bots and refuse it past `max_hops`, and only then do it. A step
//! that waits for the person is not a step yet, so it is counted when the
//! person has said yes.

use botd_domain::StepKind;
use botd_domain::{
    Attention, BotEngineCommand, BotId, BotName, DecisionId, EngineCommand, HandOffSpec, Hops,
    InboxId, InboxSource, Raise, TaskId, TextField, ThreadId,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::create::{self, Written};
use super::reach::EscalateKind;
use super::{AgentTool, Caller, ToolError, refuse};
use crate::{Engine, bots, effects};

/// A bot another bot's step is for.
#[derive(Clone)]
pub(super) struct Peer {
    pub(super) id: BotId,
    pub(super) name: BotName,
}

/// What a step does, written out.
pub(super) enum BotStep {
    /// Queue a message in the other bot's standing thread.
    Message {
        to: Peer,
        text: String,
        task: Option<TaskId>,
    },
    /// Queue a question, a blocker or a result in the manager's thread.
    Escalate {
        to: Peer,
        kind: EscalateKind,
        text: String,
        task: Option<TaskId>,
    },
    /// Hand a task over: the bot's stream records it, and the other bot's
    /// receives it.
    HandOff {
        to: Peer,
        title: String,
        brief: String,
        task: Option<TaskId>,
        /// Every bot the task passed through, this one first.
        chain: Vec<BotId>,
    },
    /// Write a new bot's file, as it was shown.
    CreateBot(create::NewBot),
}

impl BotStep {
    /// Whether the step is one more step between bots: it wakes another
    /// bot's thread, which can go on to take a step of its own.
    const fn is_a_hop(&self) -> bool {
        !matches!(self, Self::CreateBot(_))
    }
}

/// A step and what the person is shown before it waits for their yes.
pub(super) struct Plan {
    pub(super) tool: AgentTool,
    /// The call, as the agent sent it, which a held step keeps.
    pub(super) arguments: Value,
    /// The task the step is about, when it is about one.
    pub(super) task: Option<TaskId>,
    /// The whole step, as the person reads it.
    pub(super) asked: String,
    pub(super) step: BotStep,
}

impl Engine {
    /// Does the step the tool planned: held for the person when the file
    /// says so, counted, and done.
    pub(super) async fn run_step(&self, caller: &Caller, plan: Plan) -> Result<Value, ToolError> {
        let Plan {
            tool,
            arguments,
            task,
            asked,
            step,
        } = plan;
        if let Some(held) = self.gated(caller, tool, &arguments, task, asked).await? {
            return Ok(held.reply());
        }
        let hops = if step.is_a_hop() {
            self.next_hop(caller).await?
        } else {
            caller.hops
        };
        match step {
            BotStep::Message { to, text, task } => {
                let about = task_note(task);
                let thread = self.peer_standing(to.id).await?;
                self.send(
                    caller,
                    thread,
                    Delivery {
                        to: to.name.as_str(),
                        label: "bot_message",
                        source: |from| InboxSource::BotMessage { from },
                        heading: format!("Message from bot {}{about}", caller.decl.name),
                        salt: &[],
                        text: &text,
                    },
                    Some(hops),
                )
                .await?;
                Ok(json!({"queued": true}))
            }
            BotStep::Escalate {
                to,
                kind,
                text,
                task,
            } => {
                let about = task_note(task);
                let thread = self.peer_standing(to.id).await?;
                self.send(
                    caller,
                    thread,
                    Delivery {
                        to: to.name.as_str(),
                        label: "escalation",
                        source: |from| InboxSource::Escalation { from },
                        heading: format!(
                            "Escalation ({}) from bot {}{about}",
                            kind.word(),
                            caller.decl.name
                        ),
                        salt: &[kind.word().as_bytes()],
                        text: &text,
                    },
                    Some(hops),
                )
                .await?;
                Ok(json!({"queued": true, "to": to.name.as_str()}))
            }
            BotStep::HandOff {
                to,
                title,
                brief,
                task,
                chain,
            } => {
                let source = caller.source(&[to.name.as_str().as_bytes(), brief.as_bytes()]);
                let handed =
                    TaskId::from_uuid(effects::derived("handed", caller.thread, source).as_uuid());
                let fact = BotEngineCommand::HandOffTask {
                    handed,
                    spec: HandOffSpec {
                        to: to.id,
                        task,
                        title,
                        brief,
                        hops,
                        chain,
                    },
                };
                self.tool_fact(caller, fact).await?;
                Ok(json!({"task": handed, "bot": to.name.as_str()}))
            }
            BotStep::CreateBot(new) => match create::write_new(&new.path, &new.text).await? {
                Written::New | Written::Same => Ok(json!({
                    "bot": new.name.as_str(),
                    "file": new.path.display().to_string(),
                })),
                Written::Other => refuse(format!(
                    "A file `{}.toml` exists already, and `create_bot` never replaces one.",
                    new.name.as_str()
                )),
            },
        }
    }

    /// Queues what the caller says in the inbox of `thread`, framed with who
    /// sent it and, when `hops` is given, how far along the chain it is. The
    /// same words from the same call are one message, however often the call
    /// is sent or tried again.
    pub(super) async fn send(
        &self,
        caller: &Caller,
        thread: ThreadId,
        delivery: Delivery<'_>,
        hops: Option<Hops>,
    ) -> Result<(), ToolError> {
        let mut parts: Vec<&[u8]> = vec![delivery.to.as_bytes()];
        parts.extend_from_slice(delivery.salt);
        parts.push(delivery.text.as_bytes());
        let source = caller.source(&parts);
        let item: InboxId = effects::inbox_id(thread, delivery.label, source);
        let framed = match hops {
            Some(hops) => {
                let max = caller.directory.max_hops();
                format!(
                    "{} (message {item}, step {hops} of {max}):\n\n{}",
                    delivery.heading, delivery.text
                )
            }
            None => format!(
                "{} (message {item}):\n\n{}",
                delivery.heading, delivery.text
            ),
        };
        if TextField::Message.check(&framed).is_err() {
            return Err(ToolError::Invalid(
                "The message is too long once the line that says who sent it is put ahead of it."
                    .to_owned(),
            ));
        }
        let command = EngineCommand::QueueInbox {
            item,
            source: (delivery.source)(caller.bot_id()),
            text: framed,
            hops: hops.unwrap_or(Hops::ZERO),
        };
        let id = effects::derived(delivery.label, thread, source);
        self.thread_fact(caller, thread, id, command).await
    }

    /// The standing thread of another bot, read from its stream.
    pub(super) async fn peer_standing(&self, bot: BotId) -> Result<ThreadId, ToolError> {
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

    /// Refuses a step the bot's file does not allow, and records that it did.
    /// The sentence names the key that would allow it.
    pub(super) fn refuse_access<T>(&self, caller: &Caller, why: String) -> Result<T, ToolError> {
        self.refuse_access_as(caller, why.clone(), why)
    }

    /// Refuses a step as [`Engine::refuse_access`] does, with the agent told
    /// something other than what the log keeps: the person reads why, and
    /// the agent reads no more than it may know.
    pub(super) fn refuse_access_as<T>(
        &self,
        caller: &Caller,
        logged: String,
        told: String,
    ) -> Result<T, ToolError> {
        self.shared
            .steps
            .record(caller.whose().point(StepKind::BotAccessRefused, logged));
        refuse(told)
    }

    /// The count of the step the caller is about to take, or a refusal when
    /// it passes `max_hops`. The refusal raises an item for the person, once
    /// while one is open, and is a step in the log.
    async fn next_hop(&self, caller: &Caller) -> Result<Hops, ToolError> {
        let step = caller.hops.next();
        let max = caller.directory.max_hops();
        if step <= max {
            return Ok(step);
        }
        let bot = caller.bot_id();
        let standing = caller
            .state
            .bot()
            .and_then(|b| b.standing())
            .map_or(caller.thread, |s| s.thread);
        // A new item each time one is dismissed, and none while one is open:
        // the thread holds a cause once while it is open.
        let decision = DecisionId::from_uuid(Uuid::now_v7());
        let command = EngineCommand::RaiseDecision {
            decision,
            question: format!(
                "A chain of steps between bots reached {max} steps, the limit in `max_hops`, and \
                 {} refused to go on. Look at `botd log`, and dismiss this with `botd decide` once \
                 you have.",
                caller.decl.name
            ),
            raise: Raise::Attention {
                cause: Attention::HopLimit { bot },
            },
        };
        self.thread_fact(caller, standing, bots::fresh_id(), command)
            .await?;
        self.refuse_access(
            caller,
            format!(
                "This would be step {step} of a chain of steps between bots, and `max_hops` is \
                 {max}. The person was told. Take it to them yourself."
            ),
        )
    }
}

/// What a message into a thread is made of, beyond which thread it is for.
pub(super) struct Delivery<'a> {
    /// Who it is for, by a name or an id, which makes it another call than
    /// the same words to another.
    pub(super) to: &'a str,
    /// The inbox item's kind, in the ids made for it.
    pub(super) label: &'static str,
    /// What the item says it came from, given the sender.
    pub(super) source: fn(BotId) -> InboxSource,
    /// The line that says who sent it.
    pub(super) heading: String,
    /// What else makes this call another call than one with the same words.
    pub(super) salt: &'a [&'a [u8]],
    pub(super) text: &'a str,
}

fn task_note(task: Option<TaskId>) -> String {
    task.map_or_else(String::new, |t| format!(" about task {t}"))
}
