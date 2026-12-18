//! The managed cluster on Windows: `postgres` on a loopback TCP port,
//! started by `pg_ctl` inside a job object that ends it if botd dies.
//!
//! `postgres` refuses to run with administrator rights, which a Windows
//! account often has, and `pg_ctl` starts it with them removed. So botd
//! runs `pg_ctl start`, held until it is in botd's job, and `pg_ctl` starts
//! `postgres` in the same job and returns once it accepts connections.
//! [`Running::shut_down`] asks for a fast shutdown with `pg_ctl stop`. If
//! botd dies, the job ends `postgres` at once, and the next start recovers
//! from the write-ahead log, as after a power cut.
//!
//! The port is chosen at each start from those the system has free, and
//! only `127.0.0.1` listens. Every login needs the password, which other
//! users cannot read in botd's data folder.

use std::fs;
use std::io;
use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use botd_os::process::{self as os, Job};

use super::{
    Binaries, ClusterError, ClusterSpec, DATABASE, ROLE, START_TIMEOUT, STOP_TIMEOUT,
    THROWAWAY_SETTINGS, io_error, log_tail, open_log,
};
use crate::target::Target;

/// The flags `initdb` gets for logins: a password, or trust for a
/// throwaway cluster, over TCP, which is all it listens on.
pub(super) fn auth_flags(password: bool) -> [&'static str; 2] {
    if password {
        ["--auth-local=reject", "--auth-host=scram-sha-256"]
    } else {
        ["--auth-local=reject", "--auth-host=trust"]
    }
}

pub(super) struct Running {
    /// The job `postgres` runs in. Dropping it ends `postgres`.
    job: Option<Job>,
    pg_ctl: PathBuf,
    data_dir: PathBuf,
    /// Removed once `postgres` has stopped, for a throwaway cluster.
    throwaway_root: Option<PathBuf>,
}

/// Starts `postgres` with `pg_ctl` in a job of botd's, and the target it
/// serves.
pub(super) fn launch(
    bins: &Binaries,
    spec: &ClusterSpec,
    password: Option<&str>,
) -> Result<(Running, Target), ClusterError> {
    // Moves a large log aside; `pg_ctl` appends to it.
    drop(open_log(&spec.log)?);
    let port = free_port().map_err(io_error("finding a free port for postgres"))?;
    let mut options = vec![
        "-c listen_addresses=127.0.0.1".to_owned(),
        format!("-c port={port}"),
        "-c log_checkpoints=off".to_owned(),
    ];
    if spec.throwaway_root.is_some() {
        options.extend(THROWAWAY_SETTINGS.chunks(2).map(|pair| pair.join(" ")));
    }
    let job = Job::new().map_err(io_error("making a job for postgres"))?;
    // What pg_ctl says goes to a file, not a pipe: the `cmd` it starts
    // `postgres` with inherits its handles and keeps a pipe open for as long
    // as the server runs, so reading one to its end would never return.
    let said = spec.log.with_extension("pg_ctl.txt");
    let said_file =
        std::fs::File::create(&said).map_err(io_error(format!("creating {}", said.display())))?;
    let mut pg_ctl = Command::new(&bins.pg_ctl)
        .arg("start")
        .arg("-D")
        .arg(&spec.data_dir)
        .arg("-l")
        .arg(&spec.log)
        .arg("-o")
        .arg(options.join(" "))
        .arg("--wait")
        .arg(format!("--timeout={}", START_TIMEOUT.as_secs()))
        .creation_flags(os::SUSPENDED)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said_file)
        .spawn()
        .map_err(io_error(format!("running {}", bins.pg_ctl.display())))?;
    let running = Running {
        job: Some(job),
        pg_ctl: bins.pg_ctl.clone(),
        data_dir: spec.data_dir.clone(),
        throwaway_root: spec.throwaway_root.clone(),
    };
    let held = running
        .job
        .as_ref()
        .expect("just made")
        .assign(pg_ctl.as_raw_handle())
        .and_then(|()| os::resume(pg_ctl.id()));
    if let Err(e) = held {
        let _ = pg_ctl.kill();
        return Err(io_error("starting pg_ctl in botd's job")(e));
    }
    let status = pg_ctl.wait().map_err(io_error("waiting for pg_ctl"))?;
    let stderr = std::fs::read_to_string(&said).unwrap_or_default();
    let _ = std::fs::remove_file(&said);
    if !status.success() {
        return Err(ClusterError::Failed(format!(
            "pg_ctl could not start postgres ({}): {}. The end of {}:\n{}",
            status,
            stderr.trim(),
            spec.log.display(),
            log_tail(&spec.log)
        )));
    }
    let target = Target::loopback(port, ROLE, DATABASE, password);
    Ok((running, target))
}

