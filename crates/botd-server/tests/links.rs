//! Durable peer enrollment and revocation without a network listener.
use std::fs;
use std::os::unix::fs::PermissionsExt;

use botd_domain::federation::{
    Action, Actor, Attempt, Authority, Denial, Grant, Policy, Principal, Route, Scope, Subject,
};
use botd_domain::{Address, BotId, CommandId, DaemonName, Hops, Timestamp};
use botd_server::links::{Registry, Version};
use tempfile::TempDir;
use uuid::Uuid;

fn authority(name: &str, id: u8) -> Authority {
    Authority {
        issuer: Uuid::from_u128(u128::from(id)),
        name: DaemonName::new(name).unwrap(),
        key_fingerprint: [id; 32],
    }
}

fn mismatches(original: &Authority) -> [Authority; 3] {
    let [mut issuer, mut name, mut pin]: [_; 3] = std::array::from_fn(|_| original.clone());
    issuer.issuer = Uuid::from_u128(99);
    name.name = DaemonName::new("other").unwrap();
    pin.key_fingerprint = [99; 32];
    [issuer, name, pin]
}

fn directory() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn restart_preserves_the_binding_to_both_authorities_and_the_token() {
    let dir = directory();
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    let other = authority("linux", 3);
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    let token = registry.enroll(&peer).unwrap();
    let other_token = registry.enroll(&other).unwrap();
    assert!(registry.enroll(&peer).is_err());
    let old_session = registry.authenticate(&peer, token.expose()).unwrap();
    drop(registry);

    for wrong in mismatches(&local) {
        assert!(Registry::open(dir.path(), &wrong).is_err());
    }
    let registry = Registry::open(dir.path(), &local).unwrap();
    let session = registry.authenticate(&peer, token.expose()).unwrap();
    assert!(registry.current(&session));
    assert!(!registry.current(&old_session));
    assert!(registry.authenticate(&peer, other_token.expose()).is_none());
    for wrong in mismatches(&peer) {
        assert!(registry.authenticate(&wrong, token.expose()).is_none());
    }
}

#[test]
fn revocation_survives_restart_and_relink_never_restores_an_old_session() {
    let dir = directory();
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    let old = registry.enroll(&peer).unwrap();
    let session = registry.authenticate(&peer, old.expose()).unwrap();
    registry
        .revoke(&peer, registry.version(&peer).unwrap())
        .unwrap();
    assert!(!registry.current(&session));
    assert!(registry.authenticate(&peer, old.expose()).is_none());
    drop(registry);

    let mut registry = Registry::open(dir.path(), &local).unwrap();
    assert!(registry.authenticate(&peer, old.expose()).is_none());
    let new = registry.enroll(&peer).unwrap();
    assert!(!registry.current(&session));
    assert!(registry.authenticate(&peer, old.expose()).is_none());
    let current = registry.authenticate(&peer, new.expose()).unwrap();
    assert!(registry.current(&current));
    registry
        .revoke(&peer, registry.version(&peer).unwrap())
        .unwrap();
    registry.enroll(&peer).unwrap();
    assert!(!registry.current(&current));
}

#[test]
fn registry_requires_a_private_directory_file_and_exclusive_lock() {
    let dir = directory();
    let local = authority("home", 1);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    registry.enroll(&authority("nas", 2)).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
    drop(registry);

    let file = dir.path().join("links.json");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
}

#[test]
fn a_malformed_registry_is_refused_and_left_intact() {
    let dir = directory();
    let local = authority("home", 1);
    let file = dir.path().join("links.json");
    fs::write(&file, b"{").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
    assert_eq!(fs::read(file).unwrap(), b"{");
}

fn handoff() -> (Route, Grant) {
    let route = Route {
        from: authority("mac", 1),
        to: authority("nas", 2),
    };
    let actor = |home: &Authority, name: &str, subject: Subject| Actor {
        principal: Principal {
            issuer: home.issuer,
            subject,
        },
        address: Address::new(name, &home.name).unwrap(),
    };
    let scope = Scope {
        person: actor(&route.from, "ana", Subject::Person(Uuid::from_u128(4))),
        bots: vec![actor(
            &route.from,
            "chief",
            Subject::Bot(BotId::from_u128(5)),
        )],
        recipient: actor(&route.to, "builder", Subject::Bot(BotId::from_u128(6))),
        action: Action::HandOff,
    };
    (
        route,
        Grant {
            scope,
            expires: Timestamp(20),
        },
    )
}

