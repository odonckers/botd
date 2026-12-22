//! Owner-controlled inbound link credentials. No network or device pairing
//! code can create an enrollment. See docs/specs/peer.md.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::Arc;

use botd_domain::DaemonName;
use botd_domain::federation::{Attempt, Authority, Delivery, Denial, Policy};
use rustix::fs::{Mode, OFlags, open, openat, renameat, unlinkat};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use uuid::Uuid;

const FILE: &str = "links.json";
const LIMIT: u64 = 1024 * 1024;

/// Returned once. Never log this value or serialize it into the registry.
pub struct Token([u8; 32]);

impl Token {
    pub const fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Bound to a single open registry and one enrollment.
pub struct Session {
    instance: Arc<()>,
    peer: Authority,
    enrollment: Uuid,
}

impl Session {
    /// Local reference for binding grants and queued operations. Never a credential.
    pub const fn enrollment(&self) -> Uuid {
        self.enrollment
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    issuer: Uuid,
    name: DaemonName,
    key: [u8; 32],
}

impl From<&Authority> for Binding {
    fn from(value: &Authority) -> Self {
        Self {
            issuer: value.issuer,
            name: value.name.clone(),
            key: value.key_fingerprint,
        }
    }
}

impl Binding {
    fn valid(&self) -> bool {
        !self.issuer.is_nil() && self.key != [0; 32]
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.issuer == other.issuer || self.name == other.name || self.key == other.key
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    peer: Binding,
    enrollment: Uuid,
    token_sha256: [u8; 32],
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    local: Binding,
    records: Vec<Record>,
}

impl State {
    fn validate(&self, local: &Binding) -> io::Result<()> {
        if self.version != 1 || self.local != *local || !local.valid() {
            return Err(invalid("unsupported registry or wrong local authority"));
        }
        for (index, item) in self.records.iter().enumerate() {
            if !item.peer.valid()
                || item.peer.overlaps(local)
                || item.enrollment.is_nil()
                || item.token_sha256 == [0; 32]
                || self.records[..index].iter().any(|prior| {
                    prior.peer.overlaps(&item.peer)
                        || prior.enrollment == item.enrollment
                        || prior.token_sha256 == item.token_sha256
                })
            {
                return Err(invalid("invalid or duplicate link binding"));
            }
        }
        Ok(())
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn private(file: &File, directory: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    if meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o600 != 0o600
        }
    {
        return Err(invalid(
            "link registry requires private, owner-controlled storage",
        ));
    }
    Ok(())
}

/// A single owner-only directory, locked for the lifetime of this handle.
pub struct Registry {
    directory: File,
    state: State,
    instance: Arc<()>,
    healthy: bool,
}

impl Registry {
    /// The caller supplies the local authority derived from trusted identity storage.
    pub fn open(directory: &Path, local: &Authority) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let directory = File::from(open(directory, flags | OFlags::DIRECTORY, Mode::empty())?);
        private(&directory, true)?;
        directory.try_lock()?;
        let local = Binding::from(local);
        let state: State = match openat(&directory, FILE, flags | OFlags::NONBLOCK, Mode::empty()) {
            Ok(fd) => {
                let file = File::from(fd);
                private(&file, false)?;
                let mut bytes = Vec::new();
                file.take(LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT {
                    return Err(invalid("link registry too large"));
                }
                serde_json::from_slice(&bytes).map_err(|_| invalid("invalid link registry"))?
            }
            Err(rustix::io::Errno::NOENT) => State {
                version: 1,
                local: local.clone(),
                records: Vec::new(),
            },
            Err(e) => return Err(e.into()),
        };
        state.validate(&local)?;
        Ok(Self {
            directory,
            state,
            instance: Arc::new(()),
            healthy: true,
        })
    }

    fn replace(&mut self, state: State) -> io::Result<()> {
        if !self.healthy {
            return Err(invalid("reopen the link registry after a storage failure"));
        }
        state.validate(&self.state.local)?;
        let bytes = serde_json::to_vec(&state)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid("link registry too large"));
        }
        self.healthy = false;
        let name = format!(".links-{}", Uuid::now_v7());
        let dir = &self.directory;
        let mut file = File::from(openat(
            dir,
            name.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let written = private(&file, false)
            .and_then(|()| file.write_all(&bytes))
            .and_then(|()| file.sync_all())
            .and_then(|()| Ok(renameat(dir, name.as_str(), dir, FILE)?));
        if let Err(error) = written {
            let _ = unlinkat(dir, name.as_str(), rustix::fs::AtFlags::empty());
            return Err(error);
        }
        dir.sync_all()?;
        self.state = state;
        self.healthy = true;
        Ok(())
    }

    /// Only after an owner-authorized exchange has verified the remote key.
    pub fn enroll(&mut self, peer: &Authority) -> io::Result<Token> {
        let mut token = Token([0; 32]);
        getrandom::fill(&mut token.0)
            .map_err(|_| io::Error::other("peer token generation failed"))?;
        let mut next = self.state.clone();
        next.records.push(Record {
            peer: Binding::from(peer),
            enrollment: Uuid::now_v7(),
            token_sha256: Sha256::digest(token.0).into(),
        });
        self.replace(next)?;
        Ok(token)
    }

    pub fn revoke(&mut self, peer: &Authority) -> io::Result<()> {
        let binding = Binding::from(peer);
        let mut next = self.state.clone();
        next.records.retain(|record| record.peer != binding);
        if next.records.len() == self.state.records.len() {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.replace(next)
    }

    /// The transport must verify the remote key before supplying the peer.
    pub fn authenticate(&self, peer: &Authority, token: &[u8; 32]) -> Option<Session> {
        let record = self.record(peer)?;
        let digest: [u8; 32] = Sha256::digest(token).into();
        bool::from(record.token_sha256.ct_eq(&digest)).then(|| Session {
            instance: Arc::clone(&self.instance),
            peer: peer.clone(),
            enrollment: record.enrollment,
        })
    }

    fn record(&self, peer: &Authority) -> Option<&Record> {
        if !self.healthy {
            return None;
        }
        let binding = Binding::from(peer);
        self.state.records.iter().find(|item| item.peer == binding)
    }

    pub fn current(&self, session: &Session) -> bool {
        Arc::ptr_eq(&self.instance, &session.instance)
            && self
                .record(&session.peer)
                .is_some_and(|item| item.enrollment == session.enrollment)
    }

    /// Check current enrollment and local policy together. The caller holds
    /// both guards through acceptance and resolves all grants locally.
    pub fn receive(
        &self,
        session: &Session,
        policy: &Policy,
        attempt: &Attempt<'_>,
    ) -> Result<Delivery, Denial> {
        if !self.current(session)
            || session.enrollment != policy.enrollment
            || attempt.route.from != session.peer
            || Binding::from(&attempt.route.to) != self.state.local
        {
            return Err(Denial::UnboundRoute);
        }
        policy.admit(attempt)
    }
}
