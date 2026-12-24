//! `botd` and the one place harness adapters are named.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use botd_client::domain::ProfileId;
use botd_config::value::{Api, CredentialPath, HarnessKind};
use botd_config::{Config, Dir, Effective, Location, Profile, XdgPaths};
use botd_engine::{Environment, HarnessDriver, ProcessLedger};
use botd_server::{ServeError, Server};

use crate::exit;

#[cfg(feature = "local-codex")]
mod codex;

/// What a harness process gets from the server's own environment without
/// the profile naming it: the login basics, and the machine's proxy and
/// certificate settings, without which a harness behind a proxy cannot
/// reach its API. The `XDG_*` directories go too, so that a `botd` command
/// the agent runs finds the same socket, configuration and data as this
/// server does.
const BASICS: [&str; 20] = [
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "PATH",
    "HOME",
    "USER",
    "SHELL",
    "LANG",
    "TERM",
    "TMPDIR",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "NODE_EXTRA_CA_CERTS",
];

/// Builds a driver for every enabled profile this build has an
/// adapter for, in the order of [`preference`]. This is the only place
/// adapters are named.
///
/// The built-in `claude` and `codex` profiles exist with no configuration.
/// `pi` exists only when its table is written.
/// `mistral` is known by name but exists only when its table is written, so
/// no ACP agent is started for a user who never configured one.
/// One that `configured` does not name registers only when it can, and is
/// skipped quietly otherwise, so a first run with `claude` on `PATH` and no
/// config file has a harness. A configured profile that cannot register
/// says why.
pub fn register(
    config: &Config,
    configured: &BTreeSet<String>,
    ledger: &Arc<ProcessLedger>,
    data_dir: &Path,
) -> Vec<Arc<dyn HarnessDriver>> {
    let credentials = credentials(config);
    let mut profiles: Vec<_> = config.profiles.iter().collect();
    profiles.sort_by_key(|(_, profile)| preference(profile.harness));
    let drivers: Vec<_> = profiles
        .into_iter()
        .filter(|(_, profile)| profile.settings.enabled)
        .filter_map(|(name, profile)| {
            let driver = match profile.harness {
                HarnessKind::Claude => claude(name, profile, ledger),
                #[cfg(feature = "local-codex")]
                HarnessKind::Codex => codex::local(name, profile, ledger, config, configured),
                #[cfg(not(feature = "local-codex"))]
                HarnessKind::Codex => Err("this build has no codex adapter".to_owned()),
                HarnessKind::Pi => pi(name, profile, ledger, data_dir),
                HarnessKind::Acp => acp(name, profile, ledger),
                HarnessKind::Botd => loop_driver(name, profile, ledger, data_dir, &credentials),
            };
            driver
                .inspect_err(|why| {
                    if configured.contains(name) {
                        eprintln!("botd: profile `{name}` is not available: {why}");
                    }
                })
                .ok()
        })
        .collect();
    if drivers.is_empty() {
        eprintln!(
            "botd: no profile can run sessions: configure a provider under \
             [providers.<provider>] and a profile with `harness = \"botd\"` under \
             [profiles.<profile>], or install Claude Code so `claude` is on PATH"
        );
    }
    drivers
}

/// Where a harness's profiles come in the order profiles are registered,
/// which makes the first one the default for a thread that names none.
/// The two main paths come first: the botd harness, on an inference
/// provider you chose, then any ACP agent. The fallbacks, programs that
/// bring a vendor's own agent and sign-in, come after them.
/// Within a harness, profiles keep the order of their names.
const fn preference(harness: HarnessKind) -> u8 {
    match harness {
        HarnessKind::Botd => 0,
        HarnessKind::Acp => 1,
        HarnessKind::Pi => 2,
        HarnessKind::Claude => 3,
        HarnessKind::Codex => 4,
    }
}

/// The profiles some configuration layer names, enabled or not.
fn configured_instances(effective: &Effective) -> BTreeSet<String> {
    effective
        .settings()
        .filter_map(|s| {
            let rest = s.key.strip_prefix("profiles.")?;
            Some(rest.split('.').next()?.to_owned())
        })
        .collect()
}

