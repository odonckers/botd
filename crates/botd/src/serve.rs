//! `botd`, `botd service install`, and the one place provider
//! adapters are named.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use botd_client::domain::ProviderInstanceId;
use botd_config::value::{CredentialPath, Driver};
use botd_config::{Config, Effective, ProviderInstance, XdgPaths};
use botd_engine::{ProcessLedger, ProviderDriver};
use botd_server::{ServeError, Server};
use clap::Subcommand;

use crate::exit;

/// What a provider process gets from the server's own environment without
/// the instance naming it: the login basics, and the machine's proxy and
/// certificate settings, without which a provider behind a proxy cannot
/// reach its API.
const BASICS: [&str; 15] = [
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

/// Builds a driver for every enabled provider instance this build has an
/// adapter for. This is the only place adapters are named.
///
/// The built-in `claude` and `codex` instances exist with no configuration.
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
    let env = environment(instance)?;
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

/// The instance's environment: the basics from the server's own, then what
/// its configuration sets, in rising precedence: `inherit_env`, `env`,
/// `env_files`, and `home` as `CLAUDE_CONFIG_DIR`. Each file in `env_files`
/// is read now and refused when other users can read it.
fn environment(instance: &ProviderInstance) -> Result<botd_provider_claude::Environment, String> {
    let settings = &instance.settings;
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
    if let Some(dir) = settings.home.get() {
        configured.insert("CLAUDE_CONFIG_DIR".into(), resolve(dir)?.into_os_string());
    }
    Ok(botd_provider_claude::Environment {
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

/// Runs the server in the foreground until SIGINT or SIGTERM.
pub fn serve(flags: &[String]) -> ExitCode {
    // Started in the background, as auto-start does with no standard
    // input, the server leaves the session of the terminal it came from,
    // so closing that terminal does not end it. Under a service manager it
    // already leads its own session, and this fails harmlessly.
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        let _ = rustix::process::setsid();
    }
    let (paths, effective) = match load("botd", flags) {
        Ok(loaded) => loaded,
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
        eprintln!("botd: serving on {}", server.socket().display());
        server.run(shutdown()).await;
        ExitCode::SUCCESS
    })
}

async fn shutdown() {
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

/// Loads the configuration, reporting a failure as `program`.
pub fn load(program: &str, flags: &[String]) -> Result<(XdgPaths, Effective), ExitCode> {
    let paths = XdgPaths::from_env().map_err(|e| {
        eprintln!("{program}: {e}");
        ExitCode::from(exit::FAILURE)
    })?;
    let effective = crate::config::load(&paths, flags).map_err(|e| {
        eprintln!("{program}: {e}");
        ExitCode::from(exit::INVALID_CONFIG)
    })?;
    Ok((paths, effective))
}

#[derive(Subcommand)]
pub enum Service {
    /// Register `botd` as a user service: a systemd user unit on
    /// Linux, a launchd agent on macOS. Prints how to start it.
    Install,
}

pub fn service(command: &Service) -> ExitCode {
    let Service::Install = command;
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("botd: cannot find this executable's path");
        return ExitCode::from(exit::FAILURE);
    };
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("botd: HOME is not set");
        return ExitCode::from(exit::FAILURE);
    };
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
    let (path, text, start) = if cfg!(target_os = "macos") {
        launchd(&home, &exe, &shell)
    } else {
        systemd(&home, &exe, &shell)
    };
    if let Err(e) = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, text))
    {
        eprintln!("botd: writing {}: {e}", path.display());
        return ExitCode::from(exit::FAILURE);
    }
    println!("wrote {}", path.display());
    println!("start it with:\n  {start}");
    if !cfg!(target_os = "macos") && !lingers() {
        println!(
            "systemd stops user services when you log out; to keep bots running, run:\n  \
             loginctl enable-linger \"$USER\""
        );
    }
    ExitCode::SUCCESS
}

/// The server runs through the user's login shell, so it has the PATH and
/// variables of a login, not of whatever ran the service manager.
fn login_command(exe: &Path) -> String {
    format!(r#"exec "{}""#, exe.display())
}

fn systemd(home: &Path, exe: &Path, shell: &str) -> (PathBuf, String, String) {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let path = config.join("systemd/user/botd.service");
    let text = format!(
        "[Unit]\n\
         Description=botd server\n\
         \n\
         [Service]\n\
         ExecStart={shell} -l -c '{}'\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         # 4: another server already runs, as one started by hand. Not a\n\
         # failure to restart from.\n\
         SuccessExitStatus=4\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        login_command(exe)
    );
    let start =
        "systemctl --user daemon-reload && systemctl --user enable --now botd.service".to_owned();
    (path, text, start)
}

/// Whether systemd keeps this user's services running after logout.
fn lingers() -> bool {
    std::env::var_os("USER")
        .is_some_and(|user| Path::new("/var/lib/systemd/linger").join(user).exists())
}

fn launchd(home: &Path, exe: &Path, shell: &str) -> (PathBuf, String, String) {
    let path = home.join("Library/LaunchAgents/dev.usetty3.botd.plist");
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.usetty3.botd</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>-l</string>
        <string>-c</string>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
"#,
        escape(shell),
        escape(&login_command(exe)),
    );
    let start = format!("launchctl bootstrap gui/$(id -u) {}", path.display());
    (path, text, start)
}
