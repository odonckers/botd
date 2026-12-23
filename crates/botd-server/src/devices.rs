//! The devices paired over TCP: pairing codes, the owner-only registry of
//! token hashes, authenticating a hello, and closing a revoked device's
//! connections.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use botd_domain::{Address, BotId, DeviceName, Timestamp};
use botd_protocol::pairing::{self, CODE_ALPHABET, CODE_LENGTH, Fingerprint, Side};
use botd_protocol::{
    ClientHello, DeviceInfo, DeviceRole, DeviceToken, ErrorCode, Paired, PairingCode, TaskProposal,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::hub::ConnId;

mod proposals;

/// How long a pairing code works.
pub(crate) const CODE_LIFETIME: Duration = Duration::from_mins(5);
/// How many failed proofs one address may make in a code's lifetime before
/// its pairing hellos are refused unread.
const PEER_FAILURES: u32 = 10;
/// How many failed proofs, from any addresses, void every open code. With
/// 80-bit codes, this many guesses find one with a chance below 1 in 10^21.
const MAX_FAILURES: u32 = 1000;
/// How long a refused hello waits before it is answered.
pub(crate) const REFUSAL_DELAY: Duration = Duration::from_secs(1);

/// What a hello on TCP authenticated as.
pub(crate) struct Authenticated {
    pub(crate) device: DeviceName,
    pub(crate) role: DeviceRole,
    /// Set when the hello paired the device.
    pub(crate) paired: Option<Paired>,
}

/// The TCP side of the server: its certificate's fingerprint and where it
/// listens. Absent when `[server] listen` is empty.
#[derive(Clone)]
pub(crate) struct Listening {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) addresses: Vec<String>,
}

/// The paired devices and the open codes. One per server.
pub(crate) struct Devices {
    path: PathBuf,
    member: Address,
    daemon: String,
    /// How long a code works: [`CODE_LIFETIME`], shorter in tests.
    lifetime: Duration,
    state: Registry,
    sync_parent: fn(&Path) -> std::io::Result<()>,
}

/// Every device and proposal operation goes through the same gate. Check
/// after taking the lock so queued operations see a preceding sync failure.
struct Registry(Mutex<State>);

impl Registry {
    fn lock(&self) -> Result<MutexGuard<'_, State>, Refusal> {
        let unavailable = || internal("device registry unavailable until restart".into());
        let guard = self.0.lock().map_err(|_| unavailable())?;
        if guard.uncertain.is_some() {
            return Err(unavailable());
        }
        Ok(guard)
    }
}

struct State {
    /// Last renamed snapshot if its durability could not be confirmed.
    /// No caller may observe or write back its rolled-back working copy.
    uncertain: Option<File>,
    records: BTreeMap<DeviceName, Record>,
    proposals: Vec<TaskProposal>,
    /// A `last_seen` changed since the file was written.
    unsaved: bool,
    /// Kept in memory only: a restart voids every open code.
    codes: Vec<Code>,
    /// Failed proofs since the last code was made.
    failures: u32,
    /// Failed proofs by source, each counted from its first failure.
    strikes: HashMap<Source, (u32, Instant)>,
    default_role: DeviceRole,
    listening: Option<Listening>,
    /// Each device's open connections, with what closes them.
    live: HashMap<DeviceName, Vec<(ConnId, Arc<Notify>)>>,
}

/// A paired device, as the registry file holds it.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    device: DeviceName,
    label: String,
    member: Address,
    role: DeviceRole,
    /// The SHA-256 of the token, as lowercase hex. Never the token.
    token_sha256: String,
    paired_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guest: Option<Guest>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guest {
    person: String,
    bots: Vec<BotId>,
    expires_at: Timestamp,
}

fn stable(id: Uuid) -> bool {
    id.get_variant() == uuid::Variant::RFC4122 && matches!(id.get_version_num(), 4 | 7)
}

impl Guest {
    fn member(&self, owner: &Address) -> Result<Address, String> {
        let person = Uuid::parse_str(&self.person).map_err(|_| "invalid guest UUID")?;
        if !stable(person) || person.to_string() != self.person {
            return Err("expected a canonical version 4 or 7 guest UUID".into());
        }
        let mut ids = HashSet::new();
        if !(1..=64).contains(&self.bots.len())
            || self
                .bots
                .iter()
                .any(|bot| !stable(bot.as_uuid()) || bot.as_uuid() == person || !ids.insert(*bot))
        {
            return Err(
                "expected 1 to 64 distinct stable bot UUIDs separate from the guest".into(),
            );
        }
        let address = Address::new(&format!("guest-{person}"), owner.daemon_name())?;
        if &address == owner {
            return Err("guest address matches the owner".into());
        }
        Ok(address)
    }

    fn active(&self, now: Timestamp) -> bool {
        now.0 > 0 && now < self.expires_at
    }
}

impl Record {
    fn active(&self, now: Timestamp) -> bool {
        match &self.guest {
            Some(guest) => {
                self.role == DeviceRole::Guest && guest.active(now) && now >= self.paired_at
            }
            None => self.role != DeviceRole::Guest,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    devices: Vec<Record>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proposals: Vec<TaskProposal>,
}

struct Code {
    /// Normalized.
    normal: String,
    role: DeviceRole,
    label: Option<String>,
    expires: Instant,
    guest: Option<Guest>,
}

impl Code {
    fn active(&self, now: Instant, wall: Timestamp) -> bool {
        self.expires > now && self.guest.as_ref().is_none_or(|g| g.active(wall))
    }
}

/// Why a request about devices failed.
pub(crate) type Refusal = (ErrorCode, String);

/// Where failed proofs are counted from: an IPv4 address, or an IPv6 /64,
/// which one host usually holds whole.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Source(IpAddr);

impl Source {
    fn of(ip: IpAddr) -> Self {
        Self(match ip.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & !u128::from(u64::MAX)).into()),
            v4 @ IpAddr::V4(_) => v4,
        })
    }
}

/// A TCP connection's hello: who sent it and what closes the connection
/// once it authenticated.
pub(crate) struct Caller {
    pub(crate) from: IpAddr,
    pub(crate) conn: ConnId,
    pub(crate) close: Arc<Notify>,
}

/// What a hello's credential matched.
enum Matched {
    Device(DeviceName),
    /// The open code at this index.
    Code(usize),
}