fn claude(
    name: &str,
    profile: &Profile,
    ledger: &Arc<ProcessLedger>,
) -> Result<Arc<dyn HarnessDriver>, String> {
    let program = executable(&profile.binary)?;
    let mut env = environment(profile)?;
    if let Some(dir) = home(profile)? {
        env.configured
            .retain(|(name, _)| name != "CLAUDE_CONFIG_DIR");
        env.configured
            .push(("CLAUDE_CONFIG_DIR".into(), dir.into_os_string()));
    }
    if !profile.settings.args.is_empty() {
        eprintln!(
            "botd: profile `{name}`: `args` is ignored: the Claude Code adapter \
             builds the command line itself"
        );
    }
    Ok(botd_harness_claude::driver(
        ProfileId(name.to_owned()),
        program,
        &env,
        Arc::clone(ledger),
    ))
}

/// The driver of a pi instance, which keeps its session files under
/// `data_dir`. It starts no process until a probe or a session needs one.
fn pi(
    name: &str,
    profile: &Profile,
    ledger: &Arc<ProcessLedger>,
    data_dir: &Path,
) -> Result<Arc<dyn HarnessDriver>, String> {
    let settings = botd_harness_pi::Settings {
        program: executable(&profile.binary)?,
        env: environment(profile)?,
        home: home(profile)?,
        data_dir: data_dir.to_owned(),
    };
    if !profile.settings.args.is_empty() {
        eprintln!(
            "botd: profile `{name}`: `args` is ignored: the pi adapter builds the \
             command line itself"
        );
    }
    Ok(botd_harness_pi::driver(
        ProfileId(name.to_owned()),
        settings,
        Arc::clone(ledger),
    ))
}

/// The driver of an ACP agent. It asks the agent what it can do once, so
/// the server waits for the agent here, for at most the adapter's deadline.
/// The server runs on a multi-threaded runtime, so blocking this thread
/// leaves the others running.
fn acp(
    name: &str,
    profile: &Profile,
    ledger: &Arc<ProcessLedger>,
) -> Result<Arc<dyn HarnessDriver>, String> {
    let settings = botd_harness_acp::Settings {
        program: executable(&profile.binary)?,
        args: profile.settings.args.iter().map(OsString::from).collect(),
        env: environment(profile)?,
        home: home(profile)?,
    };
    let driver = botd_harness_acp::driver(ProfileId(name.to_owned()), settings, Arc::clone(ledger));
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(driver))
}

/// The driver of a `botd` profile, which keeps its conversations under
/// `data_dir`. It reads its provider's key now and sends nothing until a
/// turn runs.
fn loop_driver(
    name: &str,
    profile: &Profile,
    ledger: &Arc<ProcessLedger>,
    data_dir: &Path,
    credentials: &Credentials,
) -> Result<Arc<dyn HarnessDriver>, String> {
    let provider = profile
        .provider
        .as_ref()
        .ok_or_else(|| "the profile has no `provider`".to_owned())?;
    let key = match provider.settings.key_file.as_ref() {
        Some(path) => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let path = path
                .resolve(home.as_deref())
                .ok_or_else(|| format!("{}: HOME is not set", path.as_str()))?;
            Some(secret_file(&path).map_err(|e| format!("provider `{}`: {e}", provider.name))?)
        }
        None => None,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let search = profile
        .settings
        .search
        .get()
        .map(|path| {
            path.resolve(home.as_deref())
                .ok_or_else(|| format!("{}: HOME is not set", path.as_str()))
        })
        .transpose()?;
    let settings = botd_harness_botd::Settings {
        api: match provider.api {
            Api::Mistral => botd_harness_botd::Api::Mistral,
            Api::Openai => botd_harness_botd::Api::Openai,
        },
        base_url: provider.base_url.clone(),
        key,
        env: environment(profile)?,
        search,
        fetch_allow: profile.settings.fetch_allow.clone(),
        protected_files: credentials.files.clone(),
        secrets: credentials.secrets.clone(),
        data_dir: data_dir.to_owned(),
        default_model: Some(provider.settings.model.clone()).filter(|m| !m.is_empty()),
    };
    botd_harness_botd::driver(ProfileId(name.to_owned()), settings, Arc::clone(ledger))
}

/// What every `botd` profile keeps from its model: the credential files of
/// all configured profiles and providers, enabled or not, and the secret
/// values in them. A page the model reads must not be able to send it to
/// another profile's key, so its file tools refuse the files, and whatever a tool
/// brings back is stripped of the values.
struct Credentials {
    files: Vec<PathBuf>,
    secrets: Vec<String>,
}