/// A port nothing listens on now. Another program could take it before
/// `postgres` does; then `postgres` fails to start and says so in its log.
fn free_port() -> io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

impl Running {
    /// How `postgres` ended, when it has: `pg_ctl` has already waited for it
    /// to accept connections, so a job with nothing left is a server that
    /// stopped.
    pub(super) fn ended(&mut self) -> Result<Option<String>, ClusterError> {
        let Some(job) = &self.job else {
            return Ok(Some("stopped".to_owned()));
        };
        let active = job.active().map_err(io_error("asking about postgres"))?;
        Ok((active == 0).then(|| "exited".to_owned()))
    }

    /// Asks for a fast shutdown and waits for it, then lets go of the job.
    pub(super) fn shut_down(&mut self) -> Result<(), ClusterError> {
        let Some(job) = self.job.take() else {
            return Ok(());
        };
        let stopped = stop(&self.pg_ctl, &self.data_dir);
        drop(job);
        if let Some(root) = self.throwaway_root.take() {
            let _ = fs::remove_dir_all(root);
        }
        stopped
    }
}

impl Drop for Running {
    /// The last resort, for a cluster nobody stopped: shut it down on a
    /// thread of its own, so the thread that drops this never waits.
    fn drop(&mut self) {
        if self.job.is_none() {
            return;
        }
        let mut rest = Self {
            job: self.job.take(),
            pg_ctl: self.pg_ctl.clone(),
            data_dir: self.data_dir.clone(),
            throwaway_root: self.throwaway_root.take(),
        };
        let _ = std::thread::Builder::new()
            .name("botd-postgres-stop".to_owned())
            .spawn(move || rest.shut_down());
    }
}

/// `pg_ctl stop` in fast mode, waiting for it.
fn stop(pg_ctl: &Path, data: &Path) -> Result<(), ClusterError> {
    let output = Command::new(pg_ctl)
        .arg("stop")
        .arg("-D")
        .arg(data)
        .args(["--mode=fast", "--wait"])
        .arg(format!("--timeout={}", STOP_TIMEOUT.as_secs()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(io_error(format!("running {}", pg_ctl.display())))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(ClusterError::Failed(format!(
            "postgres did not stop: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// Stops a `postgres` left running on the data directory, which only one
/// that botd did not start can be: botd's dies with botd's job. A
/// `postmaster.pid` that names no running server is removed.
pub(super) fn stop_leftover(bins: &Binaries, data: &Path) -> Result<(), ClusterError> {
    let pid_file = data.join("postmaster.pid");
    if !pid_file.exists() {
        return Ok(());
    }
    let status = Command::new(&bins.pg_ctl)
        .arg("status")
        .arg("-D")
        .arg(data)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(io_error(format!("running {}", bins.pg_ctl.display())))?;
    if status.success() {
        return stop(&bins.pg_ctl, data);
    }
    match fs::remove_file(&pid_file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(io_error(format!("removing {}", pid_file.display()))(e))
        }
        _ => Ok(()),
    }
}

/// Renames on NTFS are journaled with the folder, and a folder cannot be
/// opened as a file to sync it.
#[allow(clippy::unnecessary_wraps)] // The Unix one can fail.
pub(super) fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// The port the cluster in `spec` listens on, from the fourth line of the
/// `postmaster.pid` it writes while it runs.
fn running_port(spec: &ClusterSpec) -> Option<u16> {
    let text = fs::read_to_string(spec.data_dir.join("postmaster.pid")).ok()?;
    text.lines().nth(3)?.trim().parse().ok()
}

/// The cluster's database on the loopback port it runs on.
pub(super) fn attach(spec: &ClusterSpec, password: Option<&str>) -> Result<Target, ClusterError> {
    let port = running_port(spec).ok_or_else(|| {
        ClusterError::Failed(format!(
            "no PostgreSQL runs in {}: it has no postmaster.pid naming a port",
            spec.data_dir.display()
        ))
    })?;
    Ok(Target::loopback(port, ROLE, DATABASE, password))
}

/// Whether something listens on the port the cluster's `postmaster.pid`
/// names.
pub(super) fn answers(spec: &ClusterSpec) -> bool {
    running_port(spec).is_some_and(|port| {
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_secs(1),
        )
        .is_ok()
    })
}

/// The loopback address the cluster runs on, or that it picks one when it
/// starts.
pub(super) fn listens_on(spec: &ClusterSpec) -> String {
    running_port(spec).map_or_else(
        || "127.0.0.1, on a port chosen at start".to_owned(),
        |port| format!("127.0.0.1:{port}"),
    )
}