impl Devices {
    /// The registry in `path`, empty when the file is missing. A file that
    /// others may read is refused.
    pub(crate) fn open(
        path: PathBuf,
        member: Address,
        daemon: String,
        default_role: DeviceRole,
    ) -> Result<Self, String> {
        if default_role == DeviceRole::Guest {
            return Err("guest cannot be the default device role".into());
        }
        let mut records = BTreeMap::new();
        let mut tokens = HashSet::new();
        let file = read(&path)?;
        for record in file.devices {
            if record.device.is_local()
                || !record.active(record.paired_at)
                || record
                    .guest
                    .as_ref()
                    .is_some_and(|g| g.member(&member).as_ref().ok() != Some(&record.member))
                || record.token_sha256.len() != 64
                || !record
                    .token_sha256
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                || !tokens.insert(record.token_sha256.clone())
                || records.insert(record.device.clone(), record).is_some()
            {
                return Err("invalid or duplicate device record".into());
            }
        }
        proposals::validate(&file.proposals, &records)?;
        Ok(Self {
            path,
            member,
            daemon,
            lifetime: CODE_LIFETIME,
            sync_parent: crate::tls::sync_parent,
            state: Registry(Mutex::new(State {
                uncertain: None,
                records,
                proposals: file.proposals,
                unsaved: false,
                codes: Vec::new(),
                failures: 0,
                strikes: HashMap::new(),
                default_role,
                listening: None,
                live: HashMap::new(),
            })),
        })
    }

    #[cfg(test)]
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Records that the server listens with this certificate.
    pub(crate) fn listen(&self, listening: Listening) {
        if let Ok(mut state) = self.state.lock() {
            state.listening = Some(listening);
        }
    }

    /// The role a code gets when its request names none.
    pub(crate) fn set_default_role(&self, role: DeviceRole) {
        if let Ok(mut state) = self.state.lock() {
            state.default_role = role;
        }
    }

    /// Makes a one-time code.
    pub(crate) fn create_code(
        &self,
        role: Option<DeviceRole>,
        label: Option<String>,
    ) -> Result<PairingCode, Refusal> {
        self.issue(role, label, None)
    }

    pub(crate) fn create_guest_code(
        &self,
        person: String,
        bots: Vec<BotId>,
        expires_at: Timestamp,
        label: Option<String>,
    ) -> Result<PairingCode, Refusal> {
        self.issue(
            Some(DeviceRole::Guest),
            label,
            Some(Guest {
                person,
                bots,
                expires_at,
            }),
        )
    }

    /// A device name can be reused after revocation. Resolve only a live connection.
    pub(crate) fn guest_bots(&self, conn: ConnId) -> Option<Vec<BotId>> {
        let state = self.state.lock().ok()?;
        let record = state.live_guest(conn, Timestamp(now_ms()))?;
        Some(record.guest.as_ref()?.bots.clone())
    }

    fn issue(
        &self,
        role: Option<DeviceRole>,
        label: Option<String>,
        guest: Option<Guest>,
    ) -> Result<PairingCode, Refusal> {
        let mut state = self.state.lock()?;
        let role = role.unwrap_or(state.default_role);
        if (role == DeviceRole::Guest) != guest.is_some() {
            return Err((
                ErrorCode::Forbidden,
                "guest devices require a dedicated invitation".into(),
            ));
        }
        let member = match &guest {
            Some(g) => g
                .member(&self.member)
                .map_err(|message| (ErrorCode::Malformed, message))?,
            None => self.member.clone(),
        };
        let Some(listening) = state.listening.clone() else {
            return Err((
                ErrorCode::NotListening,
                "this server has no TCP listener: set `[server] listen` and restart it".to_owned(),
            ));
        };
        let raw = random_code().map_err(internal)?;
        let now = Instant::now();
        let wall = Timestamp(now_ms());
        let mut expires_at = Timestamp(
            wall.0
                .saturating_add(i64::try_from(self.lifetime.as_millis()).unwrap_or(0)),
        );
        if let Some(g) = &guest {
            if !g.active(wall) {
                return Err((
                    ErrorCode::Malformed,
                    "guest access must expire in the future".into(),
                ));
            }
            expires_at = expires_at.min(g.expires_at);
        }
        state.codes.retain(|c| c.active(now, wall));
        state.codes.push(Code {
            normal: raw.clone(),
            role,
            label: label.filter(|l| !l.trim().is_empty()),
            expires: now + self.lifetime,
            guest,
        });
        state.failures = 0;
        Ok(PairingCode {
            code: pairing::show_code(&raw),
            fingerprint: listening.fingerprint.to_string(),
            addresses: listening.addresses,
            role,
            expires_at,
            notice: notice(role, &member, &self.daemon),
        })
    }

    /// Authenticates a hello on TCP: a device's token, or a pairing proof
    /// for the certificate `fingerprint`, which uses up the code. Under the
    /// same lock it records the connection, so a revoke that follows closes
    /// it. The caller waits before it answers a refusal.
    pub(crate) fn authenticate(
        &self,
        hello: &ClientHello,
        fingerprint: &Fingerprint,
        caller: Caller,
    ) -> Result<Authenticated, Refusal> {
        let mut guard = self.state.lock().map_err(|_| unauthenticated())?;
        let state = &mut *guard;
        let matched = self.check(state, hello, fingerprint, caller.from)?;
        let authenticated = match matched {
            Matched::Device(device) => {
                let record = state.records.get_mut(&device).ok_or_else(unauthenticated)?;
                // Written at most once a minute, by `flush`.
                record.last_seen = Some(Timestamp(now_ms()));
                state.unsaved = true;
                Authenticated {
                    role: record.role,
                    device,
                    paired: None,
                }
            }
            Matched::Code(at) => {
                let pair = hello.pair.as_ref().ok_or_else(unauthenticated)?;
                self.pair(state, at, pair.name.as_deref(), fingerprint)?
            }
        };
        // The invitation can expire while its device record is being synced.
        if authenticated.role == DeviceRole::Guest
            && !state.records[&authenticated.device].active(Timestamp(now_ms()))
        {
            return Err(unauthenticated());
        }
        state
            .live
            .entry(authenticated.device.clone())
            .or_default()
            .push((caller.conn, caller.close));
        Ok(authenticated)
    }

    /// Whether a hello would authenticate, without using up its code or
    /// recording anything but a failure: for a hello the server answers
    /// only with the protocol versions.
    pub(crate) fn recognizes(
        &self,
        hello: &ClientHello,
        fingerprint: &Fingerprint,
        from: IpAddr,
    ) -> Result<(), Refusal> {
        let mut state = self.state.lock().map_err(|_| unauthenticated())?;
        self.check(&mut state, hello, fingerprint, from).map(drop)
    }