fn credentials(config: &Config) -> Credentials {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut found = Credentials {
        files: Vec::new(),
        secrets: Vec::new(),
    };
    for settings in config.profiles.values().map(|i| &i.settings) {
        for path in settings
            .env_files
            .values()
            .filter_map(|p| p.resolve(home.as_deref()))
        {
            // A file that cannot be read is still closed to the file tools.
            if let Ok(text) = secret_file(&path) {
                found.secrets.push(text);
            }
            found.files.push(path);
        }
        found
            .secrets
            .extend(settings.env.values().map(|v| v.expose_secret().to_owned()));
        found.secrets.extend(
            settings
                .inherit_env
                .iter()
                .filter_map(|name| std::env::var(name.as_str()).ok()),
        );
    }
    for path in config
        .providers
        .values()
        .filter_map(|p| p.settings.key_file.as_ref()?.resolve(home.as_deref()))
    {
        if let Ok(text) = secret_file(&path) {
            found.secrets.push(text);
        }
        found.files.push(path);
    }
    found
}

/// `binary` as an absolute path to an executable file: a path as given,
/// or a name looked up on the server's `PATH`.
fn executable(binary: &str) -> Result<PathBuf, String> {
    let runnable = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if binary.contains('/') {
        let path = std::path::absolute(binary).map_err(|e| format!("{binary}: {e}"))?;
        return if runnable(&path) {
            Ok(path)
        } else {
            Err(format!("{} is not an executable file", path.display()))
        };
    }
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(binary))
        .find(|path| runnable(path))
        .ok_or_else(|| format!("`{binary}` is not on PATH"))
}

/// The profile's `home`, resolved: the folder its CLI keeps its config and
/// sign-in in.
fn home(profile: &Profile) -> Result<Option<PathBuf>, String> {
    let Some(dir) = profile.settings.home.get() else {
        return Ok(None);
    };
    let user_home = std::env::var_os("HOME").map(PathBuf::from);
    dir.resolve(user_home.as_deref())
        .map(Some)
        .ok_or_else(|| format!("{}: HOME is not set", dir.as_str()))
}

/// The profile's environment: the basics from the server's own, then what
/// its configuration sets, in rising precedence: `inherit_env`, `env`,
/// and `env_files`. Each file in `env_files` is read now and refused when
/// other users can read it.
fn environment(profile: &Profile) -> Result<Environment, String> {
    let settings = &profile.settings;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let resolve = |path: &CredentialPath| {
        path.resolve(home.as_deref())
            .ok_or_else(|| format!("{}: HOME is not set", path.as_str()))
    };
    let mut configured: BTreeMap<OsString, OsString> = BTreeMap::new();
    for name in &settings.inherit_env {
        if let Some(value) = std::env::var_os(name.as_str()) {
            configured.insert(name.as_str().into(), value);
        }
    }
    for (name, value) in &settings.env {
        configured.insert(name.into(), value.expose_secret().into());
    }
    for (name, path) in &settings.env_files {
        configured.insert(name.into(), secret_file(&resolve(path)?)?.into());
    }
    Ok(Environment {
        inherited: BASICS
            .iter()
            .filter_map(|name| std::env::var_os(name).map(|v| ((*name).into(), v)))
            .collect(),
        configured: configured.into_iter().collect(),
    })
}

/// A credential file's text, less its line ending. Refused unless it is a
/// regular file owned by this user that no other user can read or write,
/// as ssh requires of a key. The checks are made on the open file, and the
/// text is read from it, so the file cannot be swapped between the two.
fn secret_file(path: &Path) -> Result<String, String> {
    use rustix::fs::{Mode, OFlags};
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;

    let shown = path.display();
    let failed = |e: &dyn std::fmt::Display| format!("{shown}: {e}");
    // Non-blocking, so a FIFO planted at the path cannot hang the server.
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file =
        std::fs::File::from(rustix::fs::open(path, flags, Mode::empty()).map_err(|e| failed(&e))?);
    let meta = file.metadata().map_err(|e| failed(&e))?;
    if !meta.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(format!(
            "{shown} belongs to another user; it must be yours, readable only by you"
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} is open to other users; make it yours alone with `chmod 600 {shown}`"
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| failed(&e))?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}

