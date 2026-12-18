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
use crate::vocab::ThreadSpec;

/// What the engine records on a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "one command is made for each change to a bot file, and decided once"
)]
pub enum BotEngineCommand {
    /// The bot's file declares this name and description, and a standing
    /// thread made as `spec` says. The first declaration registers the bot,
    /// a different name renames it, one for a removed bot brings it back,
    /// and one whose provider instance is not the standing thread's opens
    /// a new standing thread, as `standing`, in place of the old.
    ///
    /// The caller mints `standing`. It becomes the thread's id only when
    /// the declaration needs a new thread; otherwise it is not used.
    Declare {
        name: BotName,
        description: String,
        standing: ThreadId,
        spec: ThreadSpec,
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
    /// The bot's file says this about it now.
    BotDescribed {
        description: String,
    },
    /// The bot's file came back after it was removed.
    BotRevived,
    BotRemoved,
    /// `thread` is now the bot's standing thread, to be made as `spec` says.
    /// It replaces the bot's last one, which is to be archived.
    StandingThreadOpened {
        thread: ThreadId,
        #[serde(flatten)]
        spec: ThreadSpec,
    },
}

/// A bot's standing thread and what it was made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Standing {
    pub thread: ThreadId,
    pub spec: ThreadSpec,
}

impl Standing {
    /// The provider instance the thread runs on.
    pub const fn provider(&self) -> &ProviderInstanceId {
        &self.spec.provider
    }
}

/// Read model of one bot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Bot {
    id: BotId,
    name: BotName,
    description: String,
    standing: Option<Standing>,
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

    pub fn description(&self) -> &str {
        &self.description
    }

    pub const fn standing(&self) -> Option<&Standing> {
        self.standing.as_ref()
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
        match (command, &self.bot) {
            (
                BotEngineCommand::Declare {
                    name,
                    description,
                    standing,
                    spec,
                },
                bot,
            ) => {
                let mut events = Vec::new();
                match bot {
                    None => events.push(BotEvent::BotRegistered { name: name.clone() }),
                    Some(bot) => {
                        if bot.removed {
                            events.push(BotEvent::BotRevived);
                        }
                        if &bot.name != name {
                            events.push(BotEvent::BotRenamed { name: name.clone() });
                        }
                    }
                }
                if bot.as_ref().map_or("", Bot::description) != description {
                    events.push(BotEvent::BotDescribed {
                        description: description.clone(),
                    });
                }
                let current = bot.as_ref().and_then(|b| b.standing.as_ref());
                if current.is_none_or(|s| s.provider() != &spec.provider) {
                    events.push(BotEvent::StandingThreadOpened {
                        thread: *standing,
                        spec: spec.clone(),
                    });
                }
                Ok(events)
            }
            (_, None) => Err(Rejection::NotCreated),
            (BotEngineCommand::Remove, Some(bot)) if bot.removed => Ok(vec![]),
            (BotEngineCommand::Remove, Some(_)) => Ok(vec![BotEvent::BotRemoved]),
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
                    description: String::new(),
                    standing: None,
                    removed: false,
                    created_at: at,
                });
            }
            (BotEvent::BotRegistered { .. }, Some(_)) => return Err(Ignored::AlreadyCreated),
            (_, None) => return Err(Ignored::NotCreated),
            (BotEvent::BotRenamed { name }, Some(bot)) => bot.name.clone_from(name),
            (BotEvent::BotDescribed { description }, Some(bot)) => {
                bot.description.clone_from(description);
            }
            (BotEvent::BotRevived, Some(bot)) => bot.removed = false,
            (BotEvent::BotRemoved, Some(bot)) => bot.removed = true,
            (BotEvent::StandingThreadOpened { thread, spec }, Some(bot)) => {
                bot.standing = Some(Standing {
                    thread: *thread,
                    spec: spec.clone(),
                });
            }
        }
        Ok(())
    }
}
