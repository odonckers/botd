//! The driver of one configured ACP agent instance, and what it finds out
//! about the agent by asking.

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
    BoxFuture, Environment, OpenSession, Probe, ProcessLedger, ProviderDriver, ProviderError,
    Session, Stderr,
};

use crate::agent_process::{Reader, Spawn, decline};
use crate::files::Files;
use crate::profile::AcpAgent;
use crate::session::{AcpSession, Launch};
use crate::transport::CallError;
use crate::wire::{self, AUTH_REQUIRED, Initialized, Opened};

/// How long the agent may take to answer a discovery. The server waits for
/// it before it opens its socket, and a client that started the server waits
/// fifteen seconds for the socket, so this stays well under that.
const DISCOVERY_DEADLINE: Duration = Duration::from_secs(10);

/// What an instance needs to start its agent.
pub struct Settings {
    pub program: PathBuf,
    /// The arguments that put the agent in its ACP mode, as configured.
    pub args: Vec<OsString>,
    pub env: Environment,
    /// The agent's config and sign-in folder, passed in the agent's own
    /// variable for it.
    pub home: Option<PathBuf>,
}

pub struct AcpDriver {
    instance: ProviderInstanceId,
    agent: &'static AcpAgent,
    capabilities: ProviderCapabilities,
    spawn: Arc<Spawn>,
}

/// What a throwaway session of the agent said.
pub enum Found {
    Ready {
        init: Initialized,
        opened: Opened,
    },
    /// `initialize` answered and `session/new` said to sign in.
    SignInRequired {
        init: Initialized,
    },
}

/// Why nothing could be learned.
pub enum Missing {
    NotInstalled,
    /// The process runs but does not speak this protocol.
    NotAcp(String),
}

impl AcpDriver {
    pub async fn new(
        instance: ProviderInstanceId,
        settings: Settings,
        ledger: Arc<ProcessLedger>,
    ) -> Result<Self, String> {
        let agent = AcpAgent::for_program(&settings.program);
        let mut env = settings.env.child_env();
        let mut pinned: Vec<(OsString, OsString)> = agent
            .fixed_env
            .iter()
            .map(|(n, v)| ((*n).into(), (*v).into()))
            .collect();
        if let Some(home) = settings.home {
            let variable = agent.home_variable.ok_or_else(|| {
                format!(
                    "`home` is not supported: botd does not know which variable moves {}'s folder. Set it in `env` instead",
                    settings.program.display()
                )
            })?;
            pinned.push((variable.into(), home.into_os_string()));
        }
        env.retain(|(name, _)| !pinned.iter().any(|(n, _)| n == name));
        env.extend(pinned);
        let spawn = Arc::new(Spawn {
            program: settings.program,
            args: settings.args,
            env,
            ledger,
        });
        let found = discover(&spawn).await;
        match &found {
            Ok(Found::SignInRequired { .. }) => eprintln!(
                "botd: provider instance `{}` is degraded: {} is signed out, so it offers no permission modes until botd restarts. Sign in with the agent itself and restart botd",
                instance.0, agent.name
            ),
            Ok(Found::Ready { .. }) | Err(Missing::NotInstalled) => {}
            Err(Missing::NotAcp(why)) => eprintln!(
                "botd: provider instance `{}` is degraded: {why}, so it offers no permission modes until botd restarts",
                instance.0
            ),
        }
        Ok(Self {
            instance,
            agent,
            capabilities: capabilities(agent, found.as_ref().ok()),
            spawn,
        })
    }
}

/// Starts the agent, opens one session in an empty scratch folder and ends
/// it, with no prompt and no MCP server.
pub async fn discover(spawn: &Spawn) -> Result<Found, Missing> {
    let scratch = std::env::temp_dir().join(format!("botd-acp-{}", uuid::Uuid::new_v4()));
    if std::fs::create_dir(&scratch).is_err() {
        return Err(Missing::NotAcp("no scratch folder".to_owned()));
    }
    let found = tokio::time::timeout(DISCOVERY_DEADLINE, ask(spawn, &scratch))
        .await
        .unwrap_or_else(|_| {
            Err(Missing::NotAcp(
                "it gave no answer within the discovery deadline".to_owned(),
            ))
        });
    let _ = std::fs::remove_dir(&scratch);
    found
}

async fn ask(spawn: &Spawn, scratch: &std::path::Path) -> Result<Found, Missing> {
    let started = spawn
        .start(scratch, None, Stderr::Discarded, &[])
        .await
        .map_err(|_| Missing::NotInstalled)?;
    let (process, transport) = (started.process, started.transport);
    let reader = {
        let transport = Arc::clone(&transport);
        tokio::spawn(async move {
            let mut reader = Reader::new(started.stdout);
            while let Some(inbound) = reader.next(&transport).await {
                decline(&transport, inbound).await;
            }
        })
    };
    let found = async {
        let init = transport
            .call("initialize", wire::initialize_params())
            .await
            .map_err(|_| Missing::NotAcp("it did not answer `initialize`".to_owned()))?;
        let init: Initialized = serde_json::from_value(init)
            .map_err(|e| Missing::NotAcp(format!("unreadable `initialize` answer: {e}")))?;
        if init.protocol_version != wire::PROTOCOL_VERSION {
            return Err(Missing::NotAcp(format!(
                "it speaks ACP version {}, botd speaks {}",
                init.protocol_version,
                wire::PROTOCOL_VERSION
            )));
        }
        match transport
            .call("session/new", wire::new_session(scratch, &[]))
            .await
        {
            Ok(value) => Ok(Found::Ready {
                init,
                opened: serde_json::from_value(value).unwrap_or_default(),
            }),
            Err(CallError::Rpc(e)) if e.code == AUTH_REQUIRED => Ok(Found::SignInRequired { init }),
            Err(_) => Err(Missing::NotAcp("it did not open a session".to_owned())),
        }
    }
    .await;
    transport.close().await;
    process.terminate(Duration::from_millis(500)).await;
    reader.abort();
    found
}