    fn check(
        &self,
        state: &mut State,
        hello: &ClientHello,
        fingerprint: &Fingerprint,
        from: IpAddr,
    ) -> Result<Matched, Refusal> {
        match (&hello.token, &hello.pair) {
            (Some(token), None) => {
                let hash = sha256_hex(token.0.as_bytes());
                // Every record is compared, each in constant time.
                let mut found = None;
                for record in state.records.values() {
                    if bool::from(record.token_sha256.as_bytes().ct_eq(hash.as_bytes())) {
                        found = Some(record.device.clone());
                    }
                }
                found
                    .filter(|device| state.records[device].active(Timestamp(now_ms())))
                    .map(Matched::Device)
                    .ok_or_else(unauthenticated)
            }
            (None, Some(pair)) => self
                .find_code(state, &pair.proof, fingerprint, Source::of(from))
                .map(Matched::Code),
            _ => Err(unauthenticated()),
        }
    }

    /// The open code `proof` was made from. A source with too many failures
    /// is refused before its proof is tried.
    fn find_code(
        &self,
        state: &mut State,
        proof: &str,
        fingerprint: &Fingerprint,
        source: Source,
    ) -> Result<usize, Refusal> {
        let invalid = || {
            (
                ErrorCode::InvalidCode,
                "the pairing code is wrong, used or expired: make a new one with `botd pair`"
                    .to_owned(),
            )
        };
        let now = Instant::now();
        let wall = Timestamp(now_ms());
        state.codes.retain(|c| c.active(now, wall));
        state
            .strikes
            .retain(|_, (_, since)| now.duration_since(*since) < self.lifetime);
        if state
            .strikes
            .get(&source)
            .is_some_and(|(n, _)| *n >= PEER_FAILURES)
        {
            return Err(invalid());
        }
        if let Some(at) = state
            .codes
            .iter()
            .position(|c| pairing::verify(&c.normal, fingerprint, Side::Client, proof))
        {
            return Ok(at);
        }
        state.strikes.entry(source).or_insert((0, now)).0 += 1;
        state.failures += 1;
        if state.failures >= MAX_FAILURES {
            tracing::warn!("{MAX_FAILURES} failed pairing attempts: every open code is void");
            state.codes.clear();
            state.failures = 0;
        }
        Err(invalid())
    }

    /// Uses up the open code at `at` and records a device for it.
    fn pair(
        &self,
        state: &mut State,
        at: usize,
        name: Option<&str>,
        fingerprint: &Fingerprint,
    ) -> Result<Authenticated, Refusal> {
        let code = state.codes.remove(at);
        let label = code
            .label
            .clone()
            .or_else(|| name.map(str::to_owned))
            .unwrap_or_else(|| "device".to_owned());
        let device = unique_name(&state.records, &label);
        let token = random_token().map_err(internal)?;
        let member = match &code.guest {
            Some(g) => g.member(&self.member).map_err(internal)?,
            None => self.member.clone(),
        };
        let paired_at = Timestamp(now_ms());
        if !code.active(Instant::now(), paired_at) {
            return Err((ErrorCode::InvalidCode, "the pairing code expired".into()));
        }
        state.records.insert(
            device.clone(),
            Record {
                device: device.clone(),
                label,
                member,
                role: code.role,
                guest: code.guest,
                token_sha256: sha256_hex(token.0.as_bytes()),
                paired_at,
                last_seen: None,
            },
        );
        if let Err(e) = self.save(state) {
            state.records.remove(&device);
            return Err(internal(e));
        }
        tracing::info!(%device, role = ?code.role, "a device paired");
        Ok(Authenticated {
            device: device.clone(),
            role: code.role,
            paired: Some(Paired {
                device,
                token,
                proof: pairing::proof(&code.normal, fingerprint, Side::Server),
            }),
        })
    }

    /// Each paired device.
    pub(crate) fn try_list(&self) -> Result<Vec<DeviceInfo>, Refusal> {
        let state = self.state.lock()?;
        Ok(state
            .records
            .values()
            .map(|r| DeviceInfo {
                device: r.device.clone(),
                label: r.label.clone(),
                member: r.member.clone(),
                role: r.role,
                paired_at: r.paired_at,
                last_seen: r.last_seen,
                connections: state
                    .live
                    .get(&r.device)
                    .map_or(0, |v| u32::try_from(v.len()).unwrap_or(u32::MAX)),
            })
            .collect())
    }

    /// Forgets `device` and closes its open connections, answering how many.
    pub(crate) fn revoke(&self, device: &DeviceName) -> Result<u32, Refusal> {
        let mut state = self.state.lock()?;
        let Some(record) = state.records.remove(device) else {
            return Err((
                ErrorCode::NoSuchDevice,
                format!("no paired device is called `{device}`"),
            ));
        };
        let changed = proposals::revoke_device(&mut state.proposals, device);
        if let Err(e) = self.save(&mut state) {
            for index in changed {
                state.proposals[index].revoked_at = None;
            }
            state.records.insert(device.clone(), record);
            return Err(internal(e));
        }
        let live = state.live.remove(device).unwrap_or_default();
        for (_, close) in &live {
            close.notify_one();
        }
        tracing::info!(%device, closed = live.len(), "a device was revoked");
        Ok(u32::try_from(live.len()).unwrap_or(u32::MAX))
    }

    /// Forgets a connection that ended, whichever device it was.
    pub(crate) fn detach(&self, conn: ConnId) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.live.retain(|_, live| {
            live.retain(|(c, _)| *c != conn);
            !live.is_empty()
        });
    }

    /// Writes when each device was last seen, if that changed since the
    /// file was last written. It blocks on the disk.
    pub(crate) fn flush(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !state.unsaved {
            return;
        }
        if let Err(e) = self.save(&mut state) {
            tracing::warn!("recording when devices were last seen: {e}");
        }
    }

    fn save(&self, state: &mut State) -> Result<(), String> {
        if state.uncertain.is_some() {
            return Err("device registry unavailable until restart".into());
        }
        let file = File {
            devices: state.records.values().cloned().collect(),
            proposals: state.proposals.clone(),
        };
        let mut text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        text.push('\n');
        if let Some(dir) = self.path.parent() {
            crate::private_dir(dir).map_err(|e| e.to_string())?;
        }
        crate::tls::write(&self.path, text.as_bytes(), 0o600).map_err(|e| e.to_string())?;
        if let Err(error) = (self.sync_parent)(&self.path) {
            state.uncertain = Some(file);
            state.codes.clear();
            for (_, close) in state.live.drain().flat_map(|(_, live)| live) {
                close.notify_one();
            }
            tracing::error!(%error, "device registry rename durability uncertain, restart required");
            return Err(
                "device registry persistence uncertain, restart and inspect before proceeding"
                    .into(),
            );
        }
        state.unsaved = false;
        Ok(())
    }
}

