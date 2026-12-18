//! A task handed from one bot to another.
//!
//! The delegator records that it handed the task off ([`BotEvent::TaskHandedOff`]),
//! which holds its own task open until the outcome returns. The receiver
//! records the task as its own, with where it came from
//! ([`BotEvent::TaskReceived`]), and when it ends the delegator records the
//! outcome ([`BotEvent::HandedOffEnded`]). Each side is one fact on one
//! stream; the engine carries the facts from one stream to the other as
//! effects.

use serde::{Deserialize, Serialize};

use crate::id::{BotId, TaskId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::task::{Task, TaskPhase};

use super::tasks::check_new_task;
use super::{Bot, BotEngineCommand, BotEvent};

/// Where a task a bot received came from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Origin {
    /// The bot that handed it over, and will read how it ended.
    pub bot: BotId,
    /// Every bot the task passed through on the way here, the one that
    /// handed it over last. A bot never hands a task on to one of them.
    pub chain: Vec<BotId>,
}

/// A task this bot handed to another one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Handed {
    pub to: BotId,
    /// The bot's own task it is part of, which waits for it.
    pub task: Option<TaskId>,
    pub title: String,
    pub brief: String,
    /// How many bot-to-bot steps led here, which the task carries on.
    pub hops: u32,
    pub chain: Vec<BotId>,
    /// How it ended, once the other bot said.
    pub ended: Option<String>,
}

impl Handed {
    pub const fn is_open(&self) -> bool {
        self.ended.is_none()
    }
}

impl Bot {
    /// The tasks this bot handed to others.
    pub const fn handed(&self) -> &std::collections::BTreeMap<TaskId, Handed> {
        &self.handed
    }

    /// The handed-off tasks that still wait on the other bot.
    pub fn open_handed(&self) -> impl Iterator<Item = (TaskId, &Handed)> {
        self.handed
            .iter()
            .filter(|(_, h)| h.is_open())
            .map(|(id, h)| (*id, h))
    }

    /// The bots a task of this one passed through, which it may not hand a
    /// task on to: every bot an open task it received came from.
    pub fn chain_of_open_tasks(&self) -> Vec<BotId> {
        let mut chain: Vec<BotId> = Vec::new();
        for origin in self.open_tasks().filter_map(|t| t.origin.as_ref()) {
            for bot in std::iter::once(&origin.bot).chain(&origin.chain) {
                if !chain.contains(bot) {
                    chain.push(*bot);
                }
            }
        }
        chain
    }

    /// Decides one of the three commands that move a task between bots.
    pub(super) fn decide_handoff(
        &self,
        command: &BotEngineCommand,
    ) -> Result<Vec<BotEvent>, Rejection> {
        match command {
            BotEngineCommand::HandOffTask {
                handed,
                to,
                task,
                title,
                brief,
                hops,
                chain,
            } => self.hand_off(
                *handed,
                &HandOff {
                    to: *to,
                    task: *task,
                    title,
                    brief,
                    hops: *hops,
                    chain,
                },
            ),
            BotEngineCommand::ReceiveTask {
                task,
                origin,
                title,
                brief,
                hops,
            } => self.receive(*task, origin, title, brief, *hops),
            BotEngineCommand::EndHandedOff { handed, outcome } => self.end_handed(*handed, outcome),
            // The rest are decided in `BotStream::decide`.
            _ => Ok(vec![]),
        }
    }

    fn hand_off(&self, handed: TaskId, spec: &HandOff<'_>) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.handed.get(&handed) {
            let same = existing.to == spec.to
                && existing.task == spec.task
                && existing.title == spec.title
                && existing.brief == spec.brief;
            return if same {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        if self.standing.is_none() {
            return Err(Rejection::NoStandingThread);
        }
        if let Some(task) = spec.task {
            self.open_task(task)?;
        }
        check_new_task(spec.title, spec.brief)?;
        Ok(vec![BotEvent::TaskHandedOff {
            handed,
            to: spec.to,
            task: spec.task,
            title: spec.title.to_owned(),
            brief: spec.brief.to_owned(),
            hops: spec.hops,
            chain: spec.chain.to_vec(),
        }])
    }

    fn receive(
        &self,
        task: TaskId,
        origin: &Origin,
        title: &str,
        brief: &str,
        hops: u32,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            let same = existing.origin.as_ref() == Some(origin)
                && existing.filed_as(None, title, brief)
                && existing.hops == hops;
            return if same {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        if self.standing.is_none() {
            return Err(Rejection::NoStandingThread);
        }
        check_new_task(title, brief)?;
        Ok(vec![BotEvent::TaskReceived {
            task,
            origin: origin.clone(),
            title: title.to_owned(),
            brief: brief.to_owned(),
            hops,
        }])
    }

    fn end_handed(&self, handed: TaskId, outcome: &str) -> Result<Vec<BotEvent>, Rejection> {
        let found = self
            .handed
            .get(&handed)
            .ok_or(Rejection::NoSuchTask { task: handed })?;
        match &found.ended {
            Some(_) => Ok(vec![]),
            None => Ok(vec![BotEvent::HandedOffEnded {
                handed,
                outcome: outcome.to_owned(),
            }]),
        }
    }

    /// Whether `task` may be reported done: not while a task it handed off
    /// is open.
    pub(super) fn handed_open_under(&self, task: TaskId) -> Vec<TaskId> {
        self.open_handed()
            .filter(|(_, h)| h.task == Some(task))
            .map(|(id, _)| id)
            .collect()
    }

    pub(super) fn apply_handoff(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::TaskHandedOff {
                handed,
                to,
                task,
                title,
                brief,
                hops,
                chain,
            } => {
                if self.handed.contains_key(handed) {
                    return Err(Ignored::TaskExists(*handed));
                }
                self.handed.insert(
                    *handed,
                    Handed {
                        to: *to,
                        task: *task,
                        title: title.clone(),
                        brief: brief.clone(),
                        hops: *hops,
                        chain: chain.clone(),
                        ended: None,
                    },
                );
            }
            BotEvent::TaskReceived {
                task,
                origin,
                title,
                brief,
                hops,
            } => {
                let mut received =
                    Task::new(*task, None, title, brief, None, TaskPhase::Queued, at);
                received.origin = Some(origin.clone());
                received.hops = *hops;
                self.add_task(received)?;
            }
            BotEvent::HandedOffEnded { handed, outcome } => {
                let found = self
                    .handed
                    .get_mut(handed)
                    .ok_or(Ignored::TaskNotFound(*handed))?;
                if found.ended.is_some() {
                    return Err(Ignored::TaskNotOpen(*handed));
                }
                found.ended = Some(outcome.clone());
            }
            _ => {}
        }
        Ok(())
    }
}

/// What a bot says of a task it hands to another.
pub struct HandOff<'a> {
    pub to: BotId,
    pub task: Option<TaskId>,
    pub title: &'a str,
    pub brief: &'a str,
    pub hops: u32,
    pub chain: &'a [BotId],
}
