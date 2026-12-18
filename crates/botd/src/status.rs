//! `botd status`: whether botd and botmemd are installed as services and
//! running, where their sockets and data are, and how many sessions each
//! profile of a running botd runs against its cap.

use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_client::{Client, ConnectOptions, Route};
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
    let memory_socket = paths.path(Location::MemorySocket);
    let mut out = String::new();
    let botd_running = running(&botd_socket);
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
    }
    database(&mut out, &paths, &effective.config);
    section(
        &mut out,
        Unit::Botmemd,
        home.as_deref(),
        running(&memory_socket),
        &memory_socket,
        &paths.path(Location::MemoryMinds),
    );
    let used = match effective.config.memory.server {
        MemoryServer::Botmemd => "yes",
        MemoryServer::Off => "no: memory is off",
        MemoryServer::Socket(_) | MemoryServer::Url(_) => {
            "no: memory.server names another memory server"
        }
    };
    let _ = writeln!(out, "  used     {used}");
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
        .map_err(|e| e.to_string())?;
        client.describe_server().await.map_err(|e| e.to_string())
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

/// Whether a daemon runs on `socket`: it takes a connection. botmemd
/// refuses to start on a socket that does.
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
