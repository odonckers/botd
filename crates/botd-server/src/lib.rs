//! The botd server: hosts the engine, listens on the owner-only local
//! socket, and serves the wire protocol to every attached client.
//!
//! [`Server::start`] takes the instance lock beside the database, so two
//! servers never open one database, boots the engine with the provider
//! drivers the caller registers, folds the log, and binds the socket.
//! [`Server::run`] accepts connections until its shutdown future resolves.
//! A peer on the socket whose process belongs to a provider process group
//! this server started, or descends from a provider process, is an agent,
//! with no operator rights, and the thread of that process, which the
//! ledger records, is the one thread whose activity it may read. A peer the
//! server cannot identify is an observer; any other peer is an operator.

mod activity;
mod bots;
mod connection;
mod hub;
mod live;
mod summary;

use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use botd_config::{Config, Dir, Location, XdgPaths};
use botd_domain::{ModelId, ModelSelection, PermissionMode, ProviderInstanceId, ThreadId};
use botd_engine::{
    Cluster, ClusterError, ClusterSpec, Durability, Engine, EngineConfig, EngineError,
    MemoryClient, MemoryDeadlines, MemoryTarget, NoCheckpoints, ProcessLedger, ProviderDriver,
    ServerInstanceId, Target,
};
use botd_protocol::{ProviderInfo, ServerInfo, ThreadDefaults};

pub(crate) use connection::Caller;
use tokio::net::{UnixListener, UnixStream};

pub use connection::HEARTBEAT;
pub use live::LiveKeys;

/// The model id a server asks for when neither the client nor
/// `threads.default_model` names one: the provider CLI's own default.
pub const DEFAULT_MODEL: &str = "default";

/// How often the bot files are looked at for a change.
const BOT_FILES_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum ServeError {
    /// Another server holds the instance lock.
    AlreadyRunning {
        lock: PathBuf,
    },
    /// A live server, perhaps one with another data directory, answers on
    /// the socket this server would bind.
    SocketInUse {
        socket: PathBuf,
    },
    Io {
        what: String,
        error: io::Error,
    },
    Engine(EngineError),
    /// `store.database` is not usable, or the managed PostgreSQL did not
    /// start. The text says what to change.
    Database(Box<dyn std::error::Error + Send + Sync>),
}

impl std::fmt::Display for ServeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning { lock } => {
                write!(
                    f,
                    "another botd server is running (it holds {})",
                    lock.display()
                )
            }
            Self::SocketInUse { socket } => write!(
                f,
                "another botd server answers on {}; stop it or give this one another runtime directory",
                socket.display()
            ),
            Self::Io { what, error } => write!(f, "{what}: {error}"),
            Self::Engine(e) => write!(f, "starting the engine: {e}"),
            Self::Database(e) => write!(f, "the database: {e}"),
        }
    }
}

/// The binary prints only the display text, which therefore includes the
/// cause; a caller that walks the chain gets it as the source too.
impl std::error::Error for ServeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Database(e) => Some(e.as_ref()),
            Self::AlreadyRunning { .. } | Self::SocketInUse { .. } | Self::Engine(_) => None,
        }
    }
}

/// How long a call to the memory server may take. Export and import
/// carry a whole mind, up to a frame's 16 MiB, so they may take longer.
const MEMORY_DEADLINES: MemoryDeadlines = MemoryDeadlines {
    call: Duration::from_secs(10),
    bulk: Duration::from_mins(2),
};

/// The memory server `memory.server` names, or why there is none.
fn memory(paths: &XdgPaths, config: &Config) -> Result<MemoryClient, String> {
    use botd_config::value::MemoryServer;
    let target = match &config.memory.server {
        MemoryServer::Off => return Err("memory.server is `off`".to_owned()),
        MemoryServer::Botmemd => MemoryTarget::Socket(paths.path(Location::MemorySocket)),
        MemoryServer::Socket(path) => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            MemoryTarget::Socket(path.resolve(home.as_deref()).ok_or_else(|| {
                format!("memory.server is {}, and HOME is not set", path.as_str())
            })?)
        }
        MemoryServer::Url(url) => MemoryTarget::Http {
            url: url.clone(),
            tokens: paths.path(Location::MemoryTokens),
        },
    };
    let client = MemoryClient::new(target, MEMORY_DEADLINES);
    if let Err(why) = &client {
        tracing::warn!(%why, "bots have no memory");
    }
    client
}

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> ServeError {
    let what = what.into();
    move |error| ServeError::Io { what, error }
}

