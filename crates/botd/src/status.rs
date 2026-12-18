//! `botd status`: whether botd and botmemd are installed as services and
//! running, where their sockets and data are, and how many sessions each
//! provider instance of a running botd runs against its cap.

use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_client::{Client, ConnectOptions};
use botd_config::value::MemoryServer;
use botd_config::{Dir, Location};

use crate::service::Unit;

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

/// Each provider instance's running sessions and its cap, as the server on
/// `socket` reports them, or why they are unknown.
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
            socket: socket.to_owned(),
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
    if info.providers.is_empty() {
        return "no provider instance".to_owned();
    }
    info.providers
        .iter()
        .map(|p| match p.sessions {
            Some(s) => format!("{} {} of {}", p.instance.0, s.running, s.max),
            None => format!("{} unknown", p.instance.0),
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
