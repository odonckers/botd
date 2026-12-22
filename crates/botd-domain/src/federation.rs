//! Per-boundary checks for direct, person-initiated work. These types are
//! local evidence, never decoded from peer frames. See docs/specs/peer.md.

use std::num::NonZeroU64;

use uuid::Uuid;

use crate::{Address, BotId, CommandId, DaemonName, Hops, MAX_CHAIN, Timestamp};

/// An enrolled daemon. A changed pin invalidates prior bindings.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Authority {
    pub issuer: Uuid,
    pub name: DaemonName,
    pub key_fingerprint: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Subject {
    Person(Uuid),
    Bot(BotId),
}

/// A stable identity independent of the current address, host and model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Principal {
    pub issuer: Uuid,
    pub subject: Subject,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Actor {
    pub principal: Principal,
    pub address: Address,
}

impl Actor {
    fn belongs_to(&self, authority: &Authority) -> bool {
        let id = match self.principal.subject {
            Subject::Person(id) => id,
            Subject::Bot(id) => id.as_uuid(),
        };
        !id.is_nil()
            && self.principal.issuer == authority.issuer
            && self.address.daemon_name() == &authority.name
            && !self.address.is_daemon()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Message,
    HandOff,
    Escalate,
}

/// Exact scope. The sender is the last bot in the ordered path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub person: Actor,
    pub bots: Vec<Actor>,
    pub recipient: Actor,
    pub action: Action,
}

/// The server constructs a route only after authenticating the link.
/// Each end independently resolves the sending and receiving authorities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub from: Authority,
    pub to: Authority,
}

#[derive(Clone, Debug)]
pub struct Grant {
    pub scope: Scope,
    pub expires: Timestamp,
}

/// A local snapshot. Replace the whole snapshot when a binding or grant
/// changes. An absent link has no policy and must be refused by the caller.
#[derive(Clone, Debug)]
pub struct Policy {
    pub route: Route,
    pub enrollment: Uuid,
    pub revision: NonZeroU64,
    pub max_hops: Hops,
    /// Current eligible actors on this route. Exclude internal recipients.
    pub eligible: Vec<Actor>,
    pub link: Vec<Grant>,
    pub bot: Vec<Grant>,
}

/// Trusted local context for this boundary, including the original revision
/// for queued work. The peer cannot choose the local revision or clock.
#[derive(Clone, Debug)]
pub struct Attempt<'a> {
    pub route: &'a Route,
    pub scope: &'a Scope,
    pub command: CommandId,
    pub enrollment: Uuid,
    pub revision: NonZeroU64,
    pub now: Timestamp,
    pub hops: Hops,
}

/// Namespace for looking up a prior outcome. The store must also compare
/// the immutable request before returning an outcome under this key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Delivery {
    pub issuer: Uuid,
    pub command: CommandId,
}

/// Detailed reasons stay in the local audit log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    ChangedPolicy,
    UnboundRoute,
    InvalidOrigin,
    InvalidCommand,
    HopLimit,
    UnresolvedActor,
    LinkAccess,
    BotAccess,
}

impl Policy {
    /// Evaluate this side only. Never forward an allow as proof to a peer.
    pub fn admit(&self, attempt: &Attempt<'_>) -> Result<Delivery, Denial> {
        if self.enrollment.is_nil()
            || attempt.enrollment != self.enrollment
            || attempt.revision != self.revision
        {
            return Err(Denial::ChangedPolicy);
        }
        let Route { from, to } = &self.route;
        if attempt.route != &self.route
            || from.issuer.is_nil()
            || to.issuer.is_nil()
            || from.issuer == to.issuer
            || from.name == to.name
            || from.key_fingerprint == to.key_fingerprint
            || from.key_fingerprint == [0; 32]
            || to.key_fingerprint == [0; 32]
        {
            return Err(Denial::UnboundRoute);
        }
        if attempt.command.as_uuid().is_nil() {
            return Err(Denial::InvalidCommand);
        }
        let scope = attempt.scope;
        if scope.bots.len() > MAX_CHAIN - 2
            || attempt.hops > self.max_hops
            || usize::try_from(attempt.hops.get()) != Ok(scope.bots.len())
        {
            return Err(Denial::HopLimit);
        }
        if scope.bots.is_empty()
            || !matches!(scope.person.principal.subject, Subject::Person(_))
            || !scope.person.belongs_to(from)
            || !matches!(scope.recipient.principal.subject, Subject::Bot(_))
            || !scope.recipient.belongs_to(to)
        {
            return Err(Denial::InvalidOrigin);
        }
        for (index, bot) in scope.bots.iter().enumerate() {
            if !bot.belongs_to(from)
                || !matches!(bot.principal.subject, Subject::Bot(_))
                || bot.address == scope.person.address
                || scope.bots[..index]
                    .iter()
                    .any(|prior| prior.principal == bot.principal || prior.address == bot.address)
            {
                return Err(Denial::InvalidOrigin);
            }
        }
        let permits = |grant: &Grant| grant.expires > attempt.now && grant.scope == *scope;
        if !self.link.iter().any(permits) {
            return Err(Denial::LinkAccess);
        }
        if !self.bot.iter().any(permits) {
            return Err(Denial::BotAccess);
        }
        for actor in [&scope.person, &scope.recipient]
            .into_iter()
            .chain(&scope.bots)
        {
            let mut matches = self.eligible.iter().filter(|entry| {
                entry.principal == actor.principal || entry.address == actor.address
            });
            if matches.next() != Some(actor) || matches.next().is_some() {
                return Err(Denial::UnresolvedActor);
            }
        }
        Ok(Delivery {
            issuer: from.issuer,
            command: attempt.command,
        })
    }
}
