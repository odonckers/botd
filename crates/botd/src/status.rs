//! `botd status`: whether botd is installed as a service and running, where
//! its socket and data are, which memory server it uses and whether that
//! answers, and how many sessions each profile of a running botd runs
//! against its cap.

use std::fmt::Write as _;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_client::{Client, ConnectError, ConnectOptions, Route, protocol::ErrorCode};
use botd_config::value::MemoryServer;
use botd_config::{Config, Dir, Location, XdgPaths};
use botd_server::DatabaseSpec;

use crate::service::Unit;
use crate::size::bytes;

pub fn status(flags: &[String]) -> ExitCode {
    let (paths, effective) = match crate::serve::load("botd", flags) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let botd_socket = paths.path(Location::Socket);
    let mut out = String::new();
    let connection = UnixStream::connect(&botd_socket).map(drop);
    let botd_running = connection.is_ok();
    section(
        &mut out,
        Unit::Botd,
        home.as_deref(),
        botd_running,
        &botd_socket,
        paths.dir(Dir::Data),
    );
    if botd_running {
        let _ = writeln!(out, "  sessions {}", sessions(&botd_socket));
    } else if connection.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
        && botd_socket
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
    {
        let _ = writeln!(
            out,
            "  problem  socket refused the connection. Check the service or run `botd serve`."
        );
    }
    database(&mut out, &paths, &effective.config);
    memory(&mut out, &paths, &effective.config, home.as_deref());
    print!("{out}");
    ExitCode::SUCCESS
}

