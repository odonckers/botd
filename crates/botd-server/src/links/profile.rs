//! Opt-in, startup-only configuration for one enrolled receiver route.
//! Opening reads local files and takes locks. It never enrolls or listens.
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read as _};
use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use botd_domain::Hops;
use botd_domain::federation::{Actor, Authority, Grant, Policy, Route, Subject};
use rustix::fs::{Mode, OFlags, open, openat};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::decisions::Decisions;
use super::transport::{Endpoint, Remote};
use super::{Binding, Grants, Ingress, Registry, Version, invalid, private};

const LIMIT: u64 = 1024 * 1024;

pub(super) fn read(directory: &File, name: &str) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(openat(directory, name, flags, Mode::empty())?);
    private(&file, false)?;
    if file.metadata()?.mode() & 0o7777 != 0o600 {
        return Err(invalid("receiver files require mode 0600"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(invalid("empty or oversized receiver file"));
    }
    Ok(bytes)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    listen: SocketAddr,
    local: Binding,
    sender: Binding,
    enrollment: Uuid,
    revision: NonZeroU64,
    max_hops: u32,
    eligible: Vec<Actor>,
    bot: Vec<Grant>,
}

impl Settings {
    fn load(directory: &File, config: &botd_config::Config) -> io::Result<Self> {
        let settings: Self = strict(directory, "receiver.json")?;
        if settings.version != 1
            || !settings.listen.ip().is_loopback()
            || !settings.local.valid()
            || !settings.sender.valid()
            || settings.local.overlaps(&settings.sender)
            || &settings.local.name != crate::info::identity(config).daemon()
        {
            return Err(invalid("invalid receiver profile or local identity"));
        }
        let mut principals = HashSet::new();
        let mut addresses = HashSet::new();
        for actor in &settings.eligible {
            let id = match actor.principal.subject {
                Subject::Person(id) => id,
                Subject::Bot(bot) => bot.as_uuid(),
            };
            if id.is_nil()
                || actor.address.is_daemon()
                || ![&settings.local, &settings.sender].iter().any(|binding| {
                    binding.issuer == actor.principal.issuer
                        && &binding.name == actor.address.daemon_name()
                })
                || !principals.insert((
                    actor.principal.issuer,
                    std::mem::discriminant(&actor.principal.subject),
                    id,
                ))
                || !addresses.insert(&actor.address)
            {
                return Err(invalid("invalid or ambiguous receiver identity"));
            }
        }
        Ok(settings)
    }
}

pub(super) fn endpoint(directory: &File, local: &Binding) -> io::Result<Endpoint> {
    key_pair(directory, local, "receiver.der", "receiver.pk8")
}

pub(super) fn key_pair(
    directory: &File,
    local: &Binding,
    cert_file: &str,
    key_file: &str,
) -> io::Result<Endpoint> {
    let cert = CertificateDer::from(read(directory, cert_file)?);
    let key = PrivateKeyDer::try_from(read(directory, key_file)?)
        .map_err(|_| invalid("invalid peer private key"))?;
    if !matches!(key, PrivateKeyDer::Pkcs8(_)) {
        return Err(invalid("peer key must be PKCS#8 DER"));
    }
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    CertifiedKey::from_der(vec![cert.clone()], key.clone_key(), &provider)
        .and_then(|pair| pair.keys_match())
        .map_err(|_| invalid("peer certificate and key do not match"))?;
    Endpoint::new(local.authority(), cert, key)
        .map_err(|_| invalid("invalid peer certificate or binding"))
}

/// Holds the registry and journal locks until attached or dropped.
pub struct ReceiverProfile {
    listen: SocketAddr,
    endpoint: Endpoint,
    sender: Remote,
    links: Registry,
    policy: Policy,
    journal: Decisions,
}

impl ReceiverProfile {
    /// Load the static receiver configuration from an owner-controlled path.
    pub fn open(directory: &Path, config: &botd_config::Config) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        let root = File::from(open(directory, flags, Mode::empty())?);
        private(&root, true)?;
        let metadata = root.metadata()?;
        if metadata.mode() & 0o7777 != 0o700 {
            return Err(invalid("receiver directory requires mode 0700"));
        }
        let settings = Settings::load(&root, config)?;
        let route = Route {
            from: settings.sender.authority(),
            to: settings.local.authority(),
        };
        let links = Registry::open(directory, &route.to)?;
        let locked = links.directory.metadata()?;
        if (metadata.dev(), metadata.ino()) != (locked.dev(), locked.ino()) {
            return Err(invalid("receiver directory changed during startup"));
        }
        let (current, grants) = links
            .grants(&route.from)
            .ok_or_else(|| invalid("receiver sender is not enrolled"))?;
        let expected = Version {
            enrollment: settings.enrollment,
            revision: settings.revision,
        };
        if current != expected {
            return Err(invalid("stale receiver enrollment or grant revision"));
        }
        let bot = Grants {
            revision: current.revision,
            entries: settings.bot,
        };
        bot.validate(&route)?;
        let endpoint = endpoint(&root, &settings.local)?;
        let sender = Remote::new(route.from.clone(), read(&root, "sender.der")?.into())
            .map_err(|_| invalid("invalid sender certificate or binding"))?;
        let journal = Decisions::open_child(&root, &route.to)?;
        let policy = Policy {
            route,
            enrollment: current.enrollment,
            revision: current.revision,
            generation: Uuid::now_v7(),
            max_hops: Hops::new(settings.max_hops),
            eligible: settings.eligible,
            link: grants.to_vec(),
            bot: bot.entries,
        };
        Ok(Self {
            listen: settings.listen,
            endpoint,
            sender,
            links,
            policy,
            journal,
        })
    }

    /// Attach before serving. Discard the server if listener startup fails.
    pub async fn attach(self, server: &mut crate::Server) -> io::Result<Ingress> {
        let desk = server.peer_reviews(self.journal)?;
        let links = Arc::new(Mutex::new(self.links));
        desk.attach_receiver(&links, &self.policy)?;
        Ingress::bind(
            self.listen,
            self.endpoint,
            self.sender,
            links,
            Arc::new(Mutex::new(self.policy)),
            desk,
        )
        .await
    }
}