/// The registry file, empty when it is missing. It must belong to the
/// server's user and be readable by no one else.
fn read(path: &Path) -> Result<File, String> {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;
    let shown = path.display();
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(File::default()),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let meta = file.metadata().map_err(|e| format!("{shown}: {e}"))?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} must be yours and readable only by you; fix it with `chmod 600 {shown}`"
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|e| format!("{shown}: {e}"))?;
    // Re-establish the directory barrier after an interrupted or uncertain
    // write before allowing any persisted credential or claim to be used.
    crate::tls::sync_parent(path).map_err(|e| format!("syncing registry directory: {e}"))?;
    // A malformed proposal may contain private text even in a serde error.
    serde_json::from_str(&text)
        .map_err(|e| format!("{shown}: invalid registry at line {}", e.line()))
}

/// What the person making a code is told about the device it pairs.
fn notice(role: DeviceRole, member: &Address, daemon: &str) -> String {
    match role {
        DeviceRole::Guest => format!(
            "This invitation lets {member} discover only selected bots on {daemon} until access expires."
        ),
        DeviceRole::Operator => format!(
            "A device paired with this code is an operator: it acts as {member} on {daemon} with \
             full control. It can change settings, run work as the daemon's user, and pair other \
             devices, on this daemon's harness accounts and inference keys. Pair it only for \
             {member}'s own use. For read-only access, such as a child's tablet, make an observer \
             code instead (`botd pair --role observer`)."
        ),
        DeviceRole::Observer => format!(
            "A device paired with this code is an observer: it can read what {daemon} shows \
             {member}, and change nothing."
        ),
    }
}

pub(crate) fn unauthenticated() -> Refusal {
    (
        ErrorCode::Unauthenticated,
        "this device is not paired with the server, or was revoked: pair it again".to_owned(),
    )
}

