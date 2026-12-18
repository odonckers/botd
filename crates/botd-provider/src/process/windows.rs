//! Provider process trees on Windows: job objects.
//!
//! The program starts suspended, goes into a job of its own that ends its
//! processes when the server's handle closes, and runs only once its entry
//! is durable, when the server resumes it. Nothing stands between the
//! program and the server, so it gets exactly the environment it is given.
//!
//! The job dies with the server however the server exits, so a killed
//! server leaves no provider running, and the next server's reap only
//! removes the entries.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_domain::ThreadId;
use botd_os::process::{self as os, Job};
use tokio::process::{Child, Command};

use super::{LedgerEntry, OwnedProcess, ProcessLedger, ProgramSpec, StartTime, Stderr};

/// The job a provider process runs in.
pub(super) struct Tree(Arc<Job>);

impl Tree {
    /// Ends every process in the job.
    pub(super) fn kill(&self) {
        let _ = self.0.terminate();
    }

    /// Waits up to `limit` for the job to be empty, and says whether it is.
    pub(super) fn wait_gone(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while self.0.active().is_ok_and(|n| n > 0) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}

/// Starts `spec` suspended, in a job of its own.
pub(super) fn spawn_held(spec: &ProgramSpec) -> io::Result<(Child, Tree)> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&spec.cwd)
        .creation_flags(os::SUSPENDED)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(match spec.stderr {
            Stderr::Kept | Stderr::Piped => Stdio::piped(),
            Stderr::Discarded => Stdio::null(),
        })
        .kill_on_drop(false);
    let child = command.spawn()?;
    let handle = child
        .raw_handle()
        .ok_or_else(|| io::Error::other("the child has no handle"))?;
    let tree = Arc::new(Job::new()?);
    tree.assign(handle)?;
    Ok((child, Tree(tree)))
}

/// Lets the held program run: resumes its threads.
pub(super) async fn release(owned: &mut OwnedProcess) -> io::Result<()> {
    let pid = u32::try_from(owned.pgid).map_err(io::Error::other)?;
    tokio::task::spawn_blocking(move || os::resume(pid))
        .await
        .map_err(io::Error::other)?
}

impl ProcessLedger {
    /// Remembers a live job and the thread its process serves, so
    /// [`ProcessLedger::provider_of`] can find it.
    pub(super) fn track(&self, tree: &Tree, thread: Option<ThreadId>) {
        let mut jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        jobs.retain(|(job, _)| job.strong_count() > 0);
        jobs.push((Arc::downgrade(&tree.0), thread));
    }

    /// When `pid` runs in the job of a provider process this server
    /// started, the thread that process serves, if it serves one.
    pub fn provider_of(&self, pid: u32) -> Option<Option<ThreadId>> {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        jobs.iter()
            .find(|(job, _)| job.upgrade().is_some_and(|job| job.contains(pid)))
            .map(|(_, thread)| *thread)
    }
}

/// What [`reap`] did with an entry.
pub(super) enum Reap {
    Killed,
    Reused,
    Gone,
    Survived,
}

/// Settles an entry another server left. Its job ended with that server,
/// so the process is gone or still ending, unless the pid is another
/// process's now. One still ending counts as killed once it is gone.
pub(super) fn reap(entry: &LedgerEntry, wait: Duration) -> Reap {
    match start_time(entry.pid) {
        None => return Reap::Gone,
        Some(now) if now != entry.start_time => return Reap::Reused,
        Some(_) => {}
    }
    let until = Instant::now() + wait;
    while start_time(entry.pid).is_some_and(|now| now == entry.start_time) {
        if Instant::now() >= until {
            return Reap::Survived;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Reap::Killed
}

/// When `pid` started, or `None` if it is not running: its creation time
/// in 100-nanosecond ticks, which does not depend on the time zone.
pub fn start_time(pid: i32) -> Option<StartTime> {
    let ticks = os::start_time(u32::try_from(pid).ok()?)?;
    Some(StartTime(format!("windows:{ticks}")))
}

/// Renames on NTFS are journaled with the folder, and a folder cannot be
/// opened as a file to sync it.
#[allow(clippy::unnecessary_wraps)] // The Unix one can fail.
pub(super) fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}
