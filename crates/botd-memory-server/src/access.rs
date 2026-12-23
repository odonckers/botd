//! Per-request authentication for an explicitly scoped Unix listener.
use crate::memory::Mind;
use crate::{ApiError, Call, Code};
use hyper::HeaderMap;
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

const LIMIT: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    version: u8,
    grants: Vec<Grant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    agent: String,
    token_sha256: String,
    expires: u64,
    calls: Vec<String>,
}

fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Policy {
    // Parse a complete snapshot from one descriptor, never a mix of revisions.
    pub(crate) fn read(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = File::from(open(path, flags, Mode::empty()).ok()?);
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.nlink() != 1
            || meta.mode() & 0o7777 != 0o600
            || meta.len() > LIMIT
        {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT || bytes.is_empty() {
            return None;
        }
        // Reject positional structs even though Serde accepts arrays for
        // them. Typed decoding also rejects duplicate field names.
        let policy: Self = serde_json::from_slice(&bytes).ok()?;
        let shape: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        if !shape
            .get("grants")?
            .as_array()?
            .iter()
            .all(serde_json::Value::is_object)
        {
            return None;
        }
        let mut agents = HashSet::new();
        let mut hashes = HashSet::new();
        if policy.version != 1 {
            return None;
        }
        for grant in &policy.grants {
            let mut calls = HashSet::new();
            if Mind::parse(&grant.agent)?.is_person()
                || !agents.insert(&grant.agent)
                || !hex(&grant.token_sha256)
                || !hashes.insert(&grant.token_sha256)
                || grant.calls.iter().any(|call| {
                    !calls.insert(call)
                        || !(matches!(call.as_str(), "remember" | "prime_with_person")
                            || Call::ALL.iter().any(|op| op.name() == call))
                })
            {
                return None;
            }
        }
        Some(policy)
    }
}

pub(crate) fn denied() -> ApiError {
    ApiError::new(Code::Forbidden, "Memory access denied.")
}

/// A request proof contains no bearer material.
pub(crate) struct Proof {
    agent: String,
    digest: String,
}

impl Proof {
    pub(crate) fn parse(headers: &HeaderMap) -> Option<Self> {
        let mut agents = headers.get_all("memory-agent").iter();
        let agent = Mind::parse(agents.next()?.to_str().ok()?)?;
        let mut auth = headers.get_all("authorization").iter();
        let token = auth.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
        if agents.next().is_some() || auth.next().is_some() || agent.is_person() || !hex(token) {
            return None;
        }
        Some(Self {
            agent: agent.as_str().to_owned(),
            digest: format!("{:x}", Sha256::digest(token.as_bytes())),
        })
    }

    pub(crate) fn authenticate(&self, path: &Path) -> Option<Permit> {
        let grant = Policy::read(path)?
            .grants
            .into_iter()
            .find(|g| g.agent == self.agent)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis();
        (now < u128::from(grant.expires)
            && bool::from(self.digest.as_bytes().ct_eq(grant.token_sha256.as_bytes())))
        .then_some(Permit(grant))
    }
}

pub(crate) struct Permit(Grant);

impl Permit {
    pub(crate) fn check(&self, call: &str, query: &[(String, String)]) -> Result<(), ApiError> {
        let mut targets = query.iter().filter(|(key, _)| key == "mind");
        let own = targets.next().is_none_or(|(_, name)| name == &self.0.agent)
            && targets.next().is_none();
        let allowed = own && self.0.calls.iter().any(|c| c == call);
        eprintln!(
            "memory agent={} call={call} allowed={allowed}",
            self.0.agent
        );
        if allowed { Ok(()) } else { Err(denied()) }
    }
}
