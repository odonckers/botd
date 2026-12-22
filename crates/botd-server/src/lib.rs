//! The botd server: hosts the engine, listens on the owner-only local
//! socket, and serves the wire protocol to every attached client.
//!
//! [`Server::start`] takes the instance lock beside the database, so two
//! servers never open one database, boots the engine with the harness
//! drivers the caller registers, folds the log, and binds the socket.
//! [`Server::run`] accepts connections until its shutdown future resolves.
//! A peer on the socket whose process belongs to a harness process group
//! this server started, or descends from a harness process, is an agent,
//! with no operator rights, and the thread of that process, which the
//! ledger records, is the one thread whose activity it may read. A peer the
//! server cannot identify is refused at hello. Other local peers are operators.

mod activity;
mod agent_command;
mod agent_tools;
mod bots;
mod captures;
mod configure;
mod connection;
mod devices;
mod hub;
mod info;
pub mod links;
mod live;
mod notify;
mod proposals;
mod summary;
mod tasks;
mod tls;
pub mod watch;

use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use botd_config::value::MaybePath;
use botd_config::{Config, Dir, Location, XdgPaths};
use botd_domain::{ProfileId, ThreadId};
use botd_engine::{
    Cluster, ClusterError, ClusterSpec, Durability, Engine, EngineConfig, EngineError,
    HarnessDriver, MemoryClient, MemoryDeadlines, MemoryTarget, NoCheckpoints, ProcessLedger,
    ServerInstanceId, Target, parent_of, runs_under_agent,
};

pub(crate) use connection::Caller;
use info::Info;
use tokio::net::{TcpListener, UnixListener, UnixStream};
use watch::Stamp;

pub use connection::HEARTBEAT;
pub use info::DEFAULT_MODEL;
pub use live::LiveKeys;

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
    let client = memory_target(paths, config).and_then(|t| MemoryClient::new(t, MEMORY_DEADLINES));
    if let Err(why) = &client {
        tracing::warn!(%why, "bots have no memory");
    }
    client
}

/// Where the memory server `memory.server` names is, or why there is none.
pub fn memory_target(paths: &XdgPaths, config: &Config) -> Result<MemoryTarget, String> {
    use botd_config::value::MemoryServer;
    Ok(match &config.memory.server {
        MemoryServer::Off => return Err("memory.server is `off`".to_owned()),
        MemoryServer::BotdMem => MemoryTarget::Socket(paths.path(Location::MemorySocket)),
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
    })
}

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> ServeError {
    let what = what.into();
    move |error| ServeError::Io { what, error }
}