/// A device name from `label` that no device has, and never `local`.
fn unique_name(records: &BTreeMap<DeviceName, Record>, label: &str) -> DeviceName {
    let base = DeviceName::tidied(label);
    let taken = |name: &DeviceName| name.is_local() || records.contains_key(name);
    if !taken(&base) {
        return base;
    }
    let stem: String = base.as_str().chars().take(56).collect();
    (2..=u32::MAX)
        .map(|n| DeviceName::tidied(&format!("{stem}-{n}")))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

fn random_code() -> Result<String, String> {
    let mut bytes = [0u8; CODE_LENGTH];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    // 256 is a multiple of 32, so each character is uniform.
    Ok(bytes
        .iter()
        .map(|b| char::from(CODE_ALPHABET[usize::from(b % 32)]))
        .collect())
}

fn random_token() -> Result<DeviceToken, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let mut token = String::from("bdt_");
    for byte in bytes {
        let _ = write!(token, "{byte:02x}");
    }
    Ok(DeviceToken(token))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn internal(e: String) -> Refusal {
    (ErrorCode::Internal, e)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use botd_domain::DaemonName;
    use botd_protocol::PairRequest;

    use super::*;

    fn devices(dir: &Path) -> Devices {
        let daemon = DaemonName::tidied("nas");
        let devices = Devices::open(
            dir.join("server/devices.json"),
            Address::new("owen", &daemon).unwrap(),
            "nas".to_owned(),
            DeviceRole::Operator,
        )
        .unwrap();
        devices.listen(Listening {
            fingerprint: Fingerprint::of(b"cert"),
            addresses: vec!["127.0.0.1:7443".to_owned()],
        });
        devices
    }

    fn hello(token: Option<DeviceToken>, pair: Option<PairRequest>) -> ClientHello {
        ClientHello {
            protocol: 1,
            client: "test".to_owned(),
            token,
            pair,
        }
    }

    fn from(ip: &str) -> Caller {
        Caller {
            from: ip.parse().unwrap(),
            conn: 0,
            close: Arc::new(Notify::new()),
        }
    }

    fn phone() -> Caller {
        from("100.64.0.2")
    }

    fn proof(code: &str, fingerprint: &Fingerprint) -> PairRequest {
        let code = pairing::normalize_code(code).unwrap();
        PairRequest {
            proof: pairing::proof(&code, fingerprint, Side::Client),
            name: Some("Owen's iPhone".to_owned()),
        }
    }

    #[test]
    fn a_code_pairs_once_and_its_token_authenticates_from_then_on() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let code = devices.create_code(None, None).unwrap();
        assert_eq!(code.role, DeviceRole::Operator);
        let paired = devices
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone())
            .unwrap();
        let p = paired.paired.unwrap();
        assert_eq!(p.device.as_str(), "owen-s-iphone");
        let normal = pairing::normalize_code(&code.code).unwrap();
        assert!(pairing::verify(&normal, &fp, Side::Server, &p.proof));
        let again = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone());
        assert_eq!(again.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
        let by_token = devices
            .authenticate(&hello(Some(p.token.clone()), None), &fp, phone())
            .unwrap();
        assert_eq!(by_token.device, p.device);
        // The registry holds the hash, never the token, and is owner-only.
        let path = dir.path().join("server/devices.json");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&p.token.0));
        assert!(text.contains(&sha256_hex(p.token.0.as_bytes())));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A second server reads the same registry.
        let reopened = super::tests::devices(dir.path());
        assert!(
            reopened
                .authenticate(&hello(Some(p.token), None), &fp, phone())
                .is_ok()
        );
    }

    #[test]
    fn a_proof_for_another_certificate_fails_and_ten_failures_shut_out_only_their_address() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let middle = Fingerprint::of(b"someone else's cert");
        let code = devices
            .create_code(Some(DeviceRole::Observer), Some("tablet".into()))
            .unwrap();
        let attacker = || from("2001:db8::1");
        let refused = devices.authenticate(
            &hello(None, Some(proof(&code.code, &middle))),
            &fp,
            attacker(),
        );
        assert_eq!(refused.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
        for _ in 0..9 {
            let wrong = Some(proof("0000-0000-0000-0000", &fp));
            assert!(
                devices
                    .authenticate(&hello(None, wrong), &fp, attacker())
                    .is_err()
            );
        }
        // The same /64 is refused even with the right proof, and nothing is
        // used up.
        let right = || hello(None, Some(proof(&code.code, &fp)));
        let shut = devices.authenticate(&right(), &fp, from("2001:db8::99"));
        assert_eq!(shut.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
        // The owner's phone, elsewhere, still pairs with the open code.
        let paired = devices.authenticate(&right(), &fp, phone()).unwrap();
        assert_eq!(paired.role, DeviceRole::Observer);
    }

    #[test]
    fn a_thousand_failures_from_any_addresses_void_every_open_code() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let code = devices.create_code(None, None).unwrap();
        for n in 0..MAX_FAILURES {
            let wrong = Some(proof("0000-0000-0000-0000", &fp));
            let ip = format!("10.{}.{}.1", n / 256, n % 256);
            assert!(
                devices
                    .authenticate(&hello(None, wrong), &fp, from(&ip))
                    .is_err()
            );
        }
        let late = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone());
        assert_eq!(late.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
    }

    #[test]
    fn last_seen_is_kept_in_memory_until_it_is_flushed() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let code = devices.create_code(None, None).unwrap();
        let token = devices
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone())
            .unwrap()
            .paired
            .unwrap()
            .token;
        let path = dir.path().join("server/devices.json");
        let before = std::fs::read_to_string(&path).unwrap();
        devices
            .authenticate(&hello(Some(token), None), &fp, phone())
            .unwrap();
        assert!(devices.try_list().unwrap()[0].last_seen.is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        devices.flush();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("last_seen")
        );
    }

    #[test]
    fn a_connection_that_authenticates_is_closed_by_a_revoke_that_follows() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let code = devices.create_code(None, None).unwrap();
        let close = Arc::new(Notify::new());
        let caller = Caller {
            close: Arc::clone(&close),
            ..phone()
        };
        let device = devices
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, caller)
            .unwrap()
            .device;
        assert_eq!(devices.revoke(&device), Ok(1));
        // The permit `revoke` left is there to take.
        let closed = close.notified();
        tokio::pin!(closed);
        assert!(closed.as_mut().enable());
    }

    #[test]
    fn the_notice_says_what_an_operator_can_do_and_how_to_pair_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let operator = devices.create_code(None, None).unwrap().notice;
        for words in [
            "change settings",
            "run work as the daemon's user",
            "pair other devices",
            "--role observer",
        ] {
            assert!(operator.contains(words), "{operator}");
        }
        let observer = devices
            .create_code(Some(DeviceRole::Observer), None)
            .unwrap()
            .notice;
        assert!(observer.contains("change nothing"), "{observer}");
    }

    #[test]
    fn a_registry_others_may_read_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        std::fs::write(&path, "{\"devices\":[]}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&path).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read(&path).is_ok());
    }

    #[test]
    fn a_hello_with_no_credential_or_both_is_unauthenticated() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let token = DeviceToken(format!("bdt_{}", "0".repeat(64)));
        for h in [
            hello(None, None),
            hello(Some(token.clone()), None),
            hello(Some(token), Some(proof("0000-0000-0000-0000", &fp))),
        ] {
            let refused = devices.authenticate(&h, &fp, phone());
            assert_eq!(refused.err().map(|e| e.0), Some(ErrorCode::Unauthenticated));
        }
    }

    #[test]
    fn a_code_stops_working_when_it_expires() {
        let dir = tempfile::tempdir().unwrap();
        let mut devices = devices(dir.path());
        devices.lifetime = Duration::from_millis(20);
        let fp = Fingerprint::of(b"cert");
        let code = devices.create_code(None, None).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        let late = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone());
        assert_eq!(late.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
    }

    #[test]
    fn names_are_unique_and_never_local() {
        let records = BTreeMap::new();
        assert_eq!(unique_name(&records, "local").as_str(), "local-2");
        assert_eq!(unique_name(&records, "!!!").as_str(), "device");
    }

    const PERSON: &str = "12345678-1234-4234-abcd-123456789012";
    const BOT: BotId = BotId::from_u128(0x12345678_1234_7234_abcd_123456789013);

    #[test]
    fn only_a_dedicated_invitation_can_issue_a_scoped_guest_code() {
        let dir = tempfile::tempdir().unwrap();
        let registry = devices(dir.path());
        assert!(registry.create_code(Some(DeviceRole::Guest), None).is_err());
        registry.set_default_role(DeviceRole::Guest);
        assert!(registry.create_code(None, None).is_err());
        let deadline = Timestamp(now_ms() + 60_000);
        for (person, bots, end) in [
            (PERSON.to_uppercase(), vec![BOT], deadline),
            (PERSON.replace("-4234", "-5234"), vec![BOT], deadline),
            (PERSON.replace("-abcd", "-0bcd"), vec![BOT], deadline),
            (PERSON.into(), vec![], deadline),
            (PERSON.into(), vec![BOT, BOT], deadline),
            (PERSON.into(), vec![PERSON.parse().unwrap()], deadline),
            (PERSON.into(), vec![BotId::from_u128(1)], deadline),
            (
                PERSON.into(),
                (0..65)
                    .map(|i| BotId::from_u128(BOT.as_uuid().as_u128() + i))
                    .collect(),
                deadline,
            ),
            (PERSON.into(), vec![BOT], Timestamp(now_ms())),
        ] {
            assert!(registry.create_guest_code(person, bots, end, None).is_err());
        }
        assert!(registry.state().codes.is_empty());
    }

    #[test]
    fn a_guest_survives_restart_but_only_a_live_connection_gets_its_grant() {
        let dir = tempfile::tempdir().unwrap();
        let registry = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let deadline = Timestamp(now_ms() + 60_000);
        let code = registry
            .create_guest_code(PERSON.into(), vec![BOT], deadline, None)
            .unwrap();
        assert_eq!(code.role, DeviceRole::Guest);
        assert_eq!(code.expires_at, deadline);
        let paired = registry
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone())
            .unwrap()
            .paired
            .unwrap();
        assert_eq!(
            registry.try_list().unwrap()[0].member.to_string(),
            format!("guest-{PERSON}@nas")
        );
        assert_eq!(registry.guest_bots(0), Some(vec![BOT]));
        registry.detach(0);
        assert_eq!(registry.guest_bots(0), None);
        drop(registry);
        let registry = devices(dir.path());
        assert_eq!(registry.guest_bots(0), None);
        let login = hello(Some(paired.token), None);
        assert_eq!(
            registry.authenticate(&login, &fp, phone()).unwrap().role,
            DeviceRole::Guest
        );
        assert_eq!(registry.guest_bots(0), Some(vec![BOT]));
        assert_eq!(registry.guest_bots(1), None);
        assert_eq!(registry.revoke(&paired.device), Ok(1));
        assert_eq!(registry.guest_bots(0), None);
        assert!(registry.authenticate(&login, &fp, phone()).is_err());
    }

    #[test]
    fn expiry_blocks_proofs_tokens_and_already_connected_guests() {
        let dir = tempfile::tempdir().unwrap();
        let registry = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let invite = || {
            let code = registry
                .create_guest_code(
                    PERSON.into(),
                    vec![BOT],
                    Timestamp(now_ms() + 600_000),
                    None,
                )
                .unwrap();
            assert!(code.expires_at.0 <= now_ms() + 300_000);
            hello(None, Some(proof(&code.code, &fp)))
        };
        let login = invite();
        registry.state().codes[0].guest.as_mut().unwrap().expires_at = Timestamp(now_ms());
        assert!(registry.authenticate(&login, &fp, phone()).is_err());
        let paired = registry
            .authenticate(&invite(), &fp, phone())
            .unwrap()
            .paired
            .unwrap();
        {
            let mut state = registry.state();
            let record = state.records.get_mut(&paired.device).unwrap();
            record.paired_at = Timestamp(1);
            record.guest.as_mut().unwrap().expires_at = Timestamp(now_ms());
            registry.save(&mut state).unwrap();
        }
        assert_eq!(registry.guest_bots(0), None);
        let token = hello(Some(paired.token), None);
        assert!(registry.recognizes(&token, &fp, phone().from).is_err());
        assert!(
            devices(dir.path())
                .authenticate(&token, &fp, phone())
                .is_err()
        );
    }

    #[test]
    fn malformed_guest_records_fail_closed_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let registry = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let code = registry
            .create_guest_code(PERSON.into(), vec![BOT], Timestamp(now_ms() + 60_000), None)
            .unwrap();
        registry
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone())
            .unwrap();
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&registry.path).unwrap()).unwrap();
        for (field, value) in [
            ("member", serde_json::json!("owen@nas")),
            ("role", serde_json::json!("operator")),
            ("guest", serde_json::Value::Null),
        ] {
            let mut bad = data.clone();
            bad["devices"][0][field] = value;
            std::fs::write(&registry.path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(
                Devices::open(
                    registry.path.clone(),
                    registry.member.clone(),
                    registry.daemon.clone(),
                    DeviceRole::Operator
                )
                .is_err()
            );
        }
    }

    mod proposals {
        use super::*;
        use botd_domain::CommandId;

        const COMMAND: CommandId = CommandId::from_u128(0x12345678_1234_7234_abcd_123456789014);
        const OTHER: BotId = BotId::from_u128(0x12345678_1234_7234_abcd_123456789015);

        fn guest(registry: &Devices, conn: ConnId) -> Paired {
            let fp = Fingerprint::of(b"cert");
            let invite = registry
                .create_guest_code(PERSON.into(), vec![BOT], Timestamp(now_ms() + 60_000), None)
                .unwrap();
            registry
                .authenticate(
                    &hello(None, Some(proof(&invite.code, &fp))),
                    &fp,
                    Caller { conn, ..phone() },
                )
                .unwrap()
                .paired
                .unwrap()
        }

        fn reserve(registry: &Devices, device: &DeviceName) -> Result<TaskProposal, Refusal> {
            registry.grant_proposal(COMMAND, device.clone(), PERSON.into(), BOT)
        }

        fn submitted(registry: &Devices) -> TaskProposal {
            let device = guest(registry, 0).device;
            let slot = reserve(registry, &device).unwrap();
            assert!(registry.claim_text(&slot, "local").is_err());
            registry.propose(0, COMMAND, BOT, "test".into()).unwrap();
            registry.read_proposal(COMMAND).unwrap()
        }

        #[test]
        fn uncertain_claim_stops_dispatch_and_cannot_be_replaced_by_a_flush() {
            let dir = tempfile::tempdir().unwrap();
            let mut registry = devices(dir.path());
            let slot = submitted(&registry);
            registry.state().unsaved = true;
            registry.sync_parent = |path| {
                // Exercise the real file sync and rename, then fail the final barrier.
                let file: File = serde_json::from_slice(&std::fs::read(path)?).unwrap();
                assert!(file.proposals[0].run.is_some());
                Err(std::io::Error::other("directory sync failed"))
            };
            assert!(registry.claim_text(&slot, "local").is_err());
            assert!(registry.try_list().is_err());
            assert!(registry.read_proposal(COMMAND).is_err());
            assert!(registry.guest_bots(0).is_none());
            assert!(registry.create_code(None, None).is_err());
            assert!(registry.propose(0, COMMAND, BOT, "test".into()).is_err());
            registry.sync_parent = crate::tls::sync_parent;
            registry.flush();
            assert!(registry.claim_text(&slot, "local").is_err());
            let reopened = devices(dir.path());
            let claimed = reopened.read_proposal(COMMAND).unwrap();
            assert!(claimed.run.as_ref().unwrap().finished_at.is_none());
            assert!(!registry.text_active(&claimed));
            assert!(reopened.claim_text(&slot, "local").is_err());
            assert!(reopened.claim_text(&claimed, "local").is_err());
        }

        #[test]
        fn uncertain_device_revoke_closes_all_devices_and_keeps_the_renamed_record() {
            let dir = tempfile::tempdir().unwrap();
            let mut registry = devices(dir.path());
            let paired = guest(&registry, 0);
            let other = guest(&registry, 1);
            reserve(&registry, &paired.device).unwrap();
            let fp = Fingerprint::of(b"cert");
            let survivor = hello(Some(other.token), None);
            let close = Arc::new(Notify::new());
            registry
                .authenticate(
                    &survivor,
                    &fp,
                    Caller {
                        conn: 2,
                        close: Arc::clone(&close),
                        ..phone()
                    },
                )
                .unwrap();
            let code = registry.create_code(None, None).unwrap();
            registry.sync_parent = |_| Err(std::io::Error::other("directory sync failed"));
            assert!(registry.revoke(&paired.device).is_err());
            let closed = close.notified();
            tokio::pin!(closed);
            assert!(closed.as_mut().enable());
            assert!(registry.recognizes(&survivor, &fp, phone().from).is_err());
            assert!(registry.authenticate(&survivor, &fp, phone()).is_err());
            assert!(
                registry
                    .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp, phone())
                    .is_err()
            );
            assert!(registry.revoke(&other.device).is_err());
            registry.flush();
            let reopened = devices(dir.path());
            assert!(
                reopened
                    .read_proposal(COMMAND)
                    .unwrap()
                    .revoked_at
                    .is_some()
            );
            assert!(
                reopened
                    .authenticate(&hello(Some(paired.token), None), &fp, phone())
                    .is_err()
            );
            assert!(reopened.authenticate(&survivor, &fp, phone()).is_ok());
        }

        #[test]
        fn only_the_reviewed_answer_reaches_the_original_active_guest() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let slot = submitted(&registry);
            let _other = guest(&registry, 1);
            let mut altered = slot.clone();
            altered.prompt = Some("changed".into());
            assert!(registry.claim_text(&altered, "local").is_err());
            let claim = registry
                .claim_text(&slot, "local/runner_v1.0:tiny-2")
                .unwrap();
            assert!(registry.text_active(&claim));
            assert!(registry.release_text(&claim).is_err());
            let mut forged = claim.clone();
            forged.run.as_mut().unwrap().model = "other".into();
            assert!(!registry.text_active(&forged));
            assert!(
                registry
                    .finish_text(&forged, Some("answer".into()))
                    .is_err()
            );
            let answer = format!("{}\n\t", "é".repeat(4095));
            let completed = registry.finish_text(&claim, Some(answer.clone())).unwrap();
            assert!(!registry.text_active(&claim));
            assert!(!registry.text_active(&completed));
            assert!(registry.finish_text(&completed, None).is_err());
            assert!(registry.guest_answer(0, COMMAND, BOT).is_err());
            let mut edited = completed.clone();
            edited.run.as_mut().unwrap().answer = Some("replacement".into());
            assert!(registry.release_text(&edited).is_err());
            let released = registry.release_text(&completed).unwrap();
            assert!(registry.release_text(&released).is_err());
            assert_eq!(registry.guest_answer(0, COMMAND, BOT).unwrap(), answer);
            assert!(registry.guest_answer(1, COMMAND, BOT).is_err());
            assert!(registry.guest_answer(0, COMMAND, OTHER).is_err());
            assert_eq!(
                devices(dir.path()).read_proposal(COMMAND).unwrap(),
                released
            );
            let revoked = registry.revoke_proposal(COMMAND).unwrap();
            assert!(registry.guest_answer(0, COMMAND, BOT).is_err());
            assert_eq!(revoked.run, released.run);
            assert_eq!(devices(dir.path()).read_proposal(COMMAND).unwrap(), revoked);
        }

        #[test]
        fn interrupted_or_failed_runs_cannot_be_dispatched_again() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let slot = submitted(&registry);
            for model in ["", "with space", "x\n", "é", &"a".repeat(129)] {
                assert!(registry.claim_text(&slot, model).is_err());
            }
            let claim = registry.claim_text(&slot, &"a".repeat(128)).unwrap();
            for invalid in [
                " \t".into(),
                "a\r".into(),
                "a\u{85}".into(),
                "é".repeat(4097),
            ] {
                assert!(registry.finish_text(&claim, Some(invalid)).is_err());
            }
            assert!(registry.text_active(&claim));
            let reopened = devices(dir.path());
            assert_eq!(reopened.read_proposal(COMMAND).unwrap(), claim);
            assert!(reopened.claim_text(&slot, "local").is_err());
            assert!(reopened.claim_text(&claim, "local").is_err());
            let failed = registry.finish_text(&claim, None).unwrap();
            assert!(registry.release_text(&failed).is_err());
            assert!(registry.claim_text(&failed, "local").is_err());
            assert!(registry.finish_text(&failed, Some("late".into())).is_err());
            assert_eq!(devices(dir.path()).read_proposal(COMMAND).unwrap(), failed);
        }

        #[test]
        fn an_expired_guest_loses_even_an_already_released_answer() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let claim = registry.claim_text(&submitted(&registry), "local").unwrap();
            let completed = registry.finish_text(&claim, Some("answer".into())).unwrap();
            let mut released = registry.release_text(&completed).unwrap();
            released.created_at = Timestamp(2);
            released.submitted_at = Some(Timestamp(3));
            let run = released.run.as_mut().unwrap();
            run.started_at = Timestamp(4);
            run.finished_at = Some(Timestamp(5));
            run.released_at = Some(Timestamp(6));
            released.expires_at = Timestamp(7);
            {
                let mut state = registry.state();
                let record = state.records.get_mut(&released.device).unwrap();
                record.paired_at = Timestamp(1);
                record.guest.as_mut().unwrap().expires_at = released.expires_at;
                state.proposals[0] = released.clone();
                registry.save(&mut state).unwrap();
            }
            assert!(registry.guest_answer(0, COMMAND, BOT).is_err());
            assert_eq!(
                devices(dir.path()).read_proposal(COMMAND).unwrap(),
                released
            );
        }

        #[test]
        fn withdrawing_the_device_during_inference_prevents_completion() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let claim = registry.claim_text(&submitted(&registry), "local").unwrap();
            registry.revoke(&claim.device).unwrap();
            assert!(!registry.text_active(&claim));
            assert!(registry.finish_text(&claim, Some("late".into())).is_err());
            let revoked = devices(dir.path()).read_proposal(COMMAND).unwrap();
            assert!(revoked.revoked_at.is_some());
            assert_eq!(revoked.run, claim.run);
            assert!(registry.finish_text(&revoked, Some("late".into())).is_err());
        }

        #[test]
        fn failed_saves_restore_the_exact_preceding_review() {
            let dir = tempfile::tempdir().unwrap();
            let mut registry = devices(dir.path());
            let slot = submitted(&registry);
            let path = registry.path.clone();
            registry.path = path.join("invalid");
            assert!(registry.claim_text(&slot, "local").is_err());
            assert_eq!(registry.read_proposal(COMMAND).unwrap(), slot);
            registry.path = path.clone();
            let claim = registry.claim_text(&slot, "local").unwrap();
            registry.path = path.join("invalid");
            assert!(registry.finish_text(&claim, Some("answer".into())).is_err());
            assert!(registry.text_active(&claim));
            registry.path = path.clone();
            let completed = registry.finish_text(&claim, Some("answer".into())).unwrap();
            registry.path = path.join("invalid");
            assert!(registry.release_text(&completed).is_err());
            assert!(registry.guest_answer(0, COMMAND, BOT).is_err());
            assert_eq!(registry.read_proposal(COMMAND).unwrap(), completed);
            assert_eq!(
                devices(dir.path()).read_proposal(COMMAND).unwrap(),
                completed
            );
        }

        #[test]
        fn reopening_refuses_out_of_order_or_unfinished_releases() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let claim = registry.claim_text(&submitted(&registry), "local").unwrap();
            let mut state = registry.state();
            for case in 0..4 {
                let mut run = claim.run.clone().unwrap();
                match case {
                    0 => run.started_at = Timestamp(1),
                    1 => run.answer = Some("incomplete".into()),
                    2 => run.released_at = Some(run.started_at),
                    _ => run.finished_at = Some(claim.expires_at),
                }
                state.proposals[0].run = Some(run);
                registry.save(&mut state).unwrap();
                assert!(
                    Devices::open(
                        registry.path.clone(),
                        registry.member.clone(),
                        registry.daemon.clone(),
                        DeviceRole::Operator
                    )
                    .is_err()
                );
            }
        }

        #[test]
        fn one_submission_survives_reconnect_and_only_the_original_device_can_retry() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let paired = guest(&registry, 0);
            let _second = guest(&registry, 1);
            assert!(registry.propose(0, COMMAND, BOT, "test".into()).is_err());
            for (id, person, bot) in [
                (CommandId::from_u128(1), PERSON.to_owned(), BOT),
                (COMMAND, PERSON.to_uppercase(), BOT),
                (COMMAND, PERSON.to_owned(), OTHER),
            ] {
                assert!(
                    registry
                        .grant_proposal(id, paired.device.clone(), person, bot)
                        .is_err()
                );
            }
            reserve(&registry, &paired.device).unwrap();
            assert!(registry.propose(1, COMMAND, BOT, "test".into()).is_err());
            assert!(registry.propose(0, COMMAND, OTHER, "test".into()).is_err());
            for prompt in [
                " \t\n".into(),
                "bad\r".into(),
                "bad\u{85}".into(),
                "é".repeat(2049),
            ] {
                assert!(registry.propose(0, COMMAND, BOT, prompt).is_err());
            }
            let prompt = format!("{}\t\n", "é".repeat(2047));
            registry.propose(0, COMMAND, BOT, prompt.clone()).unwrap();
            let saved = registry.read_proposal(COMMAND).unwrap();
            assert!(saved.submitted_at.is_some());
            assert_eq!(saved.prompt.as_ref(), Some(&prompt));
            drop(registry);
            let registry = devices(dir.path());
            assert!(registry.propose(0, COMMAND, BOT, prompt.clone()).is_err());
            registry
                .authenticate(
                    &hello(Some(paired.token), None),
                    &Fingerprint::of(b"cert"),
                    phone(),
                )
                .unwrap();
            registry.propose(0, COMMAND, BOT, prompt.clone()).unwrap();
            assert!(
                registry
                    .propose(0, COMMAND, BOT, "different".into())
                    .is_err()
            );
            assert_eq!(registry.read_proposal(COMMAND).unwrap(), saved);
            let revoked = registry.revoke_proposal(COMMAND).unwrap();
            assert!(revoked.revoked_at.is_some());
            assert!(registry.propose(0, COMMAND, BOT, prompt).is_err());
            assert_eq!(devices(dir.path()).read_proposal(COMMAND).unwrap(), revoked);
        }

        #[test]
        fn device_reuse_does_not_reactivate_a_slot() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let device = guest(&registry, 0).device;
            reserve(&registry, &device).unwrap();
            registry.revoke(&device).unwrap();
            drop(registry);
            let registry = devices(dir.path());
            assert!(
                registry
                    .read_proposal(COMMAND)
                    .unwrap()
                    .revoked_at
                    .is_some()
            );
            assert_eq!(guest(&registry, 1).device, device);
            assert!(reserve(&registry, &device).is_err());
            assert!(registry.propose(1, COMMAND, BOT, "test".into()).is_err());
        }

        #[test]
        fn failed_registry_writes_roll_back_slots_and_live_grants_together() {
            let dir = tempfile::tempdir().unwrap();
            let mut registry = devices(dir.path());
            let device = guest(&registry, 0).device;
            let path = registry.path.clone();
            registry.path = path.join("cannot-write-here");
            assert!(reserve(&registry, &device).is_err());
            assert!(registry.read_proposal(COMMAND).is_err());
            registry.path = path.clone();
            let original = reserve(&registry, &device).unwrap();
            registry.path = path.join("cannot-write-here");
            assert!(registry.propose(0, COMMAND, BOT, "test".into()).is_err());
            assert!(registry.revoke_proposal(COMMAND).is_err());
            assert!(registry.revoke(&device).is_err());
            assert_eq!(registry.read_proposal(COMMAND).unwrap(), original);
            assert_eq!(registry.guest_bots(0), Some(vec![BOT]));
            assert_eq!(
                devices(dir.path()).read_proposal(COMMAND).unwrap(),
                original
            );
        }

        #[test]
        fn retained_history_counts_toward_the_slot_limit() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let device = guest(&registry, 0).device;
            reserve(&registry, &device).unwrap();
            let revoked = registry.revoke_proposal(COMMAND).unwrap();
            {
                let mut state = registry.state();
                for i in 1..256 {
                    state.proposals.push(TaskProposal {
                        command: CommandId::from_u128(COMMAND.as_uuid().as_u128() + i),
                        ..revoked.clone()
                    });
                }
                registry.save(&mut state).unwrap();
            }
            let reopened = devices(dir.path());
            let next = CommandId::from_u128(COMMAND.as_uuid().as_u128() + 256);
            assert!(
                reopened
                    .grant_proposal(next, device, PERSON.into(), BOT)
                    .is_err()
            );
        }

        #[test]
        fn expired_and_inconsistent_slots_cannot_authorize_work() {
            let dir = tempfile::tempdir().unwrap();
            let registry = devices(dir.path());
            let device = guest(&registry, 0).device;
            let mut slot = reserve(&registry, &device).unwrap();
            slot.created_at = Timestamp(2);
            slot.expires_at = Timestamp(3);
            {
                let mut state = registry.state();
                let record = state.records.get_mut(&device).unwrap();
                record.paired_at = Timestamp(1);
                record.guest.as_mut().unwrap().expires_at = slot.expires_at;
                state.proposals[0] = slot.clone();
                registry.save(&mut state).unwrap();
            }
            assert!(registry.propose(0, COMMAND, BOT, "test".into()).is_err());
            assert_eq!(devices(dir.path()).read_proposal(COMMAND).unwrap(), slot);
            let mut state = registry.state();
            state.proposals[0].prompt = Some("unattributed".into());
            registry.save(&mut state).unwrap();
            assert!(
                Devices::open(
                    registry.path.clone(),
                    registry.member.clone(),
                    registry.daemon.clone(),
                    DeviceRole::Operator
                )
                .is_err()
            );
        }
    }
}
