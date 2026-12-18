//! Who a tool call acts as: the thread, its bot and the turn the call is
//! made in.
//!
//! A call is made in a turn of the thread, and follows from the steps that
//! led to the turn, which is where its count of steps between bots comes
//! from. A call the person approved is made again later, in no turn of its
//! own: it follows from the turn that asked, which the approval remembers.

use std::ops::Deref;
use std::sync::Arc;

use botd_domain::{
    BotEngineCommand, BotId, BotStream, CommandId, DecisionId, EngineCommand, Hops, Origin,
    Rejection, ThreadId, ThreadStream, TurnId,
};
use botd_store::{Outcome, ThreadView};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Audience, NAMESPACE, ToolError, refuse};
use crate::access::Directory;
use crate::actor::Msg;
use crate::bots::BotDecl;
use crate::steps::Whose;
use crate::{Engine, EngineError, stream};

/// A thread that calls tools, and the bot it belongs to, as they are now.
pub(crate) struct Seat {
    pub(super) thread: ThreadId,
    pub(super) view: ThreadView,
    pub(super) state: BotStream,
    pub(super) audience: Audience,
    /// The bot's file, as it is now.
    pub(super) decl: BotDecl,
    /// The thread's own stream, which holds its inbox and its turns.
    pub(super) stream: ThreadStream,
    /// The bots, read once, so what a call checks is what it does.
    pub(super) directory: Arc<Directory>,
    /// What a fact this call writes says of its author: the bot, by a tool
    /// call, acting for whom the thread was last asked to work for. Made
    /// here from the thread the token names, and from nothing the call sent.
    pub(super) origin: Origin,
}

/// What makes one call the same call as another: the turn it is made in, or
/// the approval it carries out, so a call that is sent or tried again does
/// not happen twice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CallKey {
    Turn(TurnId),
    Approved(DecisionId),
}

/// A call: the thread it acts as, which call it is, and how many steps
/// between bots led to it.
pub(crate) struct Caller {
    seat: Seat,
    pub(super) key: CallKey,
    pub(super) hops: Hops,
}

impl Deref for Caller {
    type Target = Seat;

    fn deref(&self) -> &Seat {
        &self.seat
    }
}

impl Seat {
    /// The call a thread makes in the turn it has in flight, which the
    /// steps that led to the turn count for. A thread with none has made no
    /// call, and a call it seems to make cannot say what it follows from.
    pub(super) fn in_turn(self) -> Result<Caller, ToolError> {
        let Some(turn) = self.stream.thread().and_then(|t| t.in_flight_turn()) else {
            return refuse(
                "No turn of this thread is in progress, so this call follows from nothing and is \
                 not done.",
            );
        };
        Ok(Caller {
            key: CallKey::Turn(turn.id()),
            hops: turn.hops(),
            seat: self,
        })
    }

    /// The call the person approved: the step is done as the turn that asked
    /// for it would have, which `hops` says.
    pub(super) fn approved(self, decision: DecisionId, hops: Hops) -> Caller {
        Caller {
            key: CallKey::Approved(decision),
            hops,
            seat: self,
        }
    }
}

impl Caller {
    pub(super) fn bot_id(&self) -> BotId {
        self.state.id()
    }

    /// The steps of this caller's thread, as the log names them.
    pub(super) fn whose(&self) -> Whose {
        self.stream.thread().map_or_else(
            || Whose::of_thread(self.thread),
            |t| Whose::new(self.thread, t.role()),
        )
    }

    /// An id for what the same call from the same thread is, whatever
    /// `parts` of it say: see [`CallKey::source`].
    pub(super) fn source(&self, parts: &[&[u8]]) -> Uuid {
        self.key.source(self.thread, parts)
    }

    /// A new id for something this call makes: see [`CallKey::mint`].
    pub(super) fn mint(&self, what: &str) -> Uuid {
        self.key.mint(what)
    }
}

impl CallKey {
    /// An id for what the same call from `thread` in the same turn is,
    /// whatever `parts` of it say. The turn is part of it, so the same words
    /// asked in another turn are another call. Each part comes with its
    /// length, so parts cannot run together into the same call as other
    /// parts. A step the person approved is one call, whatever turn it is
    /// carried out in.
    pub(super) fn source(self, thread: ThreadId, parts: &[&[u8]]) -> Uuid {
        let turn = match self {
            Self::Approved(decision) => {
                return Uuid::new_v5(&NAMESPACE, decision.as_uuid().as_bytes());
            }
            Self::Turn(turn) => turn.as_uuid(),
        };
        let mut name = thread.as_uuid().as_bytes().to_vec();
        name.extend_from_slice(turn.as_bytes());
        for part in parts {
            name.extend_from_slice(&(part.len() as u64).to_le_bytes());
            name.extend_from_slice(part);
        }
        Uuid::new_v5(&NAMESPACE, &name)
    }