fn inbound<'a>(route: &'a Route, scope: &'a Scope, version: Version) -> (Policy, Attempt<'a>) {
    let live = Grant {
        scope: scope.clone(),
        expires: Timestamp(40),
    };
    let policy = Policy {
        route: route.clone(),
        enrollment: version.enrollment,
        revision: version.revision,
        generation: Uuid::from_u128(500),
        max_hops: Hops::new(2),
        eligible: vec![
            scope.person.clone(),
            scope.bots[0].clone(),
            scope.recipient.clone(),
        ],
        link: vec![live.clone()],
        bot: vec![live],
    };
    let attempt = Attempt {
        route,
        scope,
        command: CommandId::from_u128(9),
        enrollment: version.enrollment,
        revision: version.revision,
        generation: Uuid::from_u128(500),
        now: Timestamp(1),
        hops: Hops::new(1),
    };
    (policy, attempt)
}

#[test]
fn stored_grants_are_a_ceiling_on_current_link_and_bot_access() {
    let dir = directory();
    let (route, grant) = handoff();
    let peer = &route.from;
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    let token = registry.enroll(peer).unwrap();
    let session = registry.authenticate(peer, token.expose()).unwrap();
    let initial = registry.version(peer).unwrap();
    assert_eq!(initial.revision.get(), 1);
    let (policy, queued) = inbound(&route, &grant.scope, initial);
    assert_eq!(
        registry.receive(&session, &policy, &queued),
        Err(Denial::LinkAccess)
    );

    let current = registry
        .replace_grants(peer, initial, vec![grant.clone()])
        .unwrap();
    assert_eq!(current.revision.get(), 2);
    assert!(registry.replace_grants(peer, initial, vec![]).is_err());
    assert_eq!(
        registry.receive(&session, &policy, &queued),
        Err(Denial::ChangedPolicy)
    );
    let (mut live, mut request) = inbound(&route, &grant.scope, current);
    assert_eq!(
        registry.receive(&session, &policy, &request),
        Err(Denial::ChangedPolicy)
    );
    assert_eq!(
        registry.receive(&session, &live, &queued),
        Err(Denial::ChangedPolicy)
    );
    assert_eq!(
        registry.receive(&session, &live, &request).unwrap().issuer,
        peer.issuer
    );
    request.now = grant.expires;
    assert_eq!(
        registry.receive(&session, &live, &request),
        Err(Denial::LinkAccess)
    );
    request.now = Timestamp(19);
    assert!(registry.receive(&session, &live, &request).is_ok());
    let allowed = live.link.pop().unwrap();
    assert_eq!(
        registry.receive(&session, &live, &request),
        Err(Denial::LinkAccess)
    );
    live.link.push(allowed);
    live.bot.clear();
    assert_eq!(
        registry.receive(&session, &live, &request),
        Err(Denial::BotAccess)
    );

    let mut message = grant.scope.clone();
    message.action = Action::Message;
    let (live, request) = inbound(&route, &message, current);
    assert_eq!(
        registry.receive(&session, &live, &request),
        Err(Denial::LinkAccess)
    );
}

#[test]
fn grant_replacement_and_removal_survive_restart() {
    let dir = directory();
    let (route, grant) = handoff();
    let peer = &route.from;
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    let token = registry.enroll(peer).unwrap();
    let initial = registry.version(peer).unwrap();
    let active = registry
        .replace_grants(peer, initial, vec![grant.clone()])
        .unwrap();
    drop(registry);

    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    assert_eq!(registry.version(peer), Some(active));
    let session = registry.authenticate(peer, token.expose()).unwrap();
    let (live, queued) = inbound(&route, &grant.scope, active);
    assert!(registry.receive(&session, &live, &queued).is_ok());
    let empty = registry.replace_grants(peer, active, vec![]).unwrap();
    assert_eq!(empty.revision.get(), active.revision.get() + 1);
    assert_eq!(
        registry.receive(&session, &live, &queued),
        Err(Denial::ChangedPolicy)
    );
    drop(registry);

    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    assert_eq!(registry.version(peer), Some(empty));
    let session = registry.authenticate(peer, token.expose()).unwrap();
    let (live, request) = inbound(&route, &grant.scope, empty);
    assert_eq!(
        registry.receive(&session, &live, &request),
        Err(Denial::LinkAccess)
    );
    let repeated = registry.replace_grants(peer, empty, vec![]).unwrap();
    assert_eq!(repeated.revision.get(), empty.revision.get() + 1);
}