#[derive(clap::Args)]
pub struct Serve {
    /// Attach one local sender profile for operator dispatch from active tasks.
    #[arg(long = "peer-sender", value_name = "DIRECTORY")]
    sender: Option<PathBuf>,
    /// Receive queued handoffs on loopback using an enrolled private profile.
    #[arg(
        long = "peer-receiver",
        value_name = "DIRECTORY",
        conflicts_with = "directory"
    )]
    receiver: Option<PathBuf>,
    /// Attach an existing private peer decision directory for historical reads.
    #[arg(long = "peer-history", value_name = "DIRECTORY", requires_all = ["issuer", "key"])]
    directory: Option<PathBuf>,
    /// Receiver issuer UUID from the trusted enrollment record.
    #[arg(long = "peer-issuer", value_name = "UUID", requires = "directory")]
    issuer: Option<uuid::Uuid>,
    /// Pinned receiver public key fingerprint as 64 hexadecimal digits.
    #[arg(long = "peer-key", value_name = "SHA256", requires = "directory", value_parser = parse_fingerprint)]
    key: Option<[u8; 32]>,
}

fn parse_fingerprint(value: &str) -> Result<[u8; 32], String> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected 64 hexadecimal digits".into());
    }
    let mut key = [0; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(key)
}

impl Serve {
    fn receiver_profile(
        &self,
        config: &Config,
    ) -> std::io::Result<Option<botd_server::links::profile::ReceiverProfile>> {
        self.receiver
            .as_ref()
            .map(|path| botd_server::links::profile::ReceiverProfile::open(path, config))
            .transpose()
    }

    fn history(
        &self,
        config: &Config,
    ) -> std::io::Result<Option<botd_server::links::decisions::Decisions>> {
        match (&self.directory, self.issuer, self.key) {
            (None, None, None) => Ok(None),
            (Some(directory), Some(issuer), Some(key)) => {
                botd_server::links::decisions::Decisions::open_history(
                    directory, config, issuer, key,
                )
                .map(Some)
            }
            _ => Err(std::io::ErrorKind::InvalidInput.into()),
        }
    }
}

/// Runs the server in the foreground until SIGINT or SIGTERM.
pub fn serve(args: &Serve, flags: &[String]) -> ExitCode {
    if (args.sender.is_some() || args.receiver.is_some() || args.directory.is_some())
        && let Err(code) = crate::peer_admin::require_owner()
    {
        return code;
    }
    run_server(args, flags)
}

fn detach_if_background() {
    // Started in the background, as auto-start does with no standard
    // input, the server leaves the session of the terminal it came from,
    // so closing that terminal does not end it. Under a service manager it
    // already leads its own session, and this fails harmlessly.
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        let _ = rustix::process::setsid();
    }
}

fn run_server(args: &Serve, flags: &[String]) -> ExitCode {
    detach_if_background();
    let paths = match paths("botd") {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    // The file as it is when the server loads it, for the watch to compare
    // with. Taken first, so a change that comes after is never missed, and
    // at worst one that came between is applied again.
    let loaded = botd_server::watch::Stamp::of_file(&paths.path(Location::ConfigFile));
    let effective = match load_in("botd", &paths, flags) {
        Ok(effective) => effective,
        Err(code) => return code,
    };
    let configured = configured_instances(&effective);
    let config = effective.config;
    let receiver = match args.receiver_profile(&config) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("botd: could not open peer receiver: {error}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    let history = match args.history(&config) {
        Ok(history) => history,
        Err(error) => {
            eprintln!("botd: could not open peer decision history: {error}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    let data_dir = paths.dir(Dir::Data).to_owned();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("botd: starting the async runtime: {e}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    runtime.block_on(async {
        let mut server = match Server::start(&paths, &config, |ledger| {
            register(&config, &configured, ledger, &data_dir)
        })
        .await
        {
            Ok(server) => server.flags(flags.to_vec()),
            Err(e @ (ServeError::AlreadyRunning { .. } | ServeError::SocketInUse { .. })) => {
                eprintln!("botd: {e}");
                return ExitCode::from(exit::ALREADY_RUNNING);
            }
            Err(e) => {
                eprintln!("botd: {e}");
                return ExitCode::from(exit::FAILURE);
            }
        };
        if !attach_text_worker(&mut server) {
            eprintln!("botd: invalid proposal worker. Set both BOTD_PROPOSAL_SOCKET and BOTD_PROPOSAL_MODEL and use a private local inference socket.");
            server.run(async {}).await;
            return ExitCode::from(exit::FAILURE);
        }
        let ingress = match attach_peers(&mut server, args, &config, history, receiver).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("botd: could not attach local peer profile: {error}");
                server.run(async {}).await;
                return ExitCode::from(exit::FAILURE);
            }
        };
        eprintln!("botd: serving on {}", server.socket().display());
        let live = server.live_keys();
        let watch = tokio::spawn(crate::reload::follow(
            paths,
            flags.to_vec(),
            crate::reload::EVERY,
            loaded,
            move |config| {
                let live = live.clone();
                async move { live.apply(&config).await }
            },
        ));
        let mut result = Ok(());
        server
            .run(async {
                result = receive_until_shutdown(ingress).await;
            })
            .await;
        watch.abort();
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("botd: peer receiver stopped: {error}");
                ExitCode::from(exit::FAILURE)
            }
        }
    })
}