/// What the agent really has, from its `initialize` answer, the session it
/// opened and its profile. An agent that could not be asked has nothing
/// beyond the calls every ACP agent has.
///
/// - Permission modes are those the profile names that the session also
///   lists. An agent botd has no profile for and that lists no modes asks
///   before it acts, as ACP has agents do, and botd passes every request on
///   to the user, so it keeps `approval_required`. One that lists modes botd
///   cannot name has none: botd cannot tell what they allow.
/// - A model or permission-mode change goes to the running agent when the
///   session offers the option.
/// - Resume needs `session/load` or `session/resume`.
///
/// Not declared: steering, rollback and compact, which ACP has no method
/// for; fork, which ACP copies whole and botd's fork may cut at a turn;
/// structured questions, plan mode, subagents and MCP tools.
pub fn capabilities(agent: &AcpAgent, found: Option<&Found>) -> ProviderCapabilities {
    let mut features = BTreeSet::from([Feature::Interrupt]);
    let mut permission_modes = BTreeSet::new();
    let mut enforcement = Enforcement::ClientBoundary;
    if let Some(init) = found.map(|f| match f {
        Found::Ready { init, .. } | Found::SignInRequired { init } => init,
    }) {
        let has = &init.agent_capabilities;
        if has.load_session || has.session_capabilities.resume.is_some() {
            features.insert(Feature::Resume);
        }
    }
    if let Some(Found::Ready { opened, .. }) = found {
        let offered = opened.mode_ids();
        if agent.modes.is_empty() {
            if offered.is_empty() {
                permission_modes.insert(PermissionMode::ApprovalRequired);
            }
        } else {
            permission_modes.extend(
                agent
                    .modes
                    .iter()
                    .filter(|(_, id)| offered.contains(id))
                    .map(|(mode, _)| *mode),
            );
            enforcement = Enforcement::Native;
            if !permission_modes.is_empty() {
                features.insert(Feature::LivePermissionModeSwitch);
            }
        }
        if permission_modes.contains(&PermissionMode::ApprovalRequired) && !agent.modes.is_empty() {
            features.insert(Feature::CommandApproval);
        }
        if opened.option("model", Some(agent.model_option)).is_some() {
            features.insert(Feature::LiveModelSwitch);
        }
    }
    ProviderCapabilities {
        permission_modes,
        enforcement,
        threads_per_session: ThreadsPerSession::One,
        steering: Steering::None,
        features,
    }
}

impl ProviderDriver for AcpDriver {
    fn instance(&self) -> &ProviderInstanceId {
        &self.instance
    }

    fn capabilities(&self) -> &ProviderCapabilities {
        &self.capabilities
    }

    /// Starts the agent and opens one session in an empty scratch folder,
    /// which ACP needs to tell a signed-out agent: only `session/new` says
    /// so. It sends no prompt and no MCP server, and ends the session.
    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(async {
            match discover(&self.spawn).await {
                Ok(Found::Ready { init, .. }) => Probe::Ready {
                    version: version_of(&init),
                },
                Ok(Found::SignInRequired { init }) => Probe::SignInRequired {
                    version: version_of(&init),
                },
                Err(Missing::NotInstalled) => Probe::NotInstalled,
                Err(Missing::NotAcp(why)) => Probe::UnsupportedVersion { version: why },
            }
        })
    }

    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, ProviderError>> {
        Box::pin(async move {
            // The agent loads a project's own configuration, hooks and tools
            // from a folder it trusts. botd does not trust this project, and
            // would not know the agent loaded it.
            if !request.trusted
                && let Some(files) = Files::of(self.agent, &self.spawn.env)
                && let Some(entry) = files.trusts(&request.cwd)
            {
                return Err(ProviderError::Failed(format!(
                    "{} trusts {} (listed in {}), so it would load the project's own configuration, but botd does not trust this project. Trust the project in botd, or untrust it in {} by removing that entry",
                    self.agent.name,
                    entry.display(),
                    files.trust_file().display(),
                    self.agent.name
                )));
            }
            Ok(AcpSession::open(Launch {
                spawn: Arc::clone(&self.spawn),
                agent: self.agent,
                cwd: request.cwd,
                tools: request.tools,
            }))
        })
    }
}

fn version_of(init: &Initialized) -> String {
    if init.agent_info.version.is_empty() {
        "unknown".to_owned()
    } else {
        init.agent_info.version.clone()
    }
}