/// The database the engine opens: the PostgreSQL cluster botd runs, or the
/// server of a URL. `store.database` says which.
enum Database {
    Managed(Cluster),
    External(Target),
}

impl Database {
    /// Starts the managed cluster or reads the URL.
    async fn open(paths: &XdgPaths, config: &Config) -> Result<Self, ServeError> {
        use botd_config::value::StoreDatabase;
        match &config.store.database {
            StoreDatabase::Url(url) => Target::from_url(url).map(Self::External).map_err(|e| {
                ServeError::Database(
                    BadSetting {
                        key: "store.database",
                        source: Box::new(e),
                    }
                    .into(),
                )
            }),
            StoreDatabase::Managed => {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                let bin_dir = match config.store.postgres_bin.get() {
                    None => None,
                    Some(dir) => Some(dir.resolve(home.as_deref()).ok_or_else(|| {
                        ServeError::Database(
                            format!(
                                "store.postgres_bin is {}, and HOME is not set",
                                dir.as_str()
                            )
                            .into(),
                        )
                    })?),
                };
                let spec = ClusterSpec::durable(
                    paths.path(Location::Database),
                    paths.path(Location::DatabasePassword),
                    paths.dir(Dir::Runtime).to_owned(),
                    paths.path(Location::Logs).join("postgres.log"),
                )
                .with_bin_dir(bin_dir);
                // The cluster's client runs its own runtime, which a thread
                // of this one cannot host.
                tokio::task::spawn_blocking(move || Cluster::start(&spec))
                    .await
                    .map_err(|e| ServeError::Database(e.into()))?
                    .map(Self::Managed)
                    .map_err(|e| ServeError::Database(ClusterFailure(e).into()))
            }
        }
    }

    fn target(&self) -> &Target {
        match self {
            Self::Managed(cluster) => cluster.target(),
            Self::External(target) => target,
        }
    }

    /// Shuts the managed cluster down, if there is one, and waits for it.
    /// There is nobody left to tell about a failure but the log.
    async fn stop(self) {
        let Self::Managed(cluster) = self else { return };
        match tokio::task::spawn_blocking(move || cluster.stop()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "stopping the managed PostgreSQL failed"),
            Err(error) => tracing::warn!(%error, "stopping the managed PostgreSQL failed"),
        }
    }
}

/// A setting that is not usable, and why.
#[derive(Debug)]
struct BadSetting {
    key: &'static str,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for BadSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.key, self.source)
    }
}

impl std::error::Error for BadSetting {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// A managed cluster that did not start, with the setting to change.
#[derive(Debug)]
struct ClusterFailure(ClusterError);

impl std::fmt::Display for ClusterFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)?;
        f.write_str(match &self.0 {
            ClusterError::NotInstalled(_) => {
                ". Install PostgreSQL 16 or newer, or set store.postgres_bin to the directory \
                 with its initdb, postgres and pg_ctl, or set store.database to a postgres:// \
                 URL for a server you run"
            }
            ClusterError::Root => {
                ". Run botd as a user other than root, or set store.database to a postgres:// \
                 URL for a server you run"
            }
            ClusterError::WrongVersion { .. } => {
                ". To run the version that made it, set store.postgres_bin to that version's \
                 directory"
            }
            ClusterError::Io { .. } | ClusterError::Failed(_) => "",
        })
    }
}

impl std::error::Error for ClusterFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// A started server: lock held, engine booted, socket bound.
pub struct Server {
    engine: Engine,
    listener: UnixListener,
    context: connection::Context,
    /// The hub's task, which holds the engine until it ends.
    hub: tokio::task::JoinHandle<()>,
    ledger: Arc<ProcessLedger>,
    /// The database, stopped after the engine has.
    database: Database,
    socket: PathBuf,
    record: PathBuf,
    bot_files: bots::BotFiles,
    // Held for the life of the server; the OS releases it on exit.
    _lock: File,
}

