//! `botd` and the one place provider adapters are named.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use botd_client::domain::ProviderInstanceId;
use botd_config::value::{CredentialPath, Driver};
use botd_config::{Config, Effective, Location, ProviderInstance, XdgPaths};
use botd_engine::{Environment, ProcessLedger, ProviderDriver};
use botd_server::{ServeError, Server};

use crate::exit;

/// What a provider process gets from the server's own environment without
/// the instance naming it: the login basics, and the machine's proxy and
/// certificate settings, without which a provider behind a proxy cannot
/// reach its API.
const BASICS: &[&str] = &[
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
    // What a Windows program cannot start or find its folders without.
    #[cfg(windows)]
    "SystemRoot",
    #[cfg(windows)]
    "SystemDrive",
    #[cfg(windows)]
    "USERPROFILE",
    #[cfg(windows)]
    "USERNAME",
    #[cfg(windows)]
    "APPDATA",
    #[cfg(windows)]
    "LOCALAPPDATA",
    #[cfg(windows)]
    "ProgramData",
    #[cfg(windows)]
    "ProgramFiles",
    #[cfg(windows)]
    "TEMP",
    #[cfg(windows)]
    "TMP",
    #[cfg(windows)]
    "PATHEXT",
    #[cfg(windows)]
    "ComSpec",
];

/// Builds a driver for every enabled provider instance this build has an
/// adapter for. This is the only place adapters are named.
///
/// The built-in `claude` and `codex` instances exist with no configuration.
/// `mistral` is known by name but exists only when its table is written, so
/// no ACP agent is started for a user who never configured one.
/// One that `configured` does not name registers only when it can, and is
/// skipped quietly otherwise, so a first run with `claude` on `PATH` and no
/// config file has a provider. A configured instance that cannot register
/// says why.
pub fn register(
    config: &Config,
    configured: &BTreeSet<String>,
    ledger: &Arc<ProcessLedger>,
) -> Vec<Arc<dyn ProviderDriver>> {
    let drivers: Vec<_> = config
        .providers
        .iter()
        .filter(|(_, instance)| instance.settings.enabled)
        .filter_map(|(name, instance)| {
            let driver = match instance.driver {
                Driver::Claude => claude(name, instance, ledger),
                Driver::Codex => Err("this build has no codex adapter".to_owned()),
                Driver::Acp => acp(name, instance, ledger),
            };
            driver
                .inspect_err(|why| {
                    if configured.contains(name) {
                        eprintln!("botd: provider instance `{name}` is not available: {why}");
                    }
                })
                .ok()
        })
        .collect();
    if drivers.is_empty() {
        eprintln!(
            "botd: no provider instance can run sessions: install Claude Code so `claude` is on \
             PATH, or configure one under [providers.<instance>]"
        );
    }
    drivers
}

/// The instances some configuration layer names, enabled or not.
fn configured_instances(effective: &Effective) -> BTreeSet<String> {
    effective
        .settings()
        .filter_map(|s| {
            let rest = s.key.strip_prefix("providers.")?;
            Some(rest.split('.').next()?.to_owned())
        })
        .collect()
}

fn claude(
    name: &str,
    instance: &ProviderInstance,
    ledger: &Arc<ProcessLedger>,
) -> Result<Arc<dyn ProviderDriver>, String> {
    let program = executable(&instance.binary)?;
    let mut env = environment(instance)?;
    if let Some(dir) = home(instance)? {
        env.configured
            .retain(|(name, _)| name != "CLAUDE_CONFIG_DIR");
        env.configured
            .push(("CLAUDE_CONFIG_DIR".into(), dir.into_os_string()));
    }
    if !instance.settings.args.is_empty() {
        eprintln!(
            "botd: provider instance `{name}`: `args` is ignored: the Claude Code adapter \
             builds the command line itself"
        );
    }
    Ok(botd_provider_claude::driver(
        ProviderInstanceId(name.to_owned()),
        program,
        &env,
        Arc::clone(ledger),
    ))
}

/// The driver of an ACP agent. It asks the agent what it can do once, so
/// the server waits for the agent here, for at most the adapter's deadline.
/// The server runs on a multi-threaded runtime, so blocking this thread
/// leaves the others running.
fn acp(
    name: &str,
    instance: &ProviderInstance,
    ledger: &Arc<ProcessLedger>,
) -> Result<Arc<dyn ProviderDriver>, String> {
    let settings = botd_provider_acp::Settings {
        program: executable(&instance.binary)?,
        args: instance.settings.args.iter().map(OsString::from).collect(),
        env: environment(instance)?,
        home: home(instance)?,
    };
    let driver = botd_provider_acp::driver(
        ProviderInstanceId(name.to_owned()),
        settings,
        Arc::clone(ledger),
    );
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(driver))
}

