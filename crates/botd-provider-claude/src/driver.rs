//! The driver of one configured Claude Code instance.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_provider::domain::{
    Enforcement, Feature, PermissionMode, ProviderCapabilities, ProviderInstanceId, Steering,
    ThreadsPerSession,
};
use botd_provider::{
    BoxFuture, OpenSession, Probe, ProcessLedger, ProgramSpec, ProviderDriver, ProviderError,
    Session, Stderr,
};
use tokio::io::AsyncReadExt as _;

use crate::cli::Version;
use crate::session::{ClaudeSession, Launch};

/// How long each probe command may take.
const PROBE_DEADLINE: Duration = Duration::from_secs(15);

pub struct ClaudeDriver {
    instance: ProviderInstanceId,
    capabilities: ProviderCapabilities,
    program: PathBuf,
    /// The instance's environment, already cleared of a parent session's.
    env: Vec<(OsString, OsString)>,
    ledger: Arc<ProcessLedger>,
    /// Whether the CLI may bypass permissions: it refuses as root.
    bypass: bool,
}

/// Whether the CLI accepts `--dangerously-skip-permissions`: it refuses
/// when run as root. Windows has no root.
#[cfg(unix)]
fn may_bypass() -> bool {
    !rustix::process::geteuid().is_root()
}

#[cfg(windows)]
fn may_bypass() -> bool {
    true
}

impl ClaudeDriver {
    pub fn new(
        instance: ProviderInstanceId,
        program: PathBuf,
        env: &botd_provider::Environment,
        ledger: Arc<ProcessLedger>,
    ) -> Self {
        let bypass = may_bypass();
        Self {
            instance,
            capabilities: capabilities(bypass),
            program,
            env: env.child_env(),
            ledger,
            bypass,
        }
    }

    /// Runs the CLI with `args` and returns what it printed, or `None` when
    /// it could not be started or did not finish in time.
    async fn run(&self, args: &[&str]) -> Option<String> {
        let mut process = self
            .ledger
            .spawn(ProgramSpec {
                program: self.program.clone(),
                args: args.iter().map(OsString::from).collect(),
                cwd: PathBuf::from("/"),
                env: self.env.clone(),
                stderr: Stderr::Discarded,
                thread: None,
            })
            .await
            .ok()?;
        drop(process.child_mut().stdin.take());
        let mut stdout = process.child_mut().stdout.take()?;
        let mut out = String::new();
        let read = tokio::time::timeout(PROBE_DEADLINE, stdout.read_to_string(&mut out)).await;
        process.terminate(Duration::from_millis(500)).await;
        read.ok()?.ok()?;
        Some(out)
    }
}

/// What the CLI really does in stream-json mode, as the adapter drives it.
///
/// - Every permission mode is one of the CLI's own (`default`,
///   `acceptEdits`, `auto`, `bypassPermissions`), enforced by the CLI.
///   Full access is declared only when `bypass` says the CLI accepts it:
///   it refuses `bypassPermissions` to a process that runs as root.
/// - Interrupt, model and permission-mode changes are control requests the
///   CLI answers on the running process.
/// - Resume is `--resume` with the session id.
/// - The CLI asks before a command through `can_use_tool` requests, answered
///   with its own `allow` and `deny`, or with one of the permission
///   suggestions it sent along.
///
/// Not declared: steering (a message sent mid-turn is folded into the turn
/// in a way the adapter does not yet track), rollback, fork and compact
/// (not implemented), structured questions and plan mode (their tools are
/// disallowed), subagents (reported only as their parent's tool call), and
/// MCP tools (the one server botd configures is its own tool endpoint, for a
/// bot's threads).
pub fn capabilities(bypass: bool) -> ProviderCapabilities {
    let mut permission_modes = BTreeSet::from([
        PermissionMode::ApprovalRequired,
        PermissionMode::AutoAcceptEdits,
        PermissionMode::Auto,
    ]);
    if bypass {
        permission_modes.insert(PermissionMode::FullAccess);
    }
    ProviderCapabilities {
        permission_modes,
        enforcement: Enforcement::Native,
        threads_per_session: ThreadsPerSession::One,
        steering: Steering::None,
        features: BTreeSet::from([
            Feature::Resume,
            Feature::LiveModelSwitch,
            Feature::LivePermissionModeSwitch,
            Feature::Interrupt,
            Feature::CommandApproval,
        ]),
    }
}

impl ProviderDriver for ClaudeDriver {
    fn instance(&self) -> &ProviderInstanceId {
        &self.instance
    }

    fn capabilities(&self) -> &ProviderCapabilities {
        &self.capabilities
    }

    /// `claude --version`, then `claude auth status --json`. Neither opens a
    /// session, starts an MCP server, runs a hook or signs in.
    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(async {
            let Some(out) = self.run(&["--version"]).await else {
                return Probe::NotInstalled;
            };
            let version = out.trim().to_owned();
            let Some(parsed) = Version::parse(&version) else {
                return Probe::UnsupportedVersion { version };
            };
            let version = version
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            if !parsed.supported() {
                return Probe::UnsupportedVersion { version };
            }
            let signed_in = self
                .run(&["auth", "status", "--json"])
                .await
                .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).ok())
                .and_then(|status| status.get("loggedIn")?.as_bool())
                .unwrap_or(false);
            if signed_in {
                Probe::Ready { version }
            } else {
                Probe::SignInRequired { version }
            }
        })
    }

    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, ProviderError>> {
        Box::pin(async move {
            Ok(ClaudeSession::open(Launch {
                program: self.program.clone(),
                env: self.env.clone(),
                ledger: Arc::clone(&self.ledger),
                cwd: request.cwd,
                bypass: self.bypass,
                trusted: request.trusted,
                tools: request.tools,
            }))
        })
    }
}