/// What booting a server makes, before the lock and the database go in.
struct Booted {
    engine: Engine,
    info: ServerInfo,
    hub: HubSender,
    hub_task: tokio::task::JoinHandle<()>,
    listener: UnixListener,
    record: PathBuf,
    bot_files: bots::BotFiles,
}

type HubSender = tokio::sync::mpsc::UnboundedSender<hub::Msg>;

impl Server {
    /// Takes the instance lock, boots the engine with the drivers
    /// `register` builds, folds the log and binds the local socket.
    pub async fn start(
        paths: &XdgPaths,
        config: &Config,
        register: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn ProviderDriver>>,
    ) -> Result<Self, ServeError> {
        let data = paths.dir(Dir::Data);
        private_dir(data)?;
        let lock_path = paths.path(Location::ServerLock);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&lock_path)
            .map_err(io_error(format!("opening {}", lock_path.display())))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(ServeError::AlreadyRunning { lock: lock_path });
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(io_error(format!("locking {}", lock_path.display()))(e));
            }
        }

        // The lock covers this data directory only. A server with another
        // one may own the socket; a socket nobody answers on is a dead
        // server's.
        let socket = paths.path(Location::Socket);
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return Err(ServeError::SocketInUse { socket });
        }

        let ledger_dir = paths.dir(Dir::State).join("processes");
        private_dir(paths.dir(Dir::State))?;
        let ledger =
            ProcessLedger::open(&ledger_dir, ServerInstanceId::random()).map_err(io_error(
                format!("opening the process ledger {}", ledger_dir.display()),
            ))?;
        let database = Database::open(paths, config).await?;
        // Whatever fails from here on, the database stops after everything
        // that used it.
        match Self::boot(paths, config, register, &ledger, &database, &socket).await {
            Ok(booted) => Ok(Self {
                context: connection::Context {
                    engine: booted.engine.clone(),
                    hub: booted.hub,
                    info: booted.info,
                    next: AtomicU64::new(0),
                    heartbeat: HEARTBEAT,
                },
                hub: booted.hub_task,
                engine: booted.engine,
                listener: booted.listener,
                ledger,
                database,
                socket,
                record: booted.record,
                bot_files: booted.bot_files,
                _lock: lock,
            }),
            Err(e) => {
                database.stop().await;
                Err(e)
            }
        }
    }

    /// Boots the engine on `database` and binds the socket. On an error the
    /// engine is stopped before it returns; the database is the caller's.
    async fn boot(
        paths: &XdgPaths,
        config: &Config,
        register: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn ProviderDriver>>,
        ledger: &Arc<ProcessLedger>,
        database: &Database,
        socket: &Path,
    ) -> Result<Booted, ServeError> {
        let drivers = register(ledger);
        let info = server_info(config, &drivers, &paths.path(Location::Asks));
        let bot_files = bots::BotFiles::new(paths, &info);
        bot_files.write_chief();
        let loaded = bot_files.load();
        let data = paths.dir(Dir::Data);
        let workdir = std::env::var_os("HOME").map_or_else(|| data.to_owned(), PathBuf::from);
        let (engine, boot) = Engine::start(EngineConfig {
            database: database.target().clone(),
            legacy_database: Some(paths.path(Location::LegacyDatabase)),
            durability: match config.store.durability {
                botd_config::value::Durability::Full => Durability::Full,
                botd_config::value::Durability::Normal => Durability::Normal,
            },
            ledger: Arc::clone(ledger),
            drivers,
            checkpoints: Arc::new(NoCheckpoints),
            workdir,
            asks: paths.path(Location::Asks),
            interrupt_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(60),
            session_idle_timeout: Duration::from_secs(300),
            memory: memory(paths, config),
            activity: live::activity(paths, config),
            bots: loaded.bots.clone(),
        })
        .await
        .map_err(ServeError::Engine)?;
        tracing::info!(?boot, "the engine started");
        // Before the hub folds the log, so a front end's first snapshot
        // already has the bots and their standing threads.
        for (bot, error) in engine.set_bots(loaded.bots, &loaded.unusable).await {
            tracing::error!(%bot, %error, "a bot could not be set up");
        }
        match Self::attach(paths, &engine, socket).await {
            Ok((hub, hub_task, listener, record)) => Ok(Booted {
                engine,
                info,
                hub,
                hub_task,
                listener,
                record,
                bot_files,
            }),
            Err(e) => {
                engine.shutdown().await;
                Err(e)
            }
        }
    }

    /// Starts the hub and binds the socket.
    async fn attach(
        paths: &XdgPaths,
        engine: &Engine,
        socket: &Path,
    ) -> Result<
        (
            HubSender,
            tokio::task::JoinHandle<()>,
            UnixListener,
            PathBuf,
        ),
        ServeError,
    > {
        let (hub, hub_task) = hub::start(engine.clone())
            .await
            .map_err(ServeError::Engine)?;
        let (listener, record) = bind(paths, socket)?;
        Ok((hub, hub_task, listener, record))
    }

    /// Sets the heartbeat interval the hello announces, for tests that
    /// cannot wait for the default.
    #[must_use]
    pub fn heartbeat(mut self, every: Duration) -> Self {
        self.context.heartbeat = every;
        self
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// A handle that applies the configuration's live keys while the
    /// server runs, which [`run`](Self::run) takes away.
    pub fn live_keys(&self) -> LiveKeys {
        LiveKeys::new(self.engine.clone())
    }

    /// Accepts connections until `shutdown` resolves, then closes every
    /// connection, stops the engine, which ends every provider session, and
    /// removes the socket and the runtime record.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        let bot_files = tokio::spawn(
            self.bot_files
                .clone()
                .follow(self.engine.clone(), BOT_FILES_EVERY),
        );
        let context = Arc::new(self.context);
        let mut connections = tokio::task::JoinSet::new();
        loop {
            while connections.try_join_next().is_some() {}
            tokio::select! {
                () = &mut shutdown => break,
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let caller = caller(&self.ledger, &stream);
                        let (reader, writer) = stream.into_split();
                        connections.spawn(connection::serve(Arc::clone(&context), reader, writer, caller));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "accepting a connection failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }
        connections.shutdown().await;
        bot_files.abort();
        // The last sender: the hub ends and lets go of the engine, so a
        // server started next in this process finds the ledger free.
        drop(context);
        let _ = self.hub.await;
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_file(&self.record);
        self.engine.shutdown().await;
        self.database.stop().await;
    }
}

