//! The devices paired over TCP: pairing codes, the owner-only registry of
//! token hashes, authenticating a hello, and closing a revoked device's
//! connections.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use botd_domain::{Address, DeviceName, Timestamp};
use botd_protocol::pairing::{self, CODE_ALPHABET, CODE_LENGTH, Fingerprint, Side};
use botd_protocol::{
    ClientHello, DeviceInfo, DeviceRole, DeviceToken, ErrorCode, Paired, PairingCode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::sync::Notify;

use crate::hub::ConnId;

/// How long a pairing code works.
pub(crate) const CODE_LIFETIME: Duration = Duration::from_mins(5);
/// How many failed proofs void every open code.
const MAX_FAILURES: u32 = 10;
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
    state: Mutex<State>,
}

struct State {
    records: BTreeMap<DeviceName, Record>,
    /// Kept in memory only: a restart voids every open code.
    codes: Vec<Code>,
    failures: u32,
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
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    devices: Vec<Record>,
}

struct Code {
    /// Normalized.
    normal: String,
    role: DeviceRole,
    label: Option<String>,
    expires: Instant,
}

/// Why a request about devices failed.
pub(crate) type Refusal = (ErrorCode, String);

impl Devices {
    /// The registry in `path`, empty when the file is missing. A file that
    /// others may read is refused.
    pub(crate) fn open(
        path: PathBuf,
        member: Address,
        daemon: String,
        default_role: DeviceRole,
    ) -> Result<Self, String> {
        let records = read(&path)?
            .devices
            .into_iter()
            .map(|r| (r.device.clone(), r))
            .collect();
        Ok(Self {
            path,
            member,
            daemon,
            lifetime: CODE_LIFETIME,
            state: Mutex::new(State {
                records,
                codes: Vec::new(),
                failures: 0,
                default_role,
                listening: None,
                live: HashMap::new(),
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records that the server listens with this certificate.
    pub(crate) fn listen(&self, listening: Listening) {
        self.state().listening = Some(listening);
    }

    /// The role a code gets when its request names none.
    pub(crate) fn set_default_role(&self, role: DeviceRole) {
        self.state().default_role = role;
    }

    /// Makes a one-time code.
    pub(crate) fn create_code(
        &self,
        role: Option<DeviceRole>,
        label: Option<String>,
    ) -> Result<PairingCode, Refusal> {
        let mut state = self.state();
        let Some(listening) = state.listening.clone() else {
            return Err((
                ErrorCode::NotListening,
                "this server has no TCP listener: set `[server] listen` and restart it".to_owned(),
            ));
        };
        let raw = random_code().map_err(internal)?;
        let role = role.unwrap_or(state.default_role);
        let now = Instant::now();
        state.codes.retain(|c| c.expires > now);
        state.codes.push(Code {
            normal: raw.clone(),
            role,
            label: label.filter(|l| !l.trim().is_empty()),
            expires: now + self.lifetime,
        });
        state.failures = 0;
        let expires_at =
            Timestamp(now_ms() + i64::try_from(self.lifetime.as_millis()).unwrap_or(0));
        Ok(PairingCode {
            code: pairing::show_code(&raw),
            fingerprint: listening.fingerprint.to_string(),
            addresses: listening.addresses,
            role,
            expires_at,
            notice: format!(
                "A device paired with this code acts as {member} on {daemon}: it runs turns on this \
                 daemon's harness accounts and inference keys. Pair it only for {member}'s own use.",
                member = self.member,
                daemon = self.daemon,
            ),
        })
    }

    /// Authenticates a hello on TCP: a device's token, or a pairing proof
    /// for the certificate `fingerprint`. The caller waits before it answers
    /// a refusal.
    pub(crate) fn authenticate(
        &self,
        hello: &ClientHello,
        fingerprint: &Fingerprint,
    ) -> Result<Authenticated, Refusal> {
        let unauthenticated = || {
            (
                ErrorCode::Unauthenticated,
                "this device is not paired with the server, or was revoked: pair it again"
                    .to_owned(),
            )
        };
        match (&hello.token, &hello.pair) {
            (Some(token), None) => {
                let hash = sha256_hex(token.0.as_bytes());
                let mut state = self.state();
                let record = state
                    .records
                    .values_mut()
                    .find(|r| r.token_sha256 == hash)
                    .ok_or_else(unauthenticated)?;
                record.last_seen = Some(Timestamp(now_ms()));
                let (device, role) = (record.device.clone(), record.role);
                // Only when it was seen is lost if this fails.
                if let Err(e) = self.save(&state) {
                    tracing::warn!("recording when {device} was last seen: {e}");
                }
                Ok(Authenticated {
                    device,
                    role,
                    paired: None,
                })
            }
            (None, Some(pair)) => self.pair(&pair.proof, pair.name.as_deref(), fingerprint),
            _ => Err(unauthenticated()),
        }
    }

    fn pair(
        &self,
        proof: &str,
        name: Option<&str>,
        fingerprint: &Fingerprint,
    ) -> Result<Authenticated, Refusal> {
        let mut state = self.state();
        let now = Instant::now();
        state.codes.retain(|c| c.expires > now);
        let Some(at) = state
            .codes
            .iter()
            .position(|c| pairing::verify(&c.normal, fingerprint, Side::Client, proof))
        else {
            state.failures += 1;
            if state.failures >= MAX_FAILURES {
                tracing::warn!("{MAX_FAILURES} failed pairing attempts: every open code is void");
                state.codes.clear();
                state.failures = 0;
            }
            return Err((
                ErrorCode::InvalidCode,
                "the pairing code is wrong, used or expired: make a new one with `bot pair`"
                    .to_owned(),
            ));
        };
        let code = state.codes.remove(at);
        let label = code
            .label
            .clone()
            .or_else(|| name.map(str::to_owned))
            .unwrap_or_else(|| "device".to_owned());
        let device = unique_name(&state.records, &label);
        let token = random_token().map_err(internal)?;
        state.records.insert(
            device.clone(),
            Record {
                device: device.clone(),
                label,
                member: self.member.clone(),
                role: code.role,
                token_sha256: sha256_hex(token.0.as_bytes()),
                paired_at: Timestamp(now_ms()),
                last_seen: None,
            },
        );
        if let Err(e) = self.save(&state) {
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
    pub(crate) fn list(&self) -> Vec<DeviceInfo> {
        let state = self.state();
        state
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
            .collect()
    }

    /// Forgets `device` and closes its open connections, answering how many.
    pub(crate) fn revoke(&self, device: &DeviceName) -> Result<u32, Refusal> {
        let mut state = self.state();
        let Some(record) = state.records.remove(device) else {
            return Err((
                ErrorCode::NoSuchDevice,
                format!("no paired device is called `{device}`"),
            ));
        };
        if let Err(e) = self.save(&state) {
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

    /// Records an open connection of `device`, which `close` ends.
    pub(crate) fn attach(&self, device: &DeviceName, conn: ConnId, close: Arc<Notify>) {
        self.state()
            .live
            .entry(device.clone())
            .or_default()
            .push((conn, close));
    }

    /// Forgets a connection that ended, whichever device it was.
    pub(crate) fn detach(&self, conn: ConnId) {
        let mut state = self.state();
        state.live.retain(|_, live| {
            live.retain(|(c, _)| *c != conn);
            !live.is_empty()
        });
    }

    fn save(&self, state: &State) -> Result<(), String> {
        let file = File {
            devices: state.records.values().cloned().collect(),
        };
        let mut text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        text.push('\n');
        if let Some(dir) = self.path.parent() {
            crate::private_dir(dir).map_err(|e| e.to_string())?;
        }
        crate::tls::write(&self.path, text.as_bytes(), 0o600).map_err(|e| e.to_string())
    }
}

/// The registry file, empty when it is missing.
fn read(path: &Path) -> Result<File, String> {
    use std::os::unix::fs::PermissionsExt as _;
    let shown = path.display();
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(File::default()),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let mode = std::fs::metadata(path)
        .map_err(|e| format!("{shown}: {e}"))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(format!(
            "{shown} may be read by others: make it readable by its owner only (chmod 600)"
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("{shown}: {e}"))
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
            .authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp)
            .unwrap();
        let p = paired.paired.unwrap();
        assert_eq!(p.device.as_str(), "owen-s-iphone");
        let normal = pairing::normalize_code(&code.code).unwrap();
        assert!(pairing::verify(&normal, &fp, Side::Server, &p.proof));
        let again = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp);
        assert_eq!(again.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
        let by_token = devices
            .authenticate(&hello(Some(p.token.clone()), None), &fp)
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
                .authenticate(&hello(Some(p.token), None), &fp)
                .is_ok()
        );
    }

    #[test]
    fn a_proof_for_another_certificate_fails_and_ten_failures_void_the_codes() {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let fp = Fingerprint::of(b"cert");
        let middle = Fingerprint::of(b"someone else's cert");
        let code = devices
            .create_code(Some(DeviceRole::Observer), Some("tablet".into()))
            .unwrap();
        let refused = devices.authenticate(&hello(None, Some(proof(&code.code, &middle))), &fp);
        assert_eq!(refused.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
        for _ in 0..9 {
            let wrong = Some(proof("0000-0000-0000-0000", &fp));
            assert!(devices.authenticate(&hello(None, wrong), &fp).is_err());
        }
        let late = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp);
        assert_eq!(late.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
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
            let refused = devices.authenticate(&h, &fp);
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
        let late = devices.authenticate(&hello(None, Some(proof(&code.code, &fp))), &fp);
        assert_eq!(late.err().map(|e| e.0), Some(ErrorCode::InvalidCode));
    }

    #[test]
    fn names_are_unique_and_never_local() {
        let records = BTreeMap::new();
        assert_eq!(unique_name(&records, "local").as_str(), "local-2");
        assert_eq!(unique_name(&records, "!!!").as_str(), "device");
    }
}