/// Takes the instance lock beside the database, which keeps a second server
/// from running on this data directory and a maintenance command, `bot
/// backup` or `bot restore`, from running beside a server. `None` means
/// another process holds it. The lock is held while the file is, and the
/// operating system releases it when the process ends.
pub fn try_server_lock(paths: &XdgPaths) -> Result<Option<File>, ServeError> {
    private_dir(paths.dir(Dir::Data))?;
    let path = paths.path(Location::ServerLock);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(io_error(format!("opening {}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => {
            Err(io_error(format!("locking {}", path.display()))(e))
        }
    }
}

/// Whether a process holds the instance lock of `paths`, as a server does
/// while it runs. Nothing is created: a data directory with no lock file has
/// no server.
pub fn server_runs(paths: &XdgPaths) -> bool {
    let Ok(file) = File::open(paths.path(Location::ServerLock)) else {
        return false;
    };
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

/// Where the database is and how to reach it, from `store.database`. Nothing
/// is started or connected, so a command that works on the database without
/// a server, such as `botd backup`, asks for this and decides what to do.
pub enum DatabaseSpec {
    /// The cluster botd runs under the data directory.
    Managed(ClusterSpec),
    /// The server of a URL.
    External {
        target: Target,
        /// `store.postgres_bin`, not yet read: a server of the user's needs
        /// the directory only for the programs that work on it. See
        /// [`bin_dir`](Self::bin_dir).
        postgres_bin: MaybePath,
    },
}

impl DatabaseSpec {
    /// Reads `store.database`, and for the managed database
    /// `store.postgres_bin` too.
    pub fn new(paths: &XdgPaths, config: &Config) -> Result<Self, ServeError> {
        use botd_config::value::StoreDatabase;
        match &config.store.database {
            StoreDatabase::Url(url) => {
                let target = Target::from_url(url).map_err(|e| {
                    ServeError::Database(
                        BadSetting {
                            key: "store.database",
                            source: Box::new(e),
                        }
                        .into(),
                    )
                })?;
                Ok(Self::External {
                    target,
                    postgres_bin: config.store.postgres_bin.clone(),
                })
            }
            StoreDatabase::Managed => Ok(Self::Managed(
                ClusterSpec::durable(
                    paths.path(Location::Database),
                    paths.path(Location::DatabasePassword),
                    paths.dir(Dir::Runtime).to_owned(),
                    paths.path(Location::Logs).join("postgres.log"),
                )
                .with_bin_dir(bin_dir(
                    &config.store.postgres_bin,
                    std::env::var_os("HOME").map(PathBuf::from).as_deref(),
                )?),
            )),
        }
    }

    /// The directory `store.postgres_bin` names, for a server of the user's.
    /// It is read here and not by [`new`](Self::new), so a `~` in it with
    /// `HOME` unset fails the command that needs the programs, and no other.
    pub fn bin_dir(&self) -> Result<Option<PathBuf>, ServeError> {
        match self {
            Self::External { postgres_bin, .. } => bin_dir(
                postgres_bin,
                std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            ),
            Self::Managed(spec) => Ok(spec.bin_dir().map(Path::to_owned)),
        }
    }
}

fn bin_dir(setting: &MaybePath, home: Option<&Path>) -> Result<Option<PathBuf>, ServeError> {
    setting
        .get()
        .map(|dir| {
            dir.resolve(home).ok_or_else(|| {
                ServeError::Database(
                    format!(
                        "store.postgres_bin is {}, and HOME is not set",
                        dir.as_str()
                    )
                    .into(),
                )
            })
        })
        .transpose()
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
        match DatabaseSpec::new(paths, config)? {
            DatabaseSpec::External { target, .. } => Ok(Self::External(target)),
            DatabaseSpec::Managed(spec) => {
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
    /// The TCP listeners `[server] listen` names, with the certificate they
    /// serve. Empty when it names none.
    tcp: Vec<TcpListener>,
    tls: Option<tls::Tls>,
    context: connection::Context,
    /// The hub's task, which holds the engine until it ends.
    hub: tokio::task::JoinHandle<()>,
    /// `[notify]`, which the hub reads and a reload of the configuration
    /// replaces.
    notify: tokio::sync::watch::Sender<notify::Settings>,
    ledger: Arc<ProcessLedger>,
    /// The database, stopped after the engine has.
    database: Database,
    socket: PathBuf,
    record: PathBuf,
    info: Info,
    bot_files: Arc<bots::BotFiles>,
    /// What the bot files held before they were read, for the watch.
    bots_seen: Stamp,
    /// Where agents call back, when the loopback address could be bound.
    tools: Option<agent_tools::Endpoint>,
    // Held for the life of the server; the OS releases it on exit.
    _lock: File,
}

/// What booting a server makes, before the lock and the database go in.
struct Booted {
    engine: Engine,
    info: Info,
    hub: HubSender,
    hub_task: tokio::task::JoinHandle<()>,
    notify: tokio::sync::watch::Sender<notify::Settings>,
    listener: UnixListener,
    tcp: Vec<TcpListener>,
    tls: Option<tls::Tls>,
    devices: Arc<devices::Devices>,
    record: PathBuf,
    bot_files: Arc<bots::BotFiles>,
    bots_seen: Stamp,
    tools: Option<agent_tools::Endpoint>,
}

type HubSender = tokio::sync::mpsc::UnboundedSender<hub::Msg>;

impl Server {
    /// Takes the instance lock, boots the engine with the drivers
    /// `register` builds, folds the log and binds the local socket.
    pub async fn start(
        paths: &XdgPaths,
        config: &Config,
        register: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn HarnessDriver>>,
    ) -> Result<Self, ServeError> {
        let lock = try_server_lock(paths)?.ok_or_else(|| ServeError::AlreadyRunning {
            lock: paths.path(Location::ServerLock),
        })?;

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
                    info: booted.info.clone(),
                    next: AtomicU64::new(0),
                    heartbeat: HEARTBEAT,
                    paths: paths.clone(),
                    flags: Vec::new(),
                    devices: booted.devices,
                    proposals: None,
                    reviews: None,
                    dispatcher: None,
                },
                hub: booted.hub_task,
                notify: booted.notify,
                engine: booted.engine,
                listener: booted.listener,
                tcp: booted.tcp,
                tls: booted.tls,
                ledger,
                database,
                socket,
                record: booted.record,
                info: booted.info,
                bot_files: booted.bot_files,
                bots_seen: booted.bots_seen,
                tools: booted.tools,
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
        register: impl FnOnce(&Arc<ProcessLedger>) -> Vec<Arc<dyn HarnessDriver>>,
        ledger: &Arc<ProcessLedger>,
        database: &Database,
        socket: &Path,
    ) -> Result<Booted, ServeError> {
        let drivers = register(ledger);
        let identity = info::identity(config);
        let info = Info::new(info::server_info(
            config,
            &identity,
            &drivers,
            &paths.path(Location::Asks),
        ));
        let settings = bots::Settings::of(config);
        bots::write_chief(paths);
        // Taken before the files are read, so a change made while the
        // engine starts is seen.
        let bots_seen = bots::stamp(paths);
        // Bound first: the engine hands its address to the harnesses.
        let tools = match agent_tools::Endpoint::bind().await {
            Ok(endpoint) => Some(endpoint),
            Err(error) => {
                tracing::warn!(%error, "the agent tool endpoint could not be bound; threads run without the botd tools");
                None
            }
        };
        let data = paths.dir(Dir::Data);
        let workdir = std::env::var_os("HOME").map_or_else(|| data.to_owned(), PathBuf::from);
        let (engine, boot) = Engine::start(EngineConfig {
            identity: identity.clone(),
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
            max_sessions: config
                .profiles
                .iter()
                .map(|(name, profile)| {
                    (ProfileId(name.clone()), profile.settings.max_sessions.get())
                })
                .collect(),
            memory: memory(paths, config),
            activity: live::activity(paths, config),
            bots: bots::read(paths, &info, &settings, &identity),
            tool_endpoint: tools.as_ref().map(|t| t.url().to_owned()),
        })
        .await
        .map_err(ServeError::Engine)?;
        engine.set_project_models(info::project_models(
            paths.clone(),
            Vec::new(),
            info.clone(),
        ));
        // The engine has set the bots up, and reported the ones it could
        // not, before the hub folds the log, so a front end's first
        // snapshot has the bots and their standing threads.
        tracing::info!(
            reaped = ?boot.reaped,
            recovered = boot.recovered,
            effects = boot.effects,
            unrecovered = ?boot.unrecovered,
            "the engine started"
        );
        let (notify, settings_rx) = tokio::sync::watch::channel(notify::Settings::of(config));
        match Self::attach(paths, config, &engine, settings_rx, socket).await {
            Ok(Attached {
                hub,
                hub_task,
                listener,
                tcp,
                tls,
                devices,
                record,
            }) => Ok(Booted {
                notify,
                bot_files: bots::BotFiles::new(paths, &info, &engine, settings),
                engine,
                info,
                hub,
                hub_task,
                listener,
                tcp,
                tls,
                devices,
                record,
                bots_seen,
                tools,
            }),
            Err(e) => {
                engine.shutdown().await;
                Err(e)
            }
        }
    }

    /// Opens the device registry, binds the TCP listeners `[server]
    /// listen` names, starts the hub and binds the socket.
    async fn attach(
        paths: &XdgPaths,
        config: &Config,
        engine: &Engine,
        settings: tokio::sync::watch::Receiver<notify::Settings>,
        socket: &Path,
    ) -> Result<Attached, ServeError> {
        let identity = engine.identity();
        let devices = devices::Devices::open(
            paths.path(Location::Devices),
            identity.owner().clone(),
            identity.daemon().to_string(),
            device_role(config),
        )
        .map_err(|e| ServeError::Io {
            what: "the device registry".to_owned(),
            error: io::Error::other(e),
        })?;
        let (tcp, tls) = listen(paths, config, identity.daemon().as_str(), &devices).await?;
        let addresses: Vec<String> = tcp
            .iter()
            .filter_map(|l| l.local_addr().ok())
            .map(|a| a.to_string())
            .collect();
        let (hub, hub_task) = hub::start(paths.path(Location::BotHomes), engine.clone(), settings)
            .await
            .map_err(ServeError::Engine)?;
        let (listener, record) = bind(paths, socket, &addresses)?;
        Ok(Attached {
            hub,
            hub_task,
            listener,
            tcp,
            tls,
            devices: Arc::new(devices),
            record,
        })
    }

    /// Sets the heartbeat interval the hello announces, for tests that
    /// cannot wait for the default.
    #[must_use]
    pub fn heartbeat(mut self, every: Duration) -> Self {
        self.context.heartbeat = every;
        self
    }

    /// Sets the flags the server was started with, which stay in force over
    /// the configuration `describe_server` loads for a project.
    #[must_use]
    pub fn flags(mut self, flags: Vec<String>) -> Self {
        self.engine.set_project_models(info::project_models(
            self.context.paths.clone(),
            flags.clone(),
            self.info.clone(),
        ));
        self.context.flags = flags;
        self
    }

    /// Attach a single local operator sender. No client supplies a path.
    pub fn peer_sender(&mut self, path: &std::path::Path, config: &Config) -> std::io::Result<()> {
        if self.context.dispatcher.is_some() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        self.context.dispatcher = Some(links::sender::dispatch::Dispatcher::open(path, config)?);
        Ok(())
    }

    /// Attach a dedicated operator decision journal before serving requests.
    /// The caller supplies authenticated peer frames separately.
    pub fn peer_reviews(
        &mut self,
        journal: links::decisions::Decisions,
    ) -> std::io::Result<links::PeerReviews> {
        if self.context.reviews.is_some() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let reviews = links::PeerReviews::new(self.engine.clone(), journal)?;
        self.context.reviews = Some(reviews.clone());
        Ok(reviews)
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The addresses the TCP listeners are bound to, empty when `[server]
    /// listen` names none.
    pub fn tcp_addresses(&self) -> Vec<std::net::SocketAddr> {
        self.tcp
            .iter()
            .filter_map(|l| l.local_addr().ok())
            .collect()
    }

    /// A handle that applies the configuration's live keys while the
    /// server runs, which [`run`](Self::run) takes away.
    pub fn live_keys(&self) -> LiveKeys {
        LiveKeys::new(
            self.engine.clone(),
            self.info.clone(),
            Arc::clone(&self.bot_files),
            self.notify.clone(),
            Arc::clone(&self.context.devices),
        )
    }

    /// Accepts connections until `shutdown` resolves, then closes every
    /// connection, stops the engine, which ends every harness session, and
    /// removes the socket and the runtime record.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        let bot_files =
            tokio::spawn(Arc::clone(&self.bot_files).follow(BOT_FILES_EVERY, self.bots_seen));
        let tools = self
            .tools
            .map(|endpoint| tokio::spawn(endpoint.serve(self.engine.clone())));
        let context = Arc::new(self.context);
        let mut connections = tokio::task::JoinSet::new();
        let mut tcp = tokio::task::JoinSet::new();
        if let Some(tls) = &self.tls {
            let unauthenticated = Arc::new(tokio::sync::Semaphore::new(MAX_UNAUTHENTICATED));
            for listener in self.tcp {
                tcp.spawn(accept_tcp(
                    listener,
                    tls.acceptor.clone(),
                    tls.fingerprint,
                    Arc::clone(&context),
                    Arc::clone(&unauthenticated),
                ));
            }
        }
        let last_seen = tokio::spawn(flush_last_seen(Arc::clone(&context.devices)));
        loop {
            while connections.try_join_next().is_some() {}
            tokio::select! {
                () = &mut shutdown => break,
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let Some(cred) = owner_peer(&stream, rustix::process::geteuid().as_raw()) else {
                            tracing::warn!("refused local connection without matching account credentials");
                            continue;
                        };
                        let caller = caller(&self.ledger, cred.pid());
                        let (reader, writer) = stream.into_split();
                        connections.spawn(connection::serve(Arc::clone(&context), reader, writer, connection::Peer::Local(caller)));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "accepting a connection failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }
        // Each acceptor holds its own connections, which end with it.
        tcp.shutdown().await;
        connections.shutdown().await;
        last_seen.abort();
        let _ = last_seen.await;
        let devices = Arc::clone(&context.devices);
        let _ = tokio::task::spawn_blocking(move || devices.flush()).await;
        bot_files.abort();
        // They hold the engine until they are gone.
        let _ = bot_files.await;
        if let Some(tools) = tools {
            tools.abort();
            let _ = tools.await;
        }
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

/// The socket path alone cannot establish the peer's account. In particular,
/// never grant observer access when the kernel cannot identify that account.
fn owner_peer(stream: &UnixStream, owner: u32) -> Option<tokio::net::unix::UCred> {
    // Tokio reports a synthetic zero on targets without peer credentials.
    if cfg!(any(
        target_os = "espidf",
        target_os = "fuchsia",
        target_os = "hurd",
        target_os = "nuttx",
        target_os = "vita"
    )) {
        return None;
    }
    let cred = stream.peer_cred().ok()?;
    (owner != u32::MAX && cred.uid() == owner).then_some(cred)
}

/// Who a peer on the socket is, from its process and the harness
/// processes in the ledger.
fn caller(ledger: &ProcessLedger, pid: Option<i32>) -> Caller {
    let leaders = ledger.entries().map(|entries| {
        entries
            .iter()
            .map(|e| Leader {
                group: e.pgid,
                thread: e.thread,
            })
            .collect::<Vec<_>>()
    });
    let peer = pid.and_then(Peer::read);
    classify(peer.as_ref(), leaders.as_deref().ok())
}

/// A harness process in the ledger.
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
    /// Whether it, or a process above it, carries the marker botd puts in
    /// the environment of every agent it runs.
    marked: bool,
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
            match parent_of(at) {
                Some(up) if up > 1 => {
                    ancestors.push(up);
                    at = up;
                }
                _ => break,
            }
        }
        Some(Self {
            group,
            ancestors,
            marked: runs_under_agent(pid),
        })
    }
}

/// A peer is an agent when it runs in a harness's process group or
/// descends from a harness process. It fails closed: a peer the server
/// cannot identify, or a ledger it cannot read, yields the local observer
/// classification that the hello exchange refuses.
///
/// On Linux and macOS, a process that leaves its harness's group with
/// `setsid` can still be identified by its ancestors or by the marker in
/// their environment. A process that also loses its marked ancestors and
/// has no marker of its own goes unrecognized.
///
/// An agent's thread is the one of the harness process it runs in, or else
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
        // The marker names no thread, so the agent can read and change
        // nothing; it is not taken for the person.
        None if peer.marked => Caller::Agent { thread: None },
        None => Caller::Operator,
    }
}

/// What attaching makes.
struct Attached {
    hub: HubSender,
    hub_task: tokio::task::JoinHandle<()>,
    listener: UnixListener,
    tcp: Vec<TcpListener>,
    tls: Option<tls::Tls>,
    devices: Arc<devices::Devices>,
    record: PathBuf,
}

/// `[server] default_device_role`, as the protocol names it.
fn device_role(config: &Config) -> botd_protocol::DeviceRole {
    match config.server.default_device_role {
        botd_config::value::DeviceRole::Operator => botd_protocol::DeviceRole::Operator,
        botd_config::value::DeviceRole::Observer => botd_protocol::DeviceRole::Observer,
    }
}

/// Binds a TCP listener on each address `[server] listen` names, with the
/// server's certificate, made first when there is none. Nothing when it
/// names none: no certificate is made and no port is opened.
async fn listen(
    paths: &XdgPaths,
    config: &Config,
    name: &str,
    devices: &devices::Devices,
) -> Result<(Vec<TcpListener>, Option<tls::Tls>), ServeError> {
    if config.server.listen.is_empty() {
        return Ok((Vec::new(), None));
    }
    let tls = tls::load_or_create(&paths.path(Location::ServerTls), name)?;
    let mut listeners = Vec::new();
    for address in &config.server.listen {
        let listener = TcpListener::bind(address.as_str())
            .await
            .map_err(io_error(format!("listening on {}", address.as_str())))?;
        tracing::info!(address = ?listener.local_addr().ok(), fingerprint = %tls.fingerprint, "listening on TCP");
        listeners.push(listener);
    }
    devices.listen(devices::Listening {
        fingerprint: tls.fingerprint,
        addresses: listeners
            .iter()
            .filter_map(|l| l.local_addr().ok())
            .map(|a| a.to_string())
            .collect(),
    });
    Ok((listeners, Some(tls)))
}

/// How many TCP connections may be between their accept and an
/// authenticated hello at once, across every listener. One past it is
/// closed as soon as it is accepted.
const MAX_UNAUTHENTICATED: usize = 64;
/// How long a TCP connection has from its accept to finish the TLS
/// handshake and send its hello.
const TCP_HELLO_WITHIN: Duration = Duration::from_secs(10);
/// How often when devices were last seen is written to disk.
const LAST_SEEN_EVERY: Duration = Duration::from_mins(1);

/// Accepts TLS connections on one listener until it is aborted, and with
/// it every connection it accepted. `unauthenticated` holds the places for
/// connections that have not authenticated yet.
async fn accept_tcp(
    listener: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    fingerprint: botd_protocol::pairing::Fingerprint,
    context: Arc<connection::Context>,
    unauthenticated: Arc<tokio::sync::Semaphore>,
) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((stream, peer)) => {
                let Ok(permit) = Arc::clone(&unauthenticated).try_acquire_owned() else {
                    tracing::debug!(%peer, "too many connections are authenticating: closed one");
                    continue;
                };
                let _ = stream.set_nodelay(true);
                let (acceptor, context) = (acceptor.clone(), Arc::clone(&context));
                let deadline = tokio::time::Instant::now() + TCP_HELLO_WITHIN;
                connections.spawn(async move {
                    let tls = match tokio::time::timeout_at(deadline, acceptor.accept(stream)).await
                    {
                        Ok(Ok(tls)) => tls,
                        Ok(Err(error)) => {
                            return tracing::debug!(%peer, %error, "a TLS handshake failed");
                        }
                        Err(_) => return tracing::debug!(%peer, "a TLS handshake timed out"),
                    };
                    let (reader, writer) = tokio::io::split(tls);
                    let tcp = connection::Peer::Tcp(connection::Tcp {
                        fingerprint,
                        from: peer.ip(),
                        deadline,
                        permit,
                    });
                    connection::serve(context, reader, writer, tcp).await;
                });
            }
            Err(error) => {
                tracing::warn!(%error, "accepting a TCP connection failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Writes when devices were last seen every [`LAST_SEEN_EVERY`], off the
/// async threads, until it is aborted.
async fn flush_last_seen(devices: Arc<devices::Devices>) {
    let mut every = tokio::time::interval(LAST_SEEN_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let devices = Arc::clone(&devices);
        let _ = tokio::task::spawn_blocking(move || devices.flush()).await;
    }
}

/// Binds the socket, removing a dead server's, and writes the runtime
/// record, which names `tcp`, the addresses the TCP listeners are bound to.
fn bind(
    paths: &XdgPaths,
    socket: &Path,
    tcp: &[String],
) -> Result<(UnixListener, PathBuf), ServeError> {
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
        "tcp": tcp,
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

#[cfg(test)]
mod tests {
    use botd_config::value::Scalar;

    use super::*;

    #[test]
    fn postgres_bin_is_read_when_the_programs_are_wanted_and_fails_there() {
        let setting = |text| MaybePath::parse_str(text).unwrap();
        let home = Path::new("/home/you");
        assert_eq!(bin_dir(&setting(""), None).unwrap(), None);
        assert_eq!(
            bin_dir(&setting("~/pg/bin"), Some(home)).unwrap(),
            Some(PathBuf::from("/home/you/pg/bin"))
        );
        let lost = bin_dir(&setting("~/pg/bin"), None).unwrap_err().to_string();
        assert!(lost.contains("HOME is not set"), "{lost}");
        // A server of the user's holds the setting as it was written, and
        // asking for the programs is what reads it.
        let target = Target::from_url("postgresql://botd@db.example/botd").unwrap();
        let spec = DatabaseSpec::External {
            target,
            postgres_bin: setting("/opt/pg/bin"),
        };
        assert_eq!(spec.bin_dir().unwrap(), Some(PathBuf::from("/opt/pg/bin")));
    }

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

    #[tokio::test]
    async fn the_local_account_gate_precedes_the_hello_and_role_assignment() {
        let (stream, _silent_peer) = UnixStream::pair().unwrap();
        let uid = rustix::process::geteuid().as_raw();
        assert_eq!(owner_peer(&stream, uid).unwrap().uid(), uid);
        assert!(owner_peer(&stream, uid ^ 1).is_none());
        assert!(owner_peer(&stream, u32::MAX).is_none());
    }

    fn peer(group: i32, ancestors: &[i32]) -> Peer {
        Peer {
            group,
            ancestors: ancestors.to_vec(),
            marked: false,
        }
    }

    fn leader(group: i32, thread: Option<u128>) -> Leader {
        Leader {
            group,
            thread: thread.map(ThreadId::from_u128),
        }
    }

    #[test]
    fn a_same_account_peer_without_process_details_is_an_observer() {
        let leaders = [leader(40, Some(1))];
        assert_eq!(classify(None, Some(&leaders)), Caller::Observer);
        assert_eq!(classify(Some(&peer(7, &[])), None), Caller::Observer);
    }

    #[test]
    fn a_peer_marked_as_an_agent_is_never_the_operator() {
        let leaders = [leader(40, Some(1))];
        let marked = Peer {
            marked: true,
            ..peer(77, &[60, 9])
        };
        assert_eq!(
            classify(Some(&marked), Some(&leaders)),
            Caller::Agent { thread: None }
        );
    }

    #[test]
    fn a_harness_or_its_descendant_is_an_agent() {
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
    fn an_agent_has_the_thread_of_its_nearest_harness_process() {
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
