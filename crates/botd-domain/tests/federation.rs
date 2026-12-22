//! Two independent local policy snapshots. No link transport is implied.
use std::num::NonZeroU64;

use botd_domain::federation::{
    Action, Actor, Attempt, Authority, Delivery, Denial, Grant, Policy, Principal, Route, Scope,
    Subject,
};
use botd_domain::{Address, BotId, CommandId, DaemonName, Hops, MAX_CHAIN, Timestamp};
use uuid::Uuid;

fn authority(name: &str, id: u8) -> Authority {
    Authority {
        issuer: Uuid::from_u128(id.into()),
        name: DaemonName::new(name).unwrap(),
        key_fingerprint: [id; 32],
    }
}

fn actor(home: &Authority, name: &str, subject: Subject) -> Actor {
    Actor {
        principal: Principal {
            issuer: home.issuer,
            subject,
        },
        address: Address::new(name, &home.name).unwrap(),
    }
}

fn bot(id: u128) -> Subject {
    Subject::Bot(BotId::from_u128(id))
}

fn setup() -> (Route, Scope) {
    let from = authority("mac", 1);
    let to = authority("nas", 2);
    let scope = Scope {
        person: actor(&from, "ana", Subject::Person(Uuid::from_u128(3))),
        bots: vec![actor(&from, "chief", bot(4)), actor(&from, "lead", bot(5))],
        recipient: actor(&to, "builder", bot(6)),
        action: Action::HandOff,
    };
    (Route { from, to }, scope)
}

fn policy(route: &Route, scope: &Scope) -> Policy {
    let grant = Grant {
        scope: scope.clone(),
        expires: Timestamp(100),
    };
    Policy {
        route: route.clone(),
        enrollment: Uuid::from_u128(100),
        revision: NonZeroU64::MIN,
        generation: Uuid::from_u128(500),
        max_hops: Hops::new(2),
        eligible: [&scope.person, &scope.recipient]
            .into_iter()
            .chain(&scope.bots)
            .cloned()
            .collect(),
        link: vec![grant.clone()],
        bot: vec![grant],
    }
}

fn attempt<'a>(route: &'a Route, scope: &'a Scope) -> Attempt<'a> {
    Attempt {
        route,
        scope,
        command: CommandId::from_u128(7),
        enrollment: Uuid::from_u128(100),
        revision: NonZeroU64::MIN,
        generation: Uuid::from_u128(500),
        now: Timestamp(99),
        hops: Hops::new(2),
    }
}

#[test]
fn either_side_can_refuse_a_previously_permitted_handoff() {
    let (route, scope) = setup();
    let mut outgoing = policy(&route, &scope);
    let mut incoming = policy(&route, &scope);
    let send = attempt(&route, &scope);
    incoming.revision = NonZeroU64::new(9).unwrap();
    let receive = Attempt {
        revision: incoming.revision,
        ..send.clone()
    };
    let expected = Ok(Delivery {
        issuer: route.from.issuer,
        command: send.command,
    });
    assert_eq!(outgoing.admit(&send), expected);
    assert_eq!(incoming.admit(&receive), expected);
    incoming.bot.clear();
    assert_eq!(incoming.admit(&receive), Err(Denial::BotAccess));
    assert_eq!(outgoing.admit(&send), expected);
    outgoing.link.clear();
    assert_eq!(outgoing.admit(&send), Err(Denial::LinkAccess));
}

#[test]
fn grants_do_not_transfer_between_people_paths_actions_or_recipients() {
    let (route, scope) = setup();
    let side = policy(&route, &scope);
    let mut other = scope.clone();
    other.person = actor(&route.from, "ben", Subject::Person(Uuid::from_u128(8)));
    let mut indirect = scope.clone();
    indirect.bots[0] = actor(&route.from, "helper", bot(9));
    let mut swapped = scope.clone();
    swapped.bots.reverse();
    let mut renamed = scope.clone();
    renamed.recipient = actor(&route.to, "builder", bot(10));
    for changed in [
        other,
        indirect,
        swapped,
        renamed,
        Scope {
            action: Action::Message,
            ..scope.clone()
        },
        Scope {
            action: Action::Escalate,
            ..scope.clone()
        },
    ] {
        let request = attempt(&route, &changed);
        assert_eq!(side.admit(&request), Err(Denial::LinkAccess));
        let mut partial = side.clone();
        partial.link = policy(&route, &changed).link;
        assert_eq!(partial.admit(&request), Err(Denial::BotAccess));
    }
}

