//! The driver of one configured pi instance, and its probe.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_provider::domain::{
    Enforcement, Feature, PermissionMode, ProviderCapabilities, ProviderInstanceId, Steering,
    ThreadsPerSession,
};
use botd_provider::{
    BoxFuture, Environment, OpenSession, Probe, ProcessLedger, ProviderDriver, ProviderError,
    Session, Stderr,
};
use tokio::io::AsyncReadExt as _;

use crate::process::Spawn;
use crate::session::{Launch, PiSession};
use crate::transport::Reader;
use crate::wire;

/// How long pi may take to answer a probe. The server waits for probes, so
/// this stays well under the fifteen seconds a client waits for the socket.
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// The folder under botd's data folder that holds every `pi` instance's
/// sessions, one folder each.
const SESSIONS: &str = "pi-sessions";

/// What an instance needs to start pi.
pub struct Settings {
    pub program: PathBuf,
    pub env: Environment,
    /// pi's config and sign-in folder, passed as `PI_CODING_AGENT_DIR`.
    pub home: Option<PathBuf>,
    /// botd's data folder, under which the instance keeps its sessions.
    pub data_dir: PathBuf,
}

pub struct PiDriver {
    instance: ProviderInstanceId,
    capabilities: ProviderCapabilities,
    spawn: Arc<Spawn>,
    session_dir: PathBuf,
    secrets: Vec<String>,
}

/// What pi has, which does not depend on the machine.
///
/// - pi asks before nothing, so `full_access` is the only permission mode.
///   There is nothing to switch, so no live permission-mode switch.
/// - A model or thinking change goes to the running process.
/// - Resume opens the session pi stored, by its id.
/// - Steering is text only: botd sends no attachment to pi yet.
/// - botd's tools reach pi as an HTTP MCP server.
///
/// Not declared: rollback, which pi's RPC has no command for; fork, which pi
/// does by switching its own process to the copy and names its cut points by
/// entry, not by botd's turns; command approval, structured questions, plan
/// mode and subagents, which pi has none of.
fn capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        permission_modes: BTreeSet::from([PermissionMode::FullAccess]),
        enforcement: Enforcement::Native,
        threads_per_session: ThreadsPerSession::One,
        steering: Steering::TextOnly,
        features: BTreeSet::from([
            Feature::Interrupt,
            Feature::Resume,
            Feature::LiveModelSwitch,
            Feature::Compact,
            Feature::McpTools,
        ]),
    }
}

/// The folder of an instance's sessions. The instance name is written as a
/// folder name, so no name can climb out.
fn session_dir(data_dir: &std::path::Path, instance: &str) -> PathBuf {
    let safe: String = instance
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    data_dir.join(SESSIONS).join(safe.trim_start_matches('.'))
}

impl PiDriver {
    pub fn new(
        instance: ProviderInstanceId,
        settings: Settings,
        ledger: Arc<ProcessLedger>,
    ) -> Self {
        let secrets = settings
            .env
            .configured
            .iter()
            .filter_map(|(_, value)| value.to_str().map(str::to_owned))
            .collect();
        let mut env = settings.env.child_env();
        // The variables botd decides, whatever the instance configures: pi
        // stays off the network, and does not take itself for nested in the
        // pi that started the server, which marks its children with
        // `PI_CODING_AGENT`.
        let mut pinned: Vec<(OsString, OsString)> = vec![("PI_OFFLINE".into(), "1".into())];
        if let Some(home) = settings.home {
            pinned.push(("PI_CODING_AGENT_DIR".into(), home.into_os_string()));
        }
        env.retain(|(name, _)| {
            name != "PI_CODING_AGENT" && !pinned.iter().any(|(pinned, _)| pinned == name)
        });
        env.extend(pinned);
        Self {
            session_dir: session_dir(&settings.data_dir, &instance.0),
            instance,
            capabilities: capabilities(),
            spawn: Arc::new(Spawn {
                program: settings.program,
                env,
                ledger,
            }),
            secrets,
        }
    }
}

