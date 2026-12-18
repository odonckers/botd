//! The bot stream: a bot, its name and its one standing thread.
//!
//! What a bot is (its instructions, its soul, its model) lives in its file
//! and is not an event. The stream keeps what the file cannot: the bot's
//! identity across renames and the standing thread the person talks to it in.

use serde::{Deserialize, Serialize};

use crate::id::{BotId, ProviderInstanceId, StreamVersion, ThreadId, Timestamp};
use crate::ignored::Ignored;
use crate::memory::BotName;
use crate::rejection::Rejection;

/// What the engine records on a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEngineCommand {
    /// The bot's file declares this name. The first one registers the bot, a
    /// different one renames it, and one for a removed bot brings it back.
    Register { name: BotName },
    /// The bot's standing thread is `thread`, started on `provider`. A
    /// bot has one at a time: a later one replaces it.
    OpenStanding {
        thread: ThreadId,
        provider: ProviderInstanceId,
    },
    /// The bot's file is gone.
    Remove,
}

/// What happened to a bot. Stored forever.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEvent {
    BotRegistered {
        name: BotName,
    },
    BotRenamed {
        name: BotName,
    },
    /// The bot's file came back after it was removed.
    BotRevived,
    BotRemoved,
    StandingThreadOpened {
        thread: ThreadId,
        provider: ProviderInstanceId,
    },
}

/// A bot's standing thread and the provider it was started on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Standing {
    pub thread: ThreadId,
    pub provider: ProviderInstanceId,
}

/// Read model of one bot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Bot {
    id: BotId,
    name: BotName,
    standing: Option<Standing>,
    /// How many standing threads the bot has had, which names the next one.
    generation: u32,
    removed: bool,
    created_at: Timestamp,
}

impl Bot {
    pub const fn id(&self) -> BotId {
        self.id
    }

    pub const fn name(&self) -> &BotName {
        &self.name
    }

    pub const fn standing(&self) -> Option<&Standing> {
        self.standing.as_ref()
    }

    /// The number of standing threads the bot has had.
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn is_removed(&self) -> bool {
        self.removed
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }
}

/// The state of one bot stream: what `decide` reads and `apply` folds into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BotStream {
    id: BotId,
    version: StreamVersion,
    bot: Option<Bot>,
}

impl BotStream {
    pub const fn new(id: BotId) -> Self {
        Self {
            id,
            version: StreamVersion(0),
            bot: None,
        }
    }

    pub const fn id(&self) -> BotId {
        self.id
    }

    /// The version `decide` ran against, which the store checks at commit.
    pub const fn version(&self) -> StreamVersion {
        self.version
    }

    pub const fn bot(&self) -> Option<&Bot> {
        self.bot.as_ref()
    }

    /// Decides the events for a fact the engine records. A fact that already
    /// holds decides to no events.
    pub fn decide(&self, command: &BotEngineCommand) -> Result<Vec<BotEvent>, Rejection> {
        let Some(bot) = &self.bot else {
            return match command {
                BotEngineCommand::Register { name } => {
                    Ok(vec![BotEvent::BotRegistered { name: name.clone() }])
                }
                _ => Err(Rejection::NotCreated),
            };
        };
        match command {
            BotEngineCommand::Register { name } => {
                let mut events = Vec::new();
                if bot.removed {
                    events.push(BotEvent::BotRevived);
                }
                if &bot.name != name {
                    events.push(BotEvent::BotRenamed { name: name.clone() });
                }
                Ok(events)
            }
            BotEngineCommand::OpenStanding { .. } if bot.removed => Err(Rejection::Removed),
            BotEngineCommand::OpenStanding { thread, provider } => {
                if bot.standing.as_ref().is_some_and(|s| s.thread == *thread) {
                    Ok(vec![])
                } else {
                    Ok(vec![BotEvent::StandingThreadOpened {
                        thread: *thread,
                        provider: provider.clone(),
                    }])
                }
            }
            BotEngineCommand::Remove if bot.removed => Ok(vec![]),
            BotEngineCommand::Remove => Ok(vec![BotEvent::BotRemoved]),
        }
    }

    /// Folds one event recorded at `at`. Like
    /// [`ProjectStream::apply`](crate::ProjectStream::apply), the version
    /// always advances and an event that does not fit changes nothing else.
    pub fn apply(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        self.version = self.version.next();
        match (event, &mut self.bot) {
            (BotEvent::BotRegistered { name }, slot @ None) => {
                *slot = Some(Bot {
                    id: self.id,
                    name: name.clone(),
                    standing: None,
                    generation: 0,
                    removed: false,
                    created_at: at,
                });
            }
            (BotEvent::BotRegistered { .. }, Some(_)) => return Err(Ignored::AlreadyCreated),
            (_, None) => return Err(Ignored::NotCreated),
            (BotEvent::BotRenamed { name }, Some(bot)) => bot.name.clone_from(name),
            (BotEvent::BotRevived, Some(bot)) => bot.removed = false,
            (BotEvent::BotRemoved, Some(bot)) => bot.removed = true,
            (BotEvent::StandingThreadOpened { thread, provider }, Some(bot)) => {
                bot.standing = Some(Standing {
                    thread: *thread,
                    provider: provider.clone(),
                });
                bot.generation += 1;
            }
        }
        Ok(())
    }
}