/// Who a peer on the socket is, from its process and the provider
/// processes in the ledger.
fn caller(ledger: &ProcessLedger, stream: &UnixStream) -> Caller {
    let leaders = ledger.entries().map(|entries| {
        entries
            .iter()
            .map(|e| Leader {
                group: e.pgid,
                thread: e.thread,
            })
            .collect::<Vec<_>>()
    });
    let peer = stream
        .peer_cred()
        .ok()
        .and_then(|c| c.pid())
        .and_then(Peer::read);
    classify(peer.as_ref(), leaders.as_deref().ok())
}

/// A provider process in the ledger.
#[derive(Clone, Copy, Debug)]
struct Leader {
    group: i32,
    /// The thread it serves, when the entry says.
    thread: Option<ThreadId>,
}

/// What the server could learn about a peer process.
#[derive(Debug)]
struct Peer {
    /// Its process group.
    group: i32,
    /// Its parent, its parent's parent and so on, as far as they can be
    /// read. Empty where the system does not say.
    ancestors: Vec<i32>,
}

impl Peer {
    /// `None` when the process is gone, as when it connected and exited.
    fn read(pid: i32) -> Option<Self> {
        let group = rustix::process::Pid::from_raw(pid)
            .and_then(|pid| rustix::process::getpgid(Some(pid)).ok())?
            .as_raw_nonzero()
            .get();
        let mut ancestors = Vec::new();
        let mut at = pid;
        // A bound, in case a chain read while processes exit loops.
        while ancestors.len() < 64 {
            match parent(at) {
                Some(up) if up > 1 => {
                    ancestors.push(up);
                    at = up;
                }
                _ => break,
            }
        }
        Some(Self { group, ancestors })
    }
}