#[test]
fn changed_key_wrong_direction_and_copied_uuid_fail_closed() {
    let (route, scope) = setup();
    let side = policy(&route, &scope);
    let mut changed = route.clone();
    changed.from.key_fingerprint = [9; 32];
    assert_eq!(
        side.admit(&attempt(&changed, &scope)),
        Err(Denial::UnboundRoute)
    );
    let reversed = Route {
        from: route.to.clone(),
        to: route.from.clone(),
    };
    assert_eq!(
        side.admit(&attempt(&reversed, &scope)),
        Err(Denial::UnboundRoute)
    );
    let mut copied = scope.clone();
    copied.bots[1].principal.issuer = route.to.issuer;
    assert_eq!(
        policy(&route, &copied).admit(&attempt(&route, &copied)),
        Err(Denial::InvalidOrigin)
    );
}

#[test]
fn queued_work_cannot_outlive_grants_or_a_policy_revision() {
    let (route, scope) = setup();
    let mut side = policy(&route, &scope);
    let mut request = attempt(&route, &scope);
    request.now = Timestamp(100);
    assert_eq!(side.admit(&request), Err(Denial::LinkAccess));
    side.link[0].expires = Timestamp(101);
    assert_eq!(side.admit(&request), Err(Denial::BotAccess));
    side.revision = NonZeroU64::new(2).unwrap();
    assert_eq!(side.admit(&request), Err(Denial::ChangedPolicy));
}

#[test]
fn explicit_grants_cannot_admit_an_internal_bot_or_invalid_command() {
    let (route, scope) = setup();
    let mut side = policy(&route, &scope);
    let mut request = attempt(&route, &scope);
    assert!(side.admit(&request).is_ok());
    side.eligible.retain(|actor| actor != &scope.recipient);
    assert_eq!(side.admit(&request), Err(Denial::UnresolvedActor));
    request.command = CommandId::from_u128(0);
    assert_eq!(side.admit(&request), Err(Denial::InvalidCommand));
}

#[test]
fn cycles_and_relayed_origins_are_rejected_even_when_listed() {
    let (route, mut scope) = setup();
    for bad in [
        actor(&route.from, "alias", bot(4)),
        actor(&route.from, "chief", bot(5)),
        actor(&route.from, "botd", bot(5)),
        actor(&authority("linux", 3), "other", bot(11)),
        actor(&route.from, "lead", Subject::Person(Uuid::from_u128(5))),
    ] {
        scope.bots[1] = bad;
        assert_eq!(
            policy(&route, &scope).admit(&attempt(&route, &scope)),
            Err(Denial::InvalidOrigin)
        );
    }
}

#[test]
fn no_hop_reset_saturation_or_truncation() {
    let (route, mut scope) = setup();
    let side = policy(&route, &scope);
    for hops in [0, 1, 3, u32::MAX] {
        let mut request = attempt(&route, &scope);
        request.hops = Hops::new(hops);
        assert_eq!(side.admit(&request), Err(Denial::HopLimit));
    }
    for n in 2..MAX_CHAIN - 1 {
        scope
            .bots
            .push(actor(&route.from, &format!("bot-{n}"), bot(n as u128 + 20)));
    }
    let mut request = attempt(&route, &scope);
    request.hops = Hops::new(u32::try_from(scope.bots.len()).unwrap());
    let mut permissive = policy(&route, &scope);
    permissive.max_hops = Hops::new(u32::MAX);
    assert_eq!(permissive.admit(&request), Err(Denial::HopLimit));
}

#[test]
fn an_ambiguous_address_or_principal_never_resolves() {
    let (route, scope) = setup();
    for conflict in [
        actor(&route.to, "builder", bot(77)),
        actor(&route.from, "alias", bot(4)),
    ] {
        let mut side = policy(&route, &scope);
        side.eligible.push(conflict);
        assert_eq!(
            side.admit(&attempt(&route, &scope)),
            Err(Denial::UnresolvedActor)
        );
        side.eligible.reverse();
        assert_eq!(
            side.admit(&attempt(&route, &scope)),
            Err(Denial::UnresolvedActor)
        );
    }
}

#[test]
fn restoring_live_permissions_does_not_revive_queued_work() {
    let (route, scope) = setup();
    let mut side = policy(&route, &scope);
    let mut queued = attempt(&route, &scope);
    assert!(side.admit(&queued).is_ok());
    let grants = std::mem::take(&mut side.bot);
    side.generation = Uuid::from_u128(501);
    assert_eq!(side.admit(&queued), Err(Denial::ChangedPolicy));
    side.bot = grants;
    side.generation = Uuid::from_u128(502);
    assert_eq!(side.admit(&queued), Err(Denial::ChangedPolicy));
    queued.generation = side.generation;
    assert!(side.admit(&queued).is_ok());
    side.generation = Uuid::nil();
    queued.generation = Uuid::nil();
    assert_eq!(side.admit(&queued), Err(Denial::ChangedPolicy));
}
