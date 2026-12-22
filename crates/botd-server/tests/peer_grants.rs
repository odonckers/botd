//! Offline grant replacement through the owner review API.
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

use botd_domain::federation::{Action, Actor, Authority, Grant, Principal, Scope, Subject};
use botd_domain::{Address, BotId, Timestamp};
use botd_server::links::enrollment::{Role, enroll, initialize, revoke};
use botd_server::links::profile::GrantChange;
use botd_server::links::{Registry, Version};
use tempfile::TempDir;
use uuid::Uuid;

fn identity(name: &str, role: Role) -> (TempDir, Authority) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let authority = initialize(dir.path(), name.parse().unwrap(), role).unwrap();
    (dir, authority)
}

struct Link {
    dir: TempDir,
    receiver: Authority,
    sender: Authority,
    initial: Version,
}

impl Link {
    fn new() -> Self {
        let (mac, sender) = identity("mac", Role::Sender);
        let (dir, receiver) = identity("nas", Role::Receiver);
        let initial = enroll(
            dir.path(),
            &receiver,
            &sender,
            &mac.path().join("sender.der"),
        )
        .unwrap();
        Self {
            dir,
            receiver,
            sender,
            initial,
        }
    }

    fn grant(&self) -> Grant {
        let actor = |authority: &Authority, name, subject| Actor {
            principal: Principal {
                issuer: authority.issuer,
                subject,
            },
            address: Address::new(name, &authority.name).unwrap(),
        };
        Grant {
            scope: Scope {
                person: actor(&self.sender, "ana", Subject::Person(Uuid::from_u128(3))),
                bots: vec![actor(
                    &self.sender,
                    "chief",
                    Subject::Bot(BotId::from_u128(4)),
                )],
                recipient: actor(&self.receiver, "builder", Subject::Bot(BotId::from_u128(5))),
                action: Action::HandOff,
            },
            expires: Timestamp(i64::MAX),
        }
    }

    fn write(&self, bytes: &[u8]) {
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.dir.path().join("grants.json"))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn propose(&self, entries: &[Grant]) {
        self.write(&serde_json::to_vec(entries).unwrap());
    }

    fn open(&self, version: Version) -> io::Result<GrantChange> {
        GrantChange::open(self.dir.path(), &self.receiver, &self.sender, version)
    }

    fn check(&self, expected: Version, entries: &[Grant]) {
        let registry = Registry::open(self.dir.path(), &self.receiver).unwrap();
        let (version, stored) = registry.grants(&self.sender).unwrap();
        assert_eq!(version, expected);
        assert_eq!(
            serde_json::to_value(stored).unwrap(),
            serde_json::to_value(entries).unwrap()
        );
    }
}

#[test]
fn apply_uses_the_reviewed_snapshot_and_clearing_requires_the_new_revision() {
    let link = Link::new();
    let reviewed = [link.grant()];
    link.propose(&reviewed);
    let change = link.open(link.initial).unwrap();
    assert_eq!(change.entries().len(), 1);
    assert_eq!(change.entries()[0].scope, reviewed[0].scope);
    assert_eq!(change.entries()[0].expires, reviewed[0].expires);

    // The owner edits the proposal while the confirmation prompt is open.
    link.propose(&[]);
    let next = change.apply().unwrap();
    assert_eq!(next.enrollment, link.initial.enrollment);
    assert_eq!(next.revision.get(), link.initial.revision.get() + 1);
    assert!(link.open(link.initial).is_err());
    assert!(
        link.open(Version {
            enrollment: Uuid::now_v7(),
            ..next
        })
        .is_err()
    );
    link.check(next, &reviewed);

    let clear = link.open(next).unwrap();
    assert!(clear.entries().is_empty());
    let cleared = clear.apply().unwrap();
    assert_eq!(cleared.enrollment, next.enrollment);
    assert_eq!(cleared.revision.get(), next.revision.get() + 1);
    link.check(cleared, &[]);
}

#[test]
fn pending_review_excludes_other_writers_and_cancellation_releases_the_lock() {
    let link = Link::new();
    link.propose(&[link.grant()]);
    let review = link.open(link.initial).unwrap();
    assert!(link.open(link.initial).is_err());
    assert!(revoke(link.dir.path(), &link.receiver, &link.sender, link.initial).is_err());
    drop(review);
    link.check(link.initial, &[]);
    let version = link.open(link.initial).unwrap().apply().unwrap();
    link.check(version, &[link.grant()]);
}

#[test]
fn invalid_proposals_leave_existing_grants_and_revision_intact() {
    let link = Link::new();
    let existing = [link.grant()];
    link.propose(&existing);
    let current = link.open(link.initial).unwrap().apply().unwrap();

    link.write(b"[{");
    assert!(link.open(current).is_err());
    let mut duplicate = link.grant();
    duplicate.expires = Timestamp(i64::MAX - 1);
    link.propose(&[link.grant(), duplicate]);
    assert!(link.open(current).is_err());
    let mut foreign = link.grant();
    foreign.scope.recipient.principal.issuer = link.sender.issuer;
    link.propose(&[foreign]);
    assert!(link.open(current).is_err());
    link.propose(&[]);
    fs::set_permissions(
        link.dir.path().join("grants.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(link.open(current).is_err());
    link.check(current, &existing);
}