/// Each profile's running sessions and its cap, as the server on `socket`
/// reports them, or why they are unknown.
fn sessions(socket: &Path) -> String {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return format!("unknown: starting the async runtime: {e}"),
    };
    let info = runtime.block_on(async {
        let client = Client::connect(ConnectOptions {
            routes: vec![Route::Socket(socket.to_owned())],
            autostart: None,
            name: format!("botd {}", env!("CARGO_PKG_VERSION")),
        })
        .await
        .map_err(|e| match e {
            ConnectError::Refused { code: ErrorCode::VersionMismatch, .. } =>
                "protocol mismatch. Use the same version of botd for the client and daemon, then restart the daemon.",
            ConnectError::Refused { .. } | ConnectError::AuthFailed { .. } =>
                "connection refused. Check access to the local daemon.",
            _ => "handshake failed. Check the local daemon log.",
        })?;
        client.describe_server().await.map_err(|_| "profile query failed. Check access and the daemon log.")
    });
    let info = match info {
        Ok(info) => info,
        Err(e) => return format!("unknown: {e}"),
    };
    if info.profiles.is_empty() {
        return "no profile".to_owned();
    }
    info.profiles
        .iter()
        .map(|p| match p.sessions {
            Some(s) => format!("{} {} of {}", p.profile.0, s.running, s.max),
            None => format!("{} unknown", p.profile.0),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a daemon runs on `socket`: it takes a connection.
fn running(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

fn section(
    out: &mut String,
    unit: Unit,
    home: Option<&Path>,
    running: bool,
    socket: &Path,
    data: &Path,
) {
    let service = match home.map(|home| unit.path(home)) {
        Some(path) if path.exists() => format!("installed, {}", path.display()),
        Some(_) => "not installed".to_owned(),
        None => "unknown: HOME is not set".to_owned(),
    };
    let running = if running { "yes" } else { "no" };
    let _ = write!(
        out,
        "{}\n  service  {service}\n  running  {running}\n  socket   {}\n  data     {}\n",
        unit.name(),
        socket.display(),
        data.display(),
    );
}

/// The `memory` section: which memory server botd uses, where it is, and
/// whether it answers. The default's service is botd-mem's own unit.
fn memory(out: &mut String, paths: &XdgPaths, config: &Config, home: Option<&Path>) {
    let (server, place, answers) = match &config.memory.server {
        MemoryServer::BotdMem => {
            let socket = paths.path(Location::MemorySocket);
            (
                "botd-mem".to_owned(),
                format!("socket   {}", socket.display()),
                running(&socket),
            )
        }
        MemoryServer::Off => {
            let _ = writeln!(out, "memory\n  server   off");
            return;
        }
        MemoryServer::Socket(path) => {
            let socket = expand(path.as_str(), home);
            (
                "your own".to_owned(),
                format!("socket   {}", socket.display()),
                running(&socket),
            )
        }
        MemoryServer::Url(url) => (
            "your own".to_owned(),
            format!("address  {url}"),
            reaches(url),
        ),
    };
    let _ = writeln!(out, "memory\n  server   {server}");
    if config.memory.server == MemoryServer::BotdMem {
        let service = match home.map(|home| Unit::BotdMem.path(home)) {
            Some(path) if path.exists() => format!("installed, {}", path.display()),
            Some(_) => "not installed".to_owned(),
            None => "unknown: HOME is not set".to_owned(),
        };
        let _ = writeln!(out, "  service  {service}");
    }
    let _ = writeln!(out, "  answers  {}\n  {place}", yes(answers));
}

/// A socket path as written, with `~/` taken to be under `home`.
fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Whether a server takes a connection at the host and port of `url`.
fn reaches(url: &str) -> bool {
    use std::net::ToSocketAddrs as _;
    let (secure, rest) = url
        .strip_prefix("https://")
        .map_or((false, url.strip_prefix("http://")), |rest| {
            (true, Some(rest))
        });
    let Some(authority) = rest.and_then(|rest| rest.split('/').next()) else {
        return false;
    };
    let target = if authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
    {
        authority.to_owned()
    } else {
        format!("{authority}:{}", if secure { 443 } else { 80 })
    };
    target.to_socket_addrs().is_ok_and(|mut addrs| {
        addrs.any(|addr| {
            std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2)).is_ok()
        })
    })
}

/// The `database` section: which database botd uses, whether it answers,
/// and what it says of itself. It prints no password.
fn database(out: &mut String, paths: &XdgPaths, config: &Config) {
    let _ = writeln!(out, "database");
    let spec = match DatabaseSpec::new(paths, config) {
        Ok(spec) => spec,
        Err(e) => {
            let _ = writeln!(out, "  problem  {e}");
            return;
        }
    };
    let (answers, asked) = match &spec {
        DatabaseSpec::Managed(cluster) => (
            UnixStream::connect(cluster.socket()).is_ok(),
            cluster
                .attach()
                .map_err(|e| e.to_string())
                .and_then(|target| target.inspect().map_err(|e| e.to_string())),
        ),
        DatabaseSpec::External { target, .. } => {
            let asked = target.inspect().map_err(|e| e.to_string());
            (asked.is_ok(), asked)
        }
    };
    match &spec {
        DatabaseSpec::Managed(cluster) => {
            let _ = writeln!(out, "  kind     managed PostgreSQL, run by botd");
            let _ = writeln!(out, "  running  {}", yes(answers));
            let _ = writeln!(out, "  data     {}", cluster.data_dir().display());
            let _ = writeln!(out, "  socket   {}", cluster.socket().display());
            // Check only a configured location. Status never executes a
            // program from a configuration file to discover its version.
            if let Some(dir) = cluster.bin_dir() {
                for program in ["postgres", "initdb", "pg_ctl"] {
                    if !dir
                        .join(program)
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    {
                        let _ = writeln!(
                            out,
                            "  problem  cannot find executable `{program}`. Set `store.postgres_bin` to the PostgreSQL 16 or newer bin directory."
                        );
                        break;
                    }
                }
            }
        }
        DatabaseSpec::External { target, .. } => {
            let _ = writeln!(out, "  kind     your own PostgreSQL");
            let _ = writeln!(out, "  running  {}", yes(answers));
            let _ = writeln!(out, "  url      {}", target.url());
        }
    }
    match (&spec, asked) {
        (_, Ok(info)) => {
            let _ = writeln!(out, "  version  PostgreSQL {}", info.version);
            let _ = writeln!(out, "  size     {}", bytes(info.size));
        }
        // Not running is how a managed database sits while botd is stopped.
        // The folder is all there is to look at.
        (DatabaseSpec::Managed(cluster), Err(_)) if !answers => {
            if let Ok(Some(major)) = cluster.major() {
                let _ = writeln!(out, "  version  PostgreSQL {major}");
            }
            let size = bytes(folder_size(cluster.data_dir()));
            let _ = writeln!(out, "  size     {size} on disk");
        }
        (_, Err(problem)) => {
            let _ = writeln!(out, "  problem  {problem}");
        }
    }
}

fn yes(answers: bool) -> &'static str {
    if answers { "yes" } else { "no" }
}

/// The bytes of every file under `dir`.
fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}