fn attach_text_worker(server: &mut Server) -> bool {
    let path = std::env::var_os("BOTD_PROPOSAL_SOCKET");
    let name = std::env::var_os("BOTD_PROPOSAL_MODEL");
    if path.is_none() && name.is_none() {
        return true;
    }
    let (Some(path), Some(model)) = (path, name.and_then(|v| v.into_string().ok())) else {
        return false;
    };
    let Some(worker) = botd_harness_botd::text::TextWorker::new(path.into(), model.clone()) else {
        return false;
    };
    server.proposal_worker(model, move |text| {
        let worker = worker.clone();
        Box::pin(async move { worker.answer(text).await })
    });
    true
}

async fn attach_peers(
    server: &mut Server,
    args: &Serve,
    config: &Config,
    history: Option<botd_server::links::decisions::Decisions>,
    receiver: Option<botd_server::links::profile::ReceiverProfile>,
) -> std::io::Result<Option<botd_server::links::Ingress>> {
    if let Some(path) = &args.sender {
        server.peer_sender(path, config)?;
    }
    if let Some(history) = history {
        server.peer_reviews(history)?;
    }
    match receiver {
        Some(profile) => profile.attach(server).await.map(Some),
        None => Ok(None),
    }
}

async fn receive_until_shutdown(
    ingress: Option<botd_server::links::Ingress>,
) -> std::io::Result<()> {
    let Some(listener) = ingress else {
        shutdown().await;
        return Ok(());
    };
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let addr = listener.local_addr()?;
    let (send, events) = std::sync::mpsc::sync_channel(128);
    // A stopped log reader must not stall admission or signal handling.
    std::thread::Builder::new()
        .name("peer-diagnostics".into())
        .spawn(move || {
            for event in events {
                report_peer(event);
            }
        })?;
    let running = listener.run_with_audit(stopped, move |event| {
        let _ = send.try_send(event);
    });
    tokio::pin!(running);
    eprintln!("botd: peer receiver on {addr}");
    tokio::select! {
        result = &mut running => result,
        () = shutdown() => {
            let _ = stop.send(());
            running.await
        }
    }
}

fn report_peer(event: botd_server::links::ReceiptEvent) {
    use botd_server::links::ReceiptEvent;
    match event {
        ReceiptEvent::Staged(task) => {
            eprintln!("botd: peer task ready for local review: {task}");
        }
        ReceiptEvent::ReviewRefused(reason) => {
            eprintln!("botd: peer review unavailable: {reason:?}");
        }
        ReceiptEvent::Withheld(reason) => {
            eprintln!("botd: peer task accepted without new review: {reason:?}");
        }
        ReceiptEvent::AdmissionRefused(reason) => {
            eprintln!("botd: peer admission refused: {reason:?}");
        }
        ReceiptEvent::ConnectionRefused => eprintln!("botd: peer connection refused"),
        ReceiptEvent::ReplyInterrupted => eprintln!("botd: peer receipt interrupted"),
    }
}

/// Completes on SIGINT or SIGTERM.
pub async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

/// Finds the directories, reporting a failure as `program`.
pub fn paths(program: &str) -> Result<XdgPaths, ExitCode> {
    XdgPaths::from_env().map_err(|e| {
        eprintln!("{program}: {e}");
        ExitCode::from(exit::FAILURE)
    })
}

/// Loads the configuration from `paths`, reporting a failure as `program`.
pub fn load_in(program: &str, paths: &XdgPaths, flags: &[String]) -> Result<Effective, ExitCode> {
    crate::config::load(paths, flags).map_err(|e| {
        eprintln!("{program}: {e}");
        ExitCode::from(exit::INVALID_CONFIG)
    })
}