/// What a throwaway pi said, in the instance's own environment.
async fn discover(spawn: &Spawn) -> Probe {
    let Ok(scratch) = Scratch::create() else {
        return Probe::UnsupportedVersion {
            version: "no scratch folder".to_owned(),
        };
    };
    tokio::time::timeout(PROBE_DEADLINE, ask(spawn, &scratch.0))
        .await
        .unwrap_or_else(|_| Probe::UnsupportedVersion {
            version: "it gave no answer within the probe deadline".to_owned(),
        })
}

/// The probe's empty folder. It is removed when this is dropped, so a probe
/// that is dropped before it ends leaves nothing behind.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("botd-pi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Asks `pi --version`, then starts RPC mode in an empty folder with no
/// session, no extension, no MCP server and no tool, and lists its models. pi
/// lists only models it has a credential for, so none means it is signed out.
async fn ask(spawn: &Spawn, scratch: &std::path::Path) -> Probe {
    let Ok(mut process) = spawn
        .spawn(
            vec![OsStr::new("--version").to_owned()],
            scratch,
            None,
            Stderr::Discarded,
            &[],
        )
        .await
    else {
        return Probe::NotInstalled;
    };
    // Nothing is written to it, and a pi that waits for input ends with it.
    drop(process.child_mut().stdin.take());
    let mut version = String::new();
    if let Some(mut stdout) = process.child_mut().stdout.take() {
        let _ = stdout.read_to_string(&mut version).await;
    }
    let exited = process.child_mut().wait().await;
    let version = version.trim().to_owned();
    if !exited.is_ok_and(|status| status.success()) || version.is_empty() {
        return Probe::UnsupportedVersion {
            version: "`--version` did not print a version".to_owned(),
        };
    }
    let args = [
        "--mode",
        "rpc",
        "--no-session",
        "--no-approve",
        "--no-extensions",
        "--no-mcp",
        "--no-tools",
    ]
    .map(OsString::from)
    .into();
    let Ok(started) = spawn
        .start(args, scratch, None, Stderr::Discarded, &[])
        .await
    else {
        return Probe::NotInstalled;
    };
    let (process, transport) = (started.process, started.transport);
    let reader = {
        let transport = Arc::clone(&transport);
        tokio::spawn(async move {
            let mut reader = Reader::new(started.stdout);
            while reader.next(&transport).await.is_some() {}
        })
    };
    let listed = transport
        .call(wire::command("get_available_models"))
        .await
        .map(|data| {
            data.get("models")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
        });
    transport.close().await;
    process.terminate(Duration::from_millis(500)).await;
    reader.abort();
    match listed {
        Ok(Some(0)) => Probe::SignInRequired { version },
        Ok(_) => Probe::Ready { version },
        Err(_) => Probe::UnsupportedVersion {
            version: format!("pi {version} did not answer `get_available_models`"),
        },
    }
}

impl ProviderDriver for PiDriver {
    fn instance(&self) -> &ProviderInstanceId {
        &self.instance
    }

    fn capabilities(&self) -> &ProviderCapabilities {
        &self.capabilities
    }

    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(discover(&self.spawn))
    }

    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, ProviderError>> {
        Box::pin(async move {
            Ok(PiSession::open(Launch {
                spawn: Arc::clone(&self.spawn),
                cwd: request.cwd,
                trusted: request.trusted,
                tools: request.tools,
                session_dir: self.session_dir.clone(),
                secrets: self.secrets.clone(),
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_dropped_before_it_ends_leaves_no_scratch_folder() {
        let scratch = Scratch::create().unwrap();
        let path = scratch.0.clone();
        // The probe future owns the folder, and is dropped while it waits.
        let probe = async move {
            let _scratch = scratch;
            std::future::pending::<()>().await;
        };
        let _ = tokio::time::timeout(Duration::from_millis(10), probe).await;
        assert!(!path.exists());
    }
}
