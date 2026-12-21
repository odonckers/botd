//! Optional offline discovery records. No network access, credentials or
//! changes to paired routes. See docs/specs/wire/contacts.md.

use serde::{Deserialize, Serialize};

/// A transport must enforce the operator-selected audience separately.
#[derive(Clone, Copy, Debug, Default)]
pub enum Scope<'a> {
    #[default]
    Off,
    Private(&'a str),
}

impl Scope<'_> {
    /// Encode a hint for a scoped transport. This never publishes it.
    pub fn offer(self, endpoint: &str, now: u64, expires_at: u64) -> Option<Vec<u8>> {
        if !matches!(self, Self::Private(name) if !name.trim().is_empty())
            || !valid_endpoint(endpoint)
            || !fresh(now, expires_at)
        {
            return None;
        }
        serde_json::to_vec(&Record {
            v: 1,
            endpoint: endpoint.into(),
            expires_at,
        })
        .ok()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    v: u8,
    endpoint: String,
    expires_at: u64,
}

/// An untrusted endpoint. Display only until the user chooses to pair or
/// verify an existing binding. Recheck expiry before that choice.
pub struct Candidate(Record);

impl Candidate {
    pub fn endpoint(&self) -> &str {
        &self.0.endpoint
    }

    pub fn expires_at(&self) -> u64 {
        self.0.expires_at
    }

    pub fn valid_at(&self, now: u64) -> bool {
        fresh(now, self.expires_at())
    }
}

/// Parse one hint from an opted-in source. Times are Unix milliseconds.
pub fn receive(bytes: &[u8], now: u64) -> Option<Candidate> {
    if bytes.len() > 512 || bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let record: Record = serde_json::from_slice(bytes).ok()?;
    (record.v == 1 && fresh(now, record.expires_at) && valid_endpoint(&record.endpoint))
        .then_some(Candidate(record))
}

fn fresh(now: u64, expiry: u64) -> bool {
    matches!(expiry.checked_sub(now), Some(1..=120_000))
}

fn valid_endpoint(endpoint: &str) -> bool {
    let Some((host, port)) = endpoint.rsplit_once(':') else {
        return false;
    };
    host.len() <= 253
        && host
            .rsplit_once('.')
            .is_some_and(|(_, last)| last.starts_with(|c: char| c.is_ascii_lowercase()))
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && !port.starts_with(['0', '+'])
        && port.parse::<u16>().is_ok()
}