/// `binary` as an absolute path to an executable file: a path as given,
/// or a name looked up on the server's `PATH`.
fn executable(binary: &str) -> Result<PathBuf, String> {
    let runnable = |path: &Path| botd_os::private::is_executable_file(path);
    if binary.contains(['/', std::path::MAIN_SEPARATOR]) {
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
        .flat_map(|dir| candidates(binary).map(move |name| dir.join(name)))
        .find(|path| runnable(path))
        .ok_or_else(|| format!("`{binary}` is not on PATH"))
}

/// The file names `binary` may have on `PATH`: itself, and on Windows,
/// with no extension given, itself with each program extension, as `claude`
/// is `claude.exe` and an npm install's `claude.cmd`.
fn candidates(binary: &str) -> impl Iterator<Item = String> + '_ {
    let extensions: &[&str] = if cfg!(windows) && Path::new(binary).extension().is_none() {
        &[".exe", ".cmd", ".bat", ".com"]
    } else {
        &[""]
    };
    extensions.iter().map(move |ext| format!("{binary}{ext}"))
}

/// The instance's `home`, resolved: the folder its CLI keeps its config and
/// sign-in in.
fn home(instance: &ProviderInstance) -> Result<Option<PathBuf>, String> {
    let Some(dir) = instance.settings.home.get() else {
        return Ok(None);
    };
    let user_home = botd_config::home_dir();
    dir.resolve(user_home.as_deref())
        .map(Some)
        .ok_or_else(|| format!("{}: HOME is not set", dir.as_str()))
}

/// The instance's environment: the basics from the server's own, then what
/// its configuration sets, in rising precedence: `inherit_env`, `env`,
/// and `env_files`. Each file in `env_files` is read now and refused when
/// other users can read it.
fn environment(instance: &ProviderInstance) -> Result<Environment, String> {
    let settings = &instance.settings;
    let home = botd_config::home_dir();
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
#[cfg(unix)]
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

/// A credential file's text, less its line ending. Refused unless it is a
/// regular file. On Windows a file under the user's profile is the user's
/// alone through the access list it inherits.
#[cfg(windows)]
fn secret_file(path: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let shown = path.display();
    let failed = |e: &dyn std::fmt::Display| format!("{shown}: {e}");
    let mut file = std::fs::File::open(path).map_err(|e| failed(&e))?;
    if !file.metadata().map_err(|e| failed(&e))?.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| failed(&e))?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}

/// Runs the server in the foreground until SIGINT or SIGTERM.
pub fn serve(flags: &[String]) -> ExitCode {
    // Started in the background, the server leaves the terminal it came
    // from, so closing that terminal does not end it.
    botd_os::console::leave_terminal();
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
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("botd: starting the async runtime: {e}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    runtime.block_on(async {
        let server = match Server::start(&paths, &config, |ledger| {
            register(&config, &configured, ledger)
        })
        .await
        {
            Ok(server) => server,
            Err(e @ (ServeError::AlreadyRunning { .. } | ServeError::SocketInUse { .. })) => {
                eprintln!("botd: {e}");
                return ExitCode::from(exit::ALREADY_RUNNING);
            }
            Err(e) => {
                eprintln!("botd: {e}");
                return ExitCode::from(exit::FAILURE);
            }
        };
        eprintln!(
            "botd: serving on {}",
            botd_os::endpoint::name(server.socket())
        );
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
        server.run(shutdown()).await;
        watch.abort();
        ExitCode::SUCCESS
    })
}

/// Completes on SIGINT or SIGTERM.
#[cfg(unix)]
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

/// Completes on Ctrl-C or Ctrl-Break, or when the console closes or the
/// user logs off or the machine shuts down.
#[cfg(windows)]
pub async fn shutdown() {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_logoff, ctrl_shutdown};
    let (Ok(mut c), Ok(mut brk), Ok(mut close), Ok(mut logoff), Ok(mut down)) = (
        ctrl_c(),
        ctrl_break(),
        ctrl_close(),
        ctrl_logoff(),
        ctrl_shutdown(),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = c.recv() => {}
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = logoff.recv() => {}
        _ = down.recv() => {}
    }
}