/// A process's parent, where `/proc` says.
fn parent(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold anything; the fields
    // after its last `)` are the state and then the parent.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// A peer is an agent when it runs in a provider's process group or
/// descends from a provider process. It fails closed: a peer the server
/// cannot identify, or a ledger it cannot read, makes an observer, never an
/// operator.
///
/// A process that leaves its provider's group with `setsid` and is
/// reparented by a double fork is not recognized; nor, where there is no
/// `/proc`, is one that only leaves the group. An agent in full-access mode
/// can act as the user in other ways anyway.
///
/// An agent's thread is the one of the provider process it runs in, or else
/// of the nearest of its ancestors that is one. An entry that names no
/// thread, such as one a probe wrote, gives the agent none, and the agent
/// reads nothing of the activity log.
fn classify(peer: Option<&Peer>, leaders: Option<&[Leader]>) -> Caller {
    let (Some(peer), Some(leaders)) = (peer, leaders) else {
        return Caller::Observer;
    };
    let leader = std::iter::once(peer.group)
        .chain(peer.ancestors.iter().copied())
        .find_map(|pid| leaders.iter().find(|l| l.group == pid));
    match leader {
        Some(leader) => Caller::Agent {
            thread: leader.thread,
        },
        None => Caller::Operator,
    }
}

/// Binds the socket, removing a dead server's, and writes the runtime
/// record.
fn bind(paths: &XdgPaths, socket: &Path) -> Result<(UnixListener, PathBuf), ServeError> {
    private_dir(paths.dir(Dir::Runtime))?;
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(io_error(format!("removing {}", socket.display()))(e));
        }
        _ => {}
    }
    let listener =
        UnixListener::bind(socket).map_err(io_error(format!("binding {}", socket.display())))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(io_error(format!("restricting {}", socket.display())))?;
    let record = paths.path(Location::RuntimeRecord);
    let body = serde_json::json!({
        "pid": std::process::id(),
        "socket": socket,
        "tcp": serde_json::Value::Null,
    });
    std::fs::write(&record, format!("{body:#}\n"))
        .map_err(io_error(format!("writing {}", record.display())))?;
    Ok((listener, record))
}

/// Creates `dir` readable only by its owner, or narrows an existing one.
fn private_dir(dir: &Path) -> Result<(), ServeError> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io_error(format!("creating {}", dir.display())))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(io_error(format!("restricting {}", dir.display())))
}

/// What `describe_server` answers: the registered instances and the
/// settings a new thread takes from `[threads]`.
fn server_info(config: &Config, drivers: &[Arc<dyn ProviderDriver>], asks: &Path) -> ServerInfo {
    let name = if config.server.name.is_empty() {
        rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned()
    } else {
        config.server.name.clone()
    };
    let providers: Vec<ProviderInfo> = drivers
        .iter()
        .map(|d| ProviderInfo {
            instance: d.instance().clone(),
            capabilities: d.capabilities().clone(),
        })
        .collect();
    let (provider, model) = match config.threads.default_model.parts() {
        Some((instance, model)) => (Some(ProviderInstanceId(instance.to_owned())), model),
        None => (providers.first().map(|p| p.instance.clone()), DEFAULT_MODEL),
    };
    let options = model_options(&config.threads.default_model_options);
    let permission_mode = permission_mode(config.threads.permission_mode.as_str());
    ServerInfo {
        name,
        providers,
        defaults: ThreadDefaults {
            provider,
            model: ModelSelection {
                model: ModelId(model.to_owned()),
                options,
            },
            permission_mode,
        },
        asks: asks.to_string_lossy().into_owned(),
    }
}

/// Model options as the engine takes them, every value as text.
fn model_options(
    options: &botd_config::value::ModelOptions,
) -> std::collections::BTreeMap<String, String> {
    options
        .0
        .iter()
        .map(|(k, v)| {
            let v = match v {
                botd_config::value::OptionValue::Str(s) => s.clone(),
                botd_config::value::OptionValue::Bool(b) => b.to_string(),
                botd_config::value::OptionValue::Int(n) => n.to_string(),
                botd_config::value::OptionValue::Float(x) => x.to_string(),
            };
            (k.clone(), v)
        })
        .collect()
}

