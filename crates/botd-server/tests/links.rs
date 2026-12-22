//! Durable peer enrollment and revocation without a network listener.
use std::fs;
use std::os::unix::fs::PermissionsExt;

use botd_domain::{DaemonName, federation::Authority};
use botd_server::links::Registry;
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
    registry.revoke(&peer).unwrap();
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
    registry.revoke(&peer).unwrap();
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

#[test]
fn a_link_has_no_implicit_grants_and_revoke_overrides_an_existing_policy() {
    use botd_domain::federation::{
        Action, Actor, Attempt, Denial, Grant, Policy, Principal, Route, Scope, Subject,
    };
    use botd_domain::{Address, BotId, CommandId, Hops, Timestamp};
    use std::num::NonZeroU64;
    let dir = directory();
    let route = Route {
        from: authority("mac", 1),
        to: authority("nas", 2),
    };
    let mut registry = Registry::open(dir.path(), &route.to).unwrap();
    let token = registry.enroll(&route.from).unwrap();
    let session = registry.authenticate(&route.from, token.expose()).unwrap();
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
    let mut policy = Policy {
        route: route.clone(),
        enrollment: session.enrollment(),
        revision: NonZeroU64::MIN,
        max_hops: Hops::new(2),
        eligible: vec![
            scope.person.clone(),
            scope.bots[0].clone(),
            scope.recipient.clone(),
        ],
        link: Vec::new(),
        bot: Vec::new(),
    };
    let request = Attempt {
        route: &route,
        scope: &scope,
        command: CommandId::from_u128(9),
        enrollment: policy.enrollment,
        revision: policy.revision,
        now: Timestamp(1),
        hops: Hops::new(1),
    };
    let grant = Grant {
        scope: scope.clone(),
        expires: Timestamp(20),
    };
    assert_eq!(
        registry.receive(&session, &policy, &request),
        Err(Denial::LinkAccess)
    );
    policy.link.push(grant.clone());
    assert_eq!(
        registry.receive(&session, &policy, &request),
        Err(Denial::BotAccess)
    );
    policy.bot.push(grant);
    assert_eq!(
        registry
            .receive(&session, &policy, &request)
            .unwrap()
            .issuer,
        route.from.issuer
    );
    let other = authority("linux", 3);
    let other_token = registry.enroll(&other).unwrap();
    let unrelated = registry.authenticate(&other, other_token.expose()).unwrap();
    assert_eq!(
        registry.receive(&unrelated, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    registry.revoke(&route.from).unwrap();
    assert_eq!(
        registry.receive(&session, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    assert!(registry.current(&unrelated));
    let replacement = registry.enroll(&route.from).unwrap();
    let renewed = registry
        .authenticate(&route.from, replacement.expose())
        .unwrap();
    assert_eq!(
        registry.receive(&renewed, &policy, &request),
        Err(Denial::UnboundRoute)
    );
    policy.enrollment = renewed.enrollment();
    assert_eq!(
        registry.receive(&renewed, &policy, &request),
        Err(Denial::ChangedPolicy)
    );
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
    assert!(registry.revoke(&peer).is_err());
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
    record["version"] = 2.into();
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
        registry.revoke(&peer).unwrap();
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