    /// A new id for something this call makes. A call the person approved
    /// makes the same ids each time it is tried, so a try after one that
    /// died halfway does not make a second of it.
    pub(super) fn mint(self, what: &str) -> Uuid {
        match self {
            Self::Turn(_) => Uuid::now_v7(),
            Self::Approved(decision) => {
                let mut name = decision.as_uuid().as_bytes().to_vec();
                name.extend_from_slice(what.as_bytes());
                Uuid::new_v5(&NAMESPACE, &name)
            }
        }
    }
}

impl Engine {
    /// The thread's row and its bot's stream, and what the thread is to the
    /// bot. A thread that is no longer the bot's current one, such as a
    /// standing thread a new provider replaced, is refused, and so is a
    /// worker whose task has ended: it has stopped.
    pub(super) async fn seat(&self, thread: ThreadId) -> Result<Seat, ToolError> {
        let found = self
            .shared
            .store
            .run(move |s| {
                s.read(|r| {
                    let Some(view) = r.thread(thread)? else {
                        return Ok(None);
                    };
                    let Some(bot) = view.bot else {
                        return Ok(None);
                    };
                    let state: BotStream = r.load(bot)?;
                    let stream: ThreadStream = r.load(thread)?;
                    let asked = r.latest_request_origin(botd_domain::StreamId::Thread(thread))?;
                    Ok(Some((view, state, stream, asked)))
                })
            })
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let Some((view, state, stream, asked)) = found else {
            return refuse("This thread belongs to no bot, so it has no tasks to act on.");
        };
        let audience = match state.bot() {
            Some(bot) if bot.standing().is_some_and(|s| s.thread == thread) => Audience::Bot,
            Some(bot) => match bot.worker(thread) {
                Some((task, _)) if task.phase().is_open() => Audience::Worker(task.id()),
                Some((task, _)) => {
                    return refuse(format!(
                        "Task {} is {}, so this worker has stopped.",
                        task.id(),
                        task.phase()
                    ));
                }
                None => {
                    return refuse("This thread is no longer one of the bot's current threads.");
                }
            },
            None => return refuse("This bot no longer exists."),
        };
        let directory = self.directory();
        let Some(decl) = directory.decl(state.id()).cloned() else {
            return refuse("This bot's file is gone, so it cannot act.");
        };
        let author = self.shared.bot_address(state.id()).ok_or_else(|| {
            ToolError::Refused("This bot's name is not one an address can have.".to_owned())
        })?;
        let acting_for = asked.map_or_else(
            || vec![self.shared.identity.owner().clone()],
            |origin| origin.chain(),
        );
        Ok(Seat {
            origin: Origin::tool(author, acting_for),
            thread,
            view,
            state,
            audience,
            decl,
            stream,
            directory,
        })
    }

    /// Records a fact on the bot's stream for a tool, and says why when the
    /// stream refuses it.
    pub(super) async fn tool_fact(
        &self,
        caller: &Caller,
        command: BotEngineCommand,
    ) -> Result<(), ToolError> {
        let id = CommandId::from_uuid(caller.mint("fact"));
        let outcome = stream::bot_fact(
            &self.shared,
            caller.bot_id(),
            id,
            caller.origin.clone(),
            move |s| s.decide(&command),
        )
        .await?;
        match outcome {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(refusal(&rejection, &caller.state)),
        }
    }

    /// Commits a fact on `thread`'s stream, under `id`, and says why the
    /// stream refuses it. The thread's actor decides it, so it is durable
    /// when this returns.
    pub(super) async fn thread_fact(
        &self,
        caller: &Caller,
        thread: ThreadId,
        id: CommandId,
        command: EngineCommand,
    ) -> Result<(), ToolError> {
        let (reply, rx) = oneshot::channel();
        self.shared.send(
            thread,
            Msg::Engine {
                id,
                command,
                origin: caller.origin.clone(),
                reply,
            },
        );
        match rx.await.map_err(|_| EngineError::Unavailable)?? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(refusal(&rejection, &caller.state)),
        }
    }

    /// The bots as they are now, read once for a call.
    pub(crate) fn directory(&self) -> Arc<Directory> {
        self.shared.bots.directory()
    }
}

/// The tool's refusal for what a stream refused. One about a task goes on to
/// list the tasks the bot may name.
pub(super) fn refusal(rejection: &Rejection, state: &BotStream) -> ToolError {
    match rejection {
        Rejection::NoSuchTask { .. } | Rejection::TaskNotOpen { .. } => {
            ToolError::Refused(format!(
                "{rejection}, so it is not one of this bot's open tasks. {}",
                open_tasks(state)
            ))
        }
        _ => ToolError::Refused(format!("{rejection}.")),
    }
}

/// A sentence that lists the bot's open tasks, for a refusal that names a
/// task that is not one.
pub(super) fn open_tasks(state: &BotStream) -> String {
    let Some(bot) = state.bot() else {
        return String::new();
    };
    let open: Vec<String> = bot
        .open_tasks()
        .map(|t| format!("{} ({})", t.id(), t.title()))
        .collect();
    if open.is_empty() {
        "The bot has no open tasks.".to_owned()
    } else {
        format!("Its open tasks are: {}.", open.join(", "))
    }
}