/// The permission mode a configuration value names.
fn permission_mode(name: &str) -> PermissionMode {
    serde_json::from_value::<PermissionMode>(serde_json::Value::from(name))
        .unwrap_or(PermissionMode::ApprovalRequired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cluster_that_did_not_start_says_which_setting_to_change() {
        let failure = |error| ServeError::Database(ClusterFailure(error).into()).to_string();
        let not_installed = failure(ClusterError::NotInstalled("none found".to_owned()));
        assert!(not_installed.contains("none found"), "{not_installed}");
        assert!(
            not_installed.contains("store.postgres_bin"),
            "{not_installed}"
        );
        assert!(not_installed.contains("store.database"), "{not_installed}");
        let root = failure(ClusterError::Root);
        assert!(
            root.contains("root") && root.contains("store.database"),
            "{root}"
        );
        assert!(!root.contains("store.postgres_bin"), "{root}");
        let version = failure(ClusterError::WrongVersion {
            data_dir: "/data".into(),
            cluster: 15,
            binaries: 16,
            bin_dir: "/bin".into(),
        });
        assert!(
            version.contains("15") && version.contains("store.postgres_bin"),
            "{version}"
        );
        // Anything else is said as it is.
        let other = failure(ClusterError::Failed("it broke".to_owned()));
        assert_eq!(other, "the database: it broke");
    }

    fn peer(group: i32, ancestors: &[i32]) -> Peer {
        Peer {
            group,
            ancestors: ancestors.to_vec(),
        }
    }

    fn leader(group: i32, thread: Option<u128>) -> Leader {
        Leader {
            group,
            thread: thread.map(ThreadId::from_u128),
        }
    }

    #[test]
    fn a_peer_the_server_cannot_identify_is_an_observer() {
        let leaders = [leader(40, Some(1))];
        assert_eq!(classify(None, Some(&leaders)), Caller::Observer);
        assert_eq!(classify(Some(&peer(7, &[])), None), Caller::Observer);
    }

    #[test]
    fn a_provider_or_its_descendant_is_an_agent() {
        let leaders = [leader(40, Some(1))];
        let one = Some(ThreadId::from_u128(1));
        assert_eq!(
            classify(Some(&peer(40, &[])), Some(&leaders)),
            Caller::Agent { thread: one }
        );
        // Left the group with setsid, but its ancestors say where it came from.
        assert_eq!(
            classify(Some(&peer(77, &[60, 40, 9])), Some(&leaders)),
            Caller::Agent { thread: one }
        );
        assert_eq!(
            classify(Some(&peer(77, &[60, 9])), Some(&leaders)),
            Caller::Operator
        );
    }

    /// The thread is the one of the process the peer runs in, else of the
    /// nearest ancestor, and an entry with none gives the agent none.
    #[test]
    fn an_agent_has_the_thread_of_its_nearest_provider_process() {
        let leaders = [leader(40, Some(1)), leader(50, Some(2)), leader(60, None)];
        let thread = |n| Some(ThreadId::from_u128(n));
        assert_eq!(
            classify(Some(&peer(50, &[40])), Some(&leaders)),
            Caller::Agent { thread: thread(2) }
        );
        assert_eq!(
            classify(Some(&peer(77, &[50, 40])), Some(&leaders)),
            Caller::Agent { thread: thread(2) }
        );
        assert_eq!(
            classify(Some(&peer(77, &[40, 50])), Some(&leaders)),
            Caller::Agent { thread: thread(1) }
        );
        assert_eq!(
            classify(Some(&peer(77, &[60, 40])), Some(&leaders)),
            Caller::Agent { thread: None }
        );
    }

    #[test]
    fn this_process_has_a_readable_parent() {
        let me = Peer::read(i32::try_from(std::process::id()).unwrap()).unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(
                me.ancestors.first().copied(),
                Some(i32::try_from(std::os::unix::process::parent_id()).unwrap())
                    .filter(|p| *p > 1)
            );
        }
    }
}
