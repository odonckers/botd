//! `botd status`: whether botd and botmemd are installed as services and
//! running, and where their sockets and data are.

use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    section(
        &mut out,
        Unit::Botd,
        home.as_deref(),
        running(&botd_socket),
        &botd_socket,
        paths.dir(Dir::Data),
    );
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