/// Loads the configuration, reporting a failure as `program`.
pub fn load(program: &str, flags: &[String]) -> Result<(XdgPaths, Effective), ExitCode> {
    let paths = paths(program)?;
    let effective = load_in(program, &paths, flags)?;
    Ok((paths, effective))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_on_your_own_provider_is_registered_before_claude_code() {
        let home = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(home.path(), |_| None).unwrap();
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let fixture = home.path().join("claude fixture");
        std::fs::write(&fixture, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
        let missing = home.path().join("missing fixture");
        let fixture = serde_json::to_string(fixture.to_str().unwrap()).unwrap();
        let missing = serde_json::to_string(missing.to_str().unwrap()).unwrap();
        // `mine` sorts after `claude` by name, so only the harness puts it first.
        std::fs::write(
            &file,
            format!(
                "[providers.local]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:1/v1\"\n\
                 [profiles.mine]\nharness = \"botd\"\nprovider = \"local\"\n\
                 [profiles.claude]\nbinary = {fixture}\n\
                 [profiles.missing]\nharness = \"claude\"\nbinary = {missing}\n",
            ),
        )
        .unwrap();
        let effective = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
        })
        .unwrap();
        let ledger = ProcessLedger::open(
            &home.path().join("ledger"),
            botd_engine::ServerInstanceId::random(),
        )
        .unwrap();
        let drivers = register(
            &effective.config,
            &configured_instances(&effective),
            &ledger,
            home.path(),
        );
        let names: Vec<_> = drivers.iter().map(|d| d.profile().0.as_str()).collect();
        assert_eq!(names, ["mine", "claude"]);
        let profile = &effective.config.profiles["missing"];
        assert_eq!(
            claude("missing", profile, &ledger).err().as_deref(),
            Some(format!("{} is not an executable file", profile.binary).as_str()),
        );
    }

    #[test]
    fn every_credential_file_is_handed_to_the_botd_harness() {
        let home = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(home.path(), |_| None).unwrap();
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            "[providers.mistral]\nkey_file = \"/keys/mistral\"\n\
             [profiles.other]\nharness = \"claude\"\nenabled = false\n\
             env_files = { ANTHROPIC_API_KEY = \"/keys/other\" }\n",
        )
        .unwrap();
        let effective = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
        })
        .unwrap();
        let mut files = credentials(&effective.config).files;
        files.sort();
        // A provider's key counts, and so does a disabled profile's.
        assert_eq!(
            files,
            [PathBuf::from("/keys/mistral"), PathBuf::from("/keys/other")]
        );
    }

    #[test]
    fn every_secret_value_is_handed_to_the_botd_harness_to_redact() {
        let home = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(home.path(), |_| None).unwrap();
        let key = home.path().join("key");
        std::fs::write(&key, "sk-from-a-file\n").unwrap();
        std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            format!(
                "[profiles.a]\nharness = \"claude\"\nenv_files = {{ A_KEY = \"{}\" }}\n\
                 [profiles.b]\nharness = \"claude\"\nenv = {{ B_KEY = \"sk-in-the-config\" }}\n",
                key.display()
            ),
        )
        .unwrap();
        let effective = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
        })
        .unwrap();
        let secrets = credentials(&effective.config).secrets;
        assert!(
            secrets.contains(&"sk-from-a-file".to_owned()),
            "{secrets:?}"
        );
        assert!(secrets.contains(&"sk-in-the-config".to_owned()));
    }
}

#[cfg(test)]
mod peer_history_tests {
    use crate::cli::Cli;
    use clap::Parser;

    #[test]
    fn history_requires_complete_independent_authority_pins() {
        let id = "00000000-0000-0000-0000-000000000002";
        let key = "ab".repeat(32);
        let complete = [
            "botd",
            "serve",
            "--peer-history",
            "/tmp/history",
            "--peer-issuer",
            id,
            "--peer-key",
            &key,
        ];
        assert!(Cli::try_parse_from(complete).is_ok());
        let receiver = ["--peer-receiver", "/tmp/receiver"];
        assert!(Cli::try_parse_from(["botd", "serve"].into_iter().chain(receiver)).is_ok());
        assert!(Cli::try_parse_from(complete.into_iter().chain(receiver)).is_err());
        assert!(Cli::try_parse_from(["botd", "serve"]).is_ok());
        for offset in [2, 4, 6] {
            let mut partial = complete.to_vec();
            partial.drain(offset..offset + 2);
            assert!(Cli::try_parse_from(partial).is_err());
        }
        for malformed in ["ab", "👋", &"z".repeat(64)] {
            let mut args = complete;
            args[7] = malformed;
            assert!(Cli::try_parse_from(args).is_err());
        }
    }
}
