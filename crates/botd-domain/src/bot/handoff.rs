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

use crate::hops::Hops;
use crate::id::{BotId, TaskId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::task::{Task, TaskPhase};

use super::tasks::check_new_task;
use super::{Bot, BotEvent};

/// Where a task a bot received came from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HandedFrom {
    /// The bot that handed it over, and will read how it ended.
    pub bot: BotId,
    /// Every bot the task passed through on the way here, the one that
    /// handed it over last. A bot never hands a task on to one of them.
    pub chain: Vec<BotId>,
}

/// What a bot says of a task it hands to another.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HandOffSpec {
    pub to: BotId,
    /// The bot's own task it is part of, which waits for the other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    pub title: String,
    pub brief: String,
    /// How many bot-to-bot steps led here, which the task carries on.
    #[serde(default, skip_serializing_if = "Hops::is_zero")]
    pub hops: Hops,
    /// Every bot the task passed through on the way, this one last.
    pub chain: Vec<BotId>,
}

/// A task this bot handed to another one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Handed {
    pub spec: HandOffSpec,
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
        for from in self.open_tasks().filter_map(|t| t.handed_from.as_ref()) {
            for bot in std::iter::once(&from.bot).chain(&from.chain) {
                if !chain.contains(bot) {
                    chain.push(*bot);
                }
            }
        }
        chain
    }

    /// Decides that the bot hands a task to another, once.
    pub(super) fn hand_off(
        &self,
        handed: TaskId,
        spec: &HandOffSpec,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.handed.get(&handed) {
            // The hops and the chain are what the bot's open tasks said when
            // it asked, which a retry may find changed. What was handed is
            // what makes the retry the same.
            let same = existing.spec.to == spec.to
                && existing.spec.task == spec.task
                && existing.spec.title == spec.title
                && existing.spec.brief == spec.brief;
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
            self.free_to(task, crate::task::OrderKind::StartAfter)?;
        }
        check_new_task(&spec.title, &spec.brief)?;
        Ok(vec![BotEvent::TaskHandedOff {
            handed,
            spec: spec.clone(),
        }])
    }

    /// Decides that the bot takes the task another handed it, once.
    pub(super) fn receive(
        &self,
        task: TaskId,
        from: &HandedFrom,
        title: &str,
        brief: &str,
        hops: Hops,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            let same = existing.handed_from.as_ref() == Some(from)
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
            handed_from: from.clone(),
            title: title.to_owned(),
            brief: brief.to_owned(),
            hops,
        }])
    }

    /// Decides that the task the bot handed off ended, once.
    pub(super) fn end_handed(
        &self,
        handed: TaskId,
        outcome: &str,
    ) -> Result<Vec<BotEvent>, Rejection> {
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
            .filter(|(_, h)| h.spec.task == Some(task))
            .map(|(id, _)| id)
            .collect()
    }

    pub(super) fn apply_handoff(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::TaskHandedOff { handed, spec } => {
                if self.handed.contains_key(handed) {
                    return Err(Ignored::TaskExists(*handed));
                }
                self.handed.insert(
                    *handed,
                    Handed {
                        spec: spec.clone(),
                        ended: None,
                    },
                );
            }
            BotEvent::TaskReceived {
                task,
                handed_from: from,
                title,
                brief,
                hops,
            } => {
                let mut received =
                    Task::new(*task, None, title, brief, None, TaskPhase::Queued, at);
                received.handed_from = Some(from.clone());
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