/// A locked snapshot of the proposed replacement. The reviewed entries
/// cannot change if the external proposal file is edited during the prompt.
pub struct GrantChange {
    registry: Registry,
    sender: Authority,
    version: Version,
    entries: Vec<Grant>,
}

impl GrantChange {
    pub fn open(
        directory: &Path,
        expected: &Authority,
        sender: &Authority,
        version: Version,
    ) -> io::Result<Self> {
        let registry = super::enrollment::registry(directory, expected)?;
        if registry.version(sender) != Some(version) {
            return Err(invalid("stale peer enrollment or grant revision"));
        }
        let entries: Vec<Grant> = strict(&registry.directory, "grants.json")?;
        let grants = Grants {
            revision: version.revision,
            entries,
        };
        grants.validate(&Route {
            from: sender.clone(),
            to: expected.clone(),
        })?;
        Ok(Self {
            registry,
            sender: sender.clone(),
            version,
            entries: grants.entries,
        })
    }

    pub fn entries(&self) -> &[Grant] {
        &self.entries
    }

    pub fn apply(mut self) -> io::Result<Version> {
        self.registry
            .replace_grants(&self.sender, self.version, self.entries)
    }
}

pub(super) fn strict<T: serde::de::DeserializeOwned + Serialize>(
    root: &File,
    name: &str,
) -> io::Result<T> {
    decode(&read(root, name)?)
}

pub(super) fn decode<T: serde::de::DeserializeOwned + Serialize>(bytes: &[u8]) -> io::Result<T> {
    let malformed = |_| invalid("invalid peer profile document");
    let parsed: T = serde_json::from_slice(bytes).map_err(malformed)?;
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(malformed)?;
    if serde_json::to_value(&parsed).map_err(malformed)? != value {
        return Err(invalid("expected named peer profile fields"));
    }
    Ok(parsed)
}