#[test]
fn relinking_never_restores_old_grants_or_accepts_a_stale_update() {
    let dir = directory();
    let (route, grant) = handoff();
    let peer = &route.from;
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    let token = registry.enroll(peer).unwrap();
    let session = registry.authenticate(peer, token.expose()).unwrap();
    let initial = registry.version(peer).unwrap();
    let active = registry
        .replace_grants(peer, initial, vec![grant.clone()])
        .unwrap();
    let (policy, request) = inbound(&route, &grant.scope, active);
    let other = authority("linux", 3);
    let other_token = registry.enroll(&other).unwrap();
    let unrelated = registry.authenticate(&other, other_token.expose()).unwrap();
    assert_eq!(
        registry.receive(&unrelated, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    assert!(registry.revoke(peer, initial).is_err());
    registry.revoke(peer, active).unwrap();
    assert!(registry.version(peer).is_none());
    assert_eq!(
        registry.receive(&session, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    assert!(registry.current(&unrelated));

    let replacement = registry.enroll(peer).unwrap();
    let renewed = registry.authenticate(peer, replacement.expose()).unwrap();
    let fresh = registry.version(peer).unwrap();
    assert_eq!(initial.revision, fresh.revision);
    assert!(registry.revoke(peer, initial).is_err());
    assert_ne!(initial.enrollment, fresh.enrollment);
    assert!(
        registry
            .replace_grants(peer, initial, vec![grant.clone()])
            .is_err()
    );
    let (live, new_request) = inbound(&route, &grant.scope, fresh);
    assert_eq!(
        registry.receive(&renewed, &live, &new_request),
        Err(Denial::LinkAccess)
    );
    let restored = registry
        .replace_grants(peer, fresh, vec![grant.clone()])
        .unwrap();
    assert_eq!(restored.revision, active.revision);
    let (live, new_request) = inbound(&route, &grant.scope, restored);
    assert_eq!(
        registry.receive(&renewed, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    assert_eq!(
        registry.receive(&renewed, &live, &request),
        Err(Denial::ChangedPolicy)
    );
    assert!(registry.receive(&renewed, &live, &new_request).is_ok());
}

#[test]
fn failed_replacement_disables_current_and_future_authentication_on_the_handle() {
    let dir = directory();
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    let token = registry.enroll(&peer).unwrap();
    let session = registry.authenticate(&peer, token.expose()).unwrap();
    let path = dir.path().join("links.json");
    fs::rename(&path, dir.path().join("saved")).unwrap();
    fs::create_dir(path).unwrap();
    assert!(
        registry
            .revoke(&peer, registry.version(&peer).unwrap())
            .is_err()
    );
    assert!(!registry.current(&session));
    assert!(registry.authenticate(&peer, token.expose()).is_none());
    assert!(registry.enroll(&authority("linux", 3)).is_err());
}

#[test]
fn linked_files_and_unknown_versions_are_refused() {
    let dir = directory();
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    registry.enroll(&peer).unwrap();
    drop(registry);
    let path = dir.path().join("links.json");
    let saved = dir.path().join("saved");
    fs::rename(&path, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
    fs::rename(&path, dir.path().join("symbolic")).unwrap();
    fs::hard_link(&saved, &path).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
    fs::rename(&path, dir.path().join("hard")).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
    record["version"] = 99.into();
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Registry::open(dir.path(), &local).is_err());
}

#[test]
fn a_separate_process_can_authenticate_and_revoke_before_abrupt_exit() {
    use std::io::{Read as _, Write as _};
    use std::process::{Command, Stdio};
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    if std::env::var_os("BOTD_LINKS_CHILD").is_some() {
        let mut bytes = [0; 32];
        std::io::stdin().read_exact(&mut bytes).unwrap();
        let mut registry = Registry::open(std::path::Path::new("."), &local).unwrap();
        assert!(registry.authenticate(&peer, &bytes).is_some());
        registry
            .revoke(&peer, registry.version(&peer).unwrap())
            .unwrap();
        // Skip Rust destructors: returning from revoke must suffice.
        std::process::exit(42);
    }
    let dir = directory();
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    let token = registry.enroll(&peer).unwrap();
    drop(registry);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .current_dir(dir.path())
        .args([
            "--exact",
            "a_separate_process_can_authenticate_and_revoke_before_abrupt_exit",
        ])
        .env("BOTD_LINKS_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(token.expose())
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(42));
    let reopened = Registry::open(dir.path(), &local).unwrap();
    assert!(reopened.authenticate(&peer, token.expose()).is_none());
}

#[test]
fn legacy_credentials_upgrade_without_grants_or_an_implicit_write() {
    let dir = directory();
    let (route, grant) = handoff();
    let file = dir.path().join("links.json");
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    let token = registry.enroll(&route.from).unwrap();
    let initial = registry.version(&route.from).unwrap();
    drop(registry);

    let mut legacy: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    legacy["version"] = 1.into();
    fs::write(&file, serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert!(Registry::open(dir.path(), &route.to).is_err());
    legacy["records"][0]
        .as_object_mut()
        .unwrap()
        .remove("grants");
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&file, &bytes).unwrap();
    let mut upgraded = Registry::open(dir.path(), &route.to).unwrap();
    let session = upgraded.authenticate(&route.from, token.expose()).unwrap();
    assert_eq!(upgraded.version(&route.from), Some(initial));
    let (policy, attempt) = inbound(&route, &grant.scope, initial);
    assert_eq!(
        upgraded.receive(&session, &policy, &attempt),
        Err(Denial::LinkAccess)
    );
    assert_eq!(fs::read(&file).unwrap(), bytes);
    upgraded
        .replace_grants(&route.from, initial, vec![grant.clone()])
        .unwrap();
    drop(upgraded);
    let current: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(current["version"], 2);
    let registry = Registry::open(dir.path(), &route.to).unwrap();
    assert_eq!(
        registry.grants(&route.from).unwrap().1[0].scope,
        grant.scope
    );
}

#[test]
fn malformed_or_ambiguous_grants_never_replace_current_state() {
    let dir = directory();
    let (route, grant) = handoff();
    let file = dir.path().join("links.json");
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    registry.enroll(&route.from).unwrap();
    let initial = registry.version(&route.from).unwrap();
    let bytes = fs::read(&file).unwrap();
    let mut other = grant.clone();
    other.scope.recipient.principal.issuer = route.from.issuer;
    let mut repeated = grant.clone();
    repeated.expires = Timestamp(25);
    for entries in [vec![other], vec![grant, repeated]] {
        assert!(
            registry
                .replace_grants(&route.from, initial, entries)
                .is_err()
        );
        assert_eq!(registry.version(&route.from), Some(initial));
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }
    drop(registry);
    let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!({"revision":0,"entries":[]}),
        serde_json::json!({"revision":1,"entries":[],"extra":true}),
    ] {
        record["records"][0]["grants"] = invalid;
        fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(Registry::open(dir.path(), &route.to).is_err());
    }
    record["records"][0]
        .as_object_mut()
        .unwrap()
        .remove("grants");
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(Registry::open(dir.path(), &route.to).is_err());
}

#[test]
fn a_legacy_registry_that_cannot_be_rewritten_stays_offline() {
    let dir = directory();
    let local = authority("home", 1);
    let file = dir.path().join("links.json");
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    registry.enroll(&authority("nas", 2)).unwrap();
    drop(registry);
    let mut legacy: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    legacy["version"] = 1.into();
    let records = legacy["records"].as_array_mut().unwrap();
    let mut item = records.pop().unwrap();
    item.as_object_mut().unwrap().remove("grants");
    let mut size = 0;
    for n in 3_u32..5000 {
        let mut key = [0_u8; 32];
        key[..4].copy_from_slice(&n.to_be_bytes());
        item["peer"]["issuer"] = Uuid::from_u128(n.into()).to_string().into();
        item["peer"]["name"] = format!("node-{n}").into();
        item["peer"]["key"] = serde_json::json!(key);
        item["enrollment"] = Uuid::from_u128(u128::from(n) + 10000).to_string().into();
        item["token_sha256"] = serde_json::json!(key);
        size += serde_json::to_vec(&item).unwrap().len() + 1;
        records.push(item.clone());
        if size > 1_000_000 {
            break;
        }
    }
    let bytes = serde_json::to_vec(&legacy).unwrap();
    assert!(bytes.len() <= 1024 * 1024);
    fs::write(&file, &bytes).unwrap();
    let error = Registry::open(dir.path(), &local).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("canonical link registry too large")
    );
    assert_eq!(fs::read(&file).unwrap(), bytes);
}
