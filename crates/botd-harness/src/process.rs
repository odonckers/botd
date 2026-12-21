//! Harness processes owned by process group and recorded in a ledger.
//!
//! Each harness process runs as the leader of its own process group, so
//! the helpers it starts share the group and die with it. Its pid, group,
//! start time and the server instance that started it are written to a
//! ledger file before the harness program runs. Closing the process
//! terminates the group and removes the entry. A server that was killed
//! leaves its entries behind, and the next server's [`ProcessLedger::reap`]
//! terminates them before any turn is recovered.
//!
//! The ledger is a folder of small files, not rows in the event store: the
//! harness crate may not use the store, an entry must be durable before
//! the process works and gone the moment it is reaped, and none of it is
//! history worth keeping.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use botd_domain::ThreadId;
use rustix::process::{Pid, Signal};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{Child, Command};
use tokio::task::AbortHandle;
use uuid::Uuid;

/// How long [`ProcessLedger::reap`] and [`OwnedProcess::terminate`] wait for
/// a killed group to be gone.
const GROUP_EXIT_WAIT: Duration = Duration::from_secs(5);

/// Holds the program until the server has recorded it. The shell reads one
/// line on its stdin, which the server writes only after the entry is
/// durable, then becomes the program with `exec`, keeping its pid, group
/// and start time. If the server dies first, the read sees the end of the
/// pipe and the shell exits without running anything.
///
/// The shell runs the program through `env`, which removes what the shell
/// added to the environment (see [`SHELL_VARIABLES`]) and puts back the
/// caller's own values of those names.
///
/// Bash, which is `/bin/sh` on macOS, imports functions exported in its
/// environment, and one named `read` would release the gate at once. The
/// gate unsets it first. The other names it uses (`unset`, `exit`, `exec`)
/// are special builtins, which a function cannot replace in the POSIX mode
/// bash runs in as `sh`; `env` is named by its path; and a non-interactive
/// `sh` expands no aliases and reads neither `ENV` nor `BASH_ENV`.
const GATE: &str = "unset -f read\nread -r _ || exit 1\nexec /usr/bin/env \"$@\"";

/// The variables a POSIX shell may add to or change in the environment of
/// what it runs: `bash` adds `PWD` and `SHLVL`, `dash` adds `PWD`.
const SHELL_VARIABLES: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

/// How many of a process's last stderr bytes [`Stderr::Kept`] keeps.
pub const STDERR_KEPT: usize = 16 * 1024;

/// How many set-aside unreadable entries [`ProcessLedger::reap`] keeps.
const UNREADABLE_KEPT: usize = 16;

/// The variable set, to `1`, in the environment of every process botd runs
/// for a thread, whatever the harness. A `botd` command that finds it knows
/// an agent runs it, and does not change files on its own word.
pub const AGENT_MARKER: &str = "BOTD_AGENT";

/// Whether the process `pid`, or a process above it, was started with
/// [`AGENT_MARKER`] in its environment. A marked shell that stays alive
/// while its command runs still identifies the agent after `env -u`.
pub fn runs_under_agent(pid: i32) -> bool {
    let mut at = pid;
    // A bound, in case a chain read while processes exit loops.
    for _ in 0..64 {
        if at <= 1 {
            return false;
        }
        let (marked, parent) = agent_and_parent(at);
        if marked {
            return true;
        }
        match parent {
            Some(up) => at = up,
            None => return false,
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn agent_and_parent(pid: i32) -> (bool, Option<i32>) {
    mac_process(pid, sysinfo::UpdateKind::Always)
}

#[cfg(target_os = "macos")]
fn mac_process(pid: i32, environ: sysinfo::UpdateKind) -> (bool, Option<i32>) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

    let pid = sysinfo::Pid::from_u32(pid.cast_unsigned());
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_environ(environ),
    );
    let Some(process) = system.process(pid) else {
        return (false, None);
    };
    let marker = format!("{AGENT_MARKER}=1");
    let has_marker = process
        .environ()
        .iter()
        .any(|entry| entry == marker.as_str());
    let parent = process.parent().map(|pid| pid.as_u32().cast_signed());
    (has_marker, parent)
}

/// A process's parent, when the system reports one.
#[cfg(target_os = "macos")]
pub fn parent_of(pid: i32) -> Option<i32> {
    mac_process(pid, sysinfo::UpdateKind::Never).1
}

#[cfg(not(target_os = "macos"))]
fn agent_and_parent(pid: i32) -> (bool, Option<i32>) {
    if environ_has_marker(pid) {
        (true, None)
    } else {
        (false, parent_of(pid))
    }
}

#[cfg(not(target_os = "macos"))]
fn environ_has_marker(pid: i32) -> bool {
    let Ok(environ) = fs::read(format!("/proc/{pid}/environ")) else {
        return false;
    };
    let marker = format!("{AGENT_MARKER}=1");
    environ
        .split(|byte| *byte == 0)
        .any(|entry| entry == marker.as_bytes())
}

/// A process's parent, where `/proc` says.
#[cfg(not(target_os = "macos"))]
pub fn parent_of(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold anything; the fields
    // after its last `)` are the state and then the parent.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The line that releases the gate.
const RELEASE: &[u8] = b"go\n";

/// The folder of the ledger that holds what a session needs for as long as it
/// runs.
const SCRATCH: &str = "scratch";

/// The file whose lock marks the folder's live owner.
const OWNER_LOCK: &str = "owner.lock";

/// One server process's identity, minted at boot.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ServerInstanceId(Uuid);

impl ServerInstanceId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }
}

/// When a process started, as this machine's kernel records it. It does
/// not depend on the time zone or the locale of whoever reads it. Compare
/// two readings only for equality, and only on the same machine.
///
/// On Linux it is the boot id and the start time in clock ticks from
/// `/proc`. Elsewhere it is `ps`'s start time read in UTC, to the second.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StartTime(String);

/// What the ledger knows about one harness process.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub pid: i32,
    /// The process group, which is the pid: the process leads its own group.
    pub pgid: i32,
    pub start_time: StartTime,
    pub server: ServerInstanceId,
    pub program: String,
    /// The thread the process serves, when it serves one. The server reads
    /// it to tell an agent's connection to its own thread. An entry written
    /// before this field existed has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadId>,
}

/// A harness program to run. The child gets exactly `env` and nothing of
/// the server's own environment, so an adapter decides every variable a
/// harness sees.
#[derive(Clone, PartialEq, Eq)]
pub struct ProgramSpec {
    /// An absolute path to an executable file. No search path is used, so
    /// what runs does not depend on `PATH`.
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub stderr: Stderr,
    /// The thread the process serves, which the ledger records. A process
    /// that serves none, such as a probe, has `None`.
    pub thread: Option<ThreadId>,
}

/// Shows the names in `env` and not their values, which can be credentials.
impl std::fmt::Debug for ProgramSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<_> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("ProgramSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env", &env)
            .field("stderr", &self.stderr)
            .field("thread", &self.thread)
            .finish()
    }
}

/// Where a harness process's stderr goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Stderr {
    /// The last [`STDERR_KEPT`] bytes are kept for
    /// [`OwnedProcess::stderr`]. A task drains the pipe, so the process
    /// never waits on it, and the pipe is not the server's own stderr, so
    /// no helper the process leaves behind holds that open.
    #[default]
    Kept,
    /// A pipe the caller takes from [`OwnedProcess::child_mut`] and must
    /// drain.
    Piped,
    Discarded,
}

/// The ledger folder, owned by one live server.
///
/// What it guarantees, and what it does not:
///
/// - The harness program runs only after its entry is durable. Between
///   the fork and the release, the process is a `/bin/sh` waiting on its
///   stdin. It does no work, and if the server dies in that window the
///   shell sees the pipe close and exits.
/// - A helper that leaves the group with `setsid` or `setpgid` is no longer
///   in the group, and neither closing nor reaping reaches it.
/// - Start times have the resolution in [`StartTime`]: on macOS a second.
///   A pid reused by a process that started in the same second as the
///   recorded one is taken for the recorded one.
/// - A group whose leader is gone is killed without a start-time check,
///   because a dead leader's start time cannot be read; see
///   [`ProcessLedger::reap`].
/// - The folder has one owner at a time: [`ProcessLedger::open`] holds an
///   exclusive lock until the ledger is dropped or the server dies, and a
///   second open fails while the first owner lives.
pub struct ProcessLedger {
    dir: PathBuf,
    server: ServerInstanceId,
    /// Locked for as long as this server owns the folder. The kernel drops
    /// the lock when the process dies, however it dies.
    _owner: fs::File,
}

/// What [`ProcessLedger::reap`] did with each entry another server left.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Reaped {
    /// The group was still there and was killed.
    pub killed: Vec<LedgerEntry>,
    /// The pid now belongs to another process, so the group was left alone.
    pub reused: Vec<LedgerEntry>,
    /// Nothing of the group was left.
    pub gone: Vec<LedgerEntry>,
    /// The group was killed and some of it was still there after a wait,
    /// or the kill was refused. The entry is kept for the next reap.
    pub survived: Vec<LedgerEntry>,
    /// Files that held no readable entry. An unreadable entry is renamed
    /// with an `.unreadable` suffix and kept for inspection, the newest
    /// sixteen of them; a write a crash interrupted is removed.
    pub unreadable: Vec<PathBuf>,
}

impl ProcessLedger {
    /// Opens the ledger folder, creating it owner-only, and takes its lock.
    ///
    /// Fails with [`io::ErrorKind::ResourceBusy`] while another live
    /// ledger owns the folder: two owners would reap each other's groups.
    pub fn open(dir: &Path, server: ServerInstanceId) -> io::Result<Arc<Self>> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let owner = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(OWNER_LOCK))?;
        match owner.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    format!("another live server owns the ledger at {}", dir.display()),
                ));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        // The folder has one owner at a time, so what an earlier server left
        // in its scratch folder is nobody's.
        match fs::remove_dir_all(dir.join(SCRATCH)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(Arc::new(Self {
            dir: dir.to_owned(),
            server,
            _owner: owner,
        }))
    }

    /// A new, empty folder for `purpose` inside the ledger's own, which only
    /// the user can enter, and which no other user can create or replace
    /// the way a folder under a shared temporary directory can. It is named
    /// for the caller to remove when it is done, and a server that opens the
    /// ledger later removes what is left.
    pub fn scratch_folder(&self, purpose: &str) -> io::Result<PathBuf> {
        use std::os::unix::fs::DirBuilderExt as _;
        let dir = self
            .dir
            .join(SCRATCH)
            .join(format!("{purpose}-{}", uuid::Uuid::new_v4().simple()));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        Ok(dir)
    }

    pub const fn server(&self) -> ServerInstanceId {
        self.server
    }

    /// Every readable entry in the ledger, from any server.
    pub fn entries(&self) -> io::Result<Vec<LedgerEntry>> {
        Self::read_entries(&self.dir)
    }

    /// Every readable entry in a ledger folder, without owning it.
    pub fn read_entries(dir: &Path) -> io::Result<Vec<LedgerEntry>> {
        Ok(entry_files(dir)?
            .into_iter()
            .filter_map(|file| file.entry.ok())
            .collect())
    }

    /// Terminates the process groups that servers other than this one left,
    /// and removes their entries.
    ///
    /// A group is killed when its leader still runs with the recorded start
    /// time. A leader pid that runs with another start time is another
    /// process, and its group is left alone.
    ///
    /// A group whose leader is gone but which still has members is killed
    /// too. While a group of that id has members the system does not reuse
    /// the id for a new process, so the group is the recorded one unless all
    /// of the following happened before this reap: every process of the
    /// recorded group ended, another process got the same pid, made itself
    /// the leader of a new group, and exited while that group still had
    /// members. Only then is a stranger's group killed.
    ///
    /// An entry whose write a crash interrupted (a `.tmp` file) is reaped
    /// like any other if it is complete. Its program never ran: the gate
    /// waits for the rename. One that cannot be read is removed, and an
    /// unreadable `.json` entry is set aside. Both are reported, and neither
    /// stops the reap.
    pub fn reap(&self) -> io::Result<Reaped> {
        let mut reaped = Reaped::default();
        for file in entry_files(&self.dir)? {
            let Ok(entry) = file.entry else {
                if file.complete {
                    let mut aside = file.path.clone().into_os_string();
                    aside.push(".unreadable");
                    fs::rename(&file.path, &aside)?;
                    sync_dir(&file.path)?;
                } else {
                    remove_durably(&file.path)?;
                }
                reaped.unreadable.push(file.path);
                continue;
            };
            if entry.server == self.server {
                continue;
            }
            match leader(&entry) {
                Leader::Other => reaped.reused.push(entry),
                Leader::Gone if !group_exists(entry.pgid) => reaped.gone.push(entry),
                Leader::Ours | Leader::Gone => {
                    let sent = kill_group(entry.pgid, Signal::KILL);
                    if !(sent && wait_for_group_exit(entry.pgid, GROUP_EXIT_WAIT)) {
                        reaped.survived.push(entry);
                        continue;
                    }
                    reaped.killed.push(entry);
                }
            }
            remove_durably(&file.path)?;
        }
        prune_unreadable(&self.dir)?;
        Ok(reaped)
    }

    /// Starts `spec` as the leader of a new process group with piped stdin
    /// and stdout and stderr as `spec` says, records it in the ledger, and
    /// only then lets the program run.
    ///
    /// Fails before anything starts when the program is not an absolute
    /// path to an executable file.
    ///
    /// The slow parts (reading the start time and syncing the entry to
    /// disk) run on a blocking thread. If the returned future is dropped
    /// part way, the program never runs: the process is killed and its
    /// entry removed, at the latest when the blocking step returns.
    pub async fn spawn(self: &Arc<Self>, mut spec: ProgramSpec) -> io::Result<OwnedProcess> {
        check_program(&spec.program)?;
        if spec.thread.is_some() {
            spec.env.retain(|(name, _)| name != AGENT_MARKER);
            spec.env.push((AGENT_MARKER.into(), "1".into()));
        }
        let program = spec.program.to_string_lossy().into_owned();
        let thread = spec.thread;
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(GATE)
            .arg("botd-harness")
            .args(env_arguments(&spec.env))
            .arg(&spec.program)
            .args(&spec.args)
            .env_clear()
            .envs(spec.env)
            .current_dir(&spec.cwd)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match spec.stderr {
                Stderr::Kept | Stderr::Piped => Stdio::piped(),
                Stderr::Discarded => Stdio::null(),
            })
            .kill_on_drop(false);
        let mut child = command.spawn()?;
        let pid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .ok_or_else(|| io::Error::other("the child has no pid"))?;
        let stderr = match spec.stderr {
            Stderr::Kept => child.stderr.take().map(keep_tail),
            Stderr::Piped | Stderr::Discarded => None,
        };
        let held = OwnedProcess {
            child,
            pgid: pid,
            entry: None,
            path: self.dir.join(format!("{}-{pid}.json", self.server.0)),
            recorded: false,
            stderr,
        };
        let server = self.server;
        // The blocking task owns the process: if this future is dropped,
        // the task still finishes and dropping its result kills the group.
        let mut owned = tokio::task::spawn_blocking(move || record(held, server, program, thread))
            .await
            .map_err(io::Error::other)??;
        let stdin = owned
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("the child has no stdin"))?;
        stdin.write_all(RELEASE).await?;
        stdin.flush().await?;
        Ok(owned)
    }
}

/// Refuses a program the gate would not run: not an absolute path, one the
/// gate's `env` would read as a variable, or not an executable file.
fn check_program(program: &Path) -> io::Result<()> {
    let shown = program.display();
    if !program.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the harness program must be an absolute path, not `{shown}`"),
        ));
    }
    if program.as_os_str().as_bytes().contains(&b'=') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the harness program's path may not hold `=`: `{shown}`"),
        ));
    }
    let metadata = fs::metadata(program).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("the harness program `{shown}` cannot be found: {e}"),
        )
    })?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("the harness program `{shown}` is not an executable file"),
        ));
    }
    Ok(())
}

/// The arguments to the gate's `env` that leave the environment as `env`
/// says: each shell variable the caller did not set is removed, and each
/// one it did is set back to the caller's value.
fn env_arguments(env: &[(OsString, OsString)]) -> Vec<OsString> {
    let mut removed = Vec::new();
    let mut restored = Vec::new();
    for name in SHELL_VARIABLES {
        let given = env.iter().rev().find(|(n, _)| n == OsStr::new(name));
        match given {
            Some((_, value)) => {
                let mut pair = OsString::from(name);
                pair.push("=");
                pair.push(value);
                restored.push(pair);
            }
            None => removed.extend([OsString::from("-u"), OsString::from(name)]),
        }
    }
    removed.push(OsString::from("--"));
    removed.extend(restored);
    removed
}

/// The kept end of a process's stderr.
type Tail = Arc<Mutex<VecDeque<u8>>>;

/// Drains `stderr` on a task of its own, keeping the last bytes.
fn keep_tail(mut stderr: tokio::process::ChildStderr) -> (Tail, AbortHandle) {
    let tail: Tail = Arc::default();
    let kept = Arc::clone(&tail);
    let task = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buf).await {
            let mut kept = kept
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            kept.extend(&buf[..n]);
            let over = kept.len().saturating_sub(STDERR_KEPT);
            kept.drain(..over);
        }
    });
    (tail, task.abort_handle())
}

/// Removes all but the newest [`UNREADABLE_KEPT`] set-aside entries.
fn prune_unreadable(dir: &Path) -> io::Result<()> {
    let mut aside = Vec::new();
    for file in fs::read_dir(dir)? {
        let file = file?;
        if file.path().extension().is_some_and(|e| e == "unreadable") {
            let modified = file.metadata()?.modified()?;
            aside.push((modified, file.path()));
        }
    }
    if aside.len() <= UNREADABLE_KEPT {
        return Ok(());
    }
    aside.sort();
    for (_, path) in &aside[..aside.len() - UNREADABLE_KEPT] {
        remove_durably(path)?;
    }
    Ok(())
}

/// Reads the start time of the held process and writes its entry durably.
fn record(
    mut held: OwnedProcess,
    server: ServerInstanceId,
    program: String,
    thread: Option<ThreadId>,
) -> io::Result<OwnedProcess> {
    let start_time = start_time(held.pgid)
        .ok_or_else(|| io::Error::other("the held process has no start time"))?;
    let entry = LedgerEntry {
        pid: held.pgid,
        pgid: held.pgid,
        start_time,
        server,
        program,
        thread,
    };
    write_durably(&held.path, &serde_json::to_vec(&entry)?)?;
    held.entry = Some(entry);
    held.recorded = true;
    Ok(held)
}

/// One file in the ledger folder that holds, or should hold, an entry.
struct EntryFile {
    path: PathBuf,
    /// A renamed `.json` file, as opposed to a `.tmp` a write left behind.
    complete: bool,
    entry: Result<LedgerEntry, io::Error>,
}

fn entry_files(dir: &Path) -> io::Result<Vec<EntryFile>> {
    let mut files = Vec::new();
    for file in fs::read_dir(dir)? {
        let path = file?.path();
        let complete = match path.extension().and_then(|e| e.to_str()) {
            Some("json") => true,
            Some("tmp") => false,
            _ => continue,
        };
        let entry = fs::read(&path).and_then(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        });
        files.push(EntryFile {
            path,
            complete,
            entry,
        });
    }
    Ok(files)
}

/// A harness process this server owns. Dropping it kills its group and
/// removes its entry, so a clean server exit leaves nothing running.
pub struct OwnedProcess {
    child: Child,
    pgid: i32,
    /// `None` until the entry is written.
    entry: Option<LedgerEntry>,
    path: PathBuf,
    recorded: bool,
    /// The kept end of stderr and the task that drains it, for
    /// [`Stderr::Kept`].
    stderr: Option<(Tail, AbortHandle)>,
}

impl OwnedProcess {
    /// The last bytes the process wrote to stderr, for [`Stderr::Kept`]:
    /// what a harness says when it cannot start, such as a sign-in error.
    /// Empty for the other modes.
    pub fn stderr(&self) -> String {
        self.stderr.as_ref().map_or_else(String::new, |(tail, _)| {
            let tail = tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (a, b) = tail.as_slices();
            String::from_utf8_lossy(&[a, b].concat()).into_owned()
        })
    }

    /// The entry the ledger holds for the process.
    ///
    /// # Panics
    ///
    /// Never for a process [`ProcessLedger::spawn`] returned: it is
    /// recorded before it is returned.
    pub fn entry(&self) -> &LedgerEntry {
        self.entry.as_ref().expect("a returned process is recorded")
    }

    /// The child, to take its pipes from.
    pub const fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Lets the process exit on its own for up to `grace` (the caller closed
    /// its stdin), then kills its whole group, and removes the entry.
    pub async fn terminate(mut self, grace: Duration) {
        let _ = tokio::time::timeout(grace, self.child.wait()).await;
        let pgid = self.pgid;
        let _ = kill_group(pgid, Signal::KILL);
        let _ = self.child.wait().await;
        let recorded = std::mem::take(&mut self.recorded);
        let path = std::mem::take(&mut self.path);
        tokio::task::spawn_blocking(move || {
            let _ = wait_for_group_exit(pgid, GROUP_EXIT_WAIT);
            if recorded {
                // A failed removal leaves an entry the next boot finds gone.
                let _ = remove_durably(&path);
            }
        })
        .await
        .ok();
        // Terminated: dropping it now has nothing left to do.
        self.pgid = 0;
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        // A helper that left the group may hold the pipe open forever.
        if let Some((_, task)) = &self.stderr {
            task.abort();
        }
        if self.pgid != 0 {
            let _ = kill_group(self.pgid, Signal::KILL);
            // tokio reaps the leader in the background once the child is dropped.
        }
        if std::mem::take(&mut self.recorded) {
            let _ = remove_durably(&self.path);
        }
    }
}

/// Signals a group. False when the signal was refused; a group that is
/// already gone counts as signalled.
fn kill_group(pgid: i32, signal: Signal) -> bool {
    Pid::from_raw(pgid).is_some_and(
        |pid| match rustix::process::kill_process_group(pid, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => true,
            Err(_) => false,
        },
    )
}

fn group_exists(pgid: i32) -> bool {
    Pid::from_raw(pgid).is_some_and(|pid| rustix::process::test_kill_process_group(pid).is_ok())
}

/// Waits up to `limit` for the group to be gone, and says whether it is.
fn wait_for_group_exit(pgid: i32, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while group_exists(pgid) {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// What runs under a ledger entry's pid now.
enum Leader {
    /// The process the entry recorded: its start time still matches.
    Ours,
    /// Another process that took the pid. Not provably ours, so left alone.
    Other,
    /// No process has the pid.
    Gone,
}

fn leader(entry: &LedgerEntry) -> Leader {
    // The start time is read first: a leader that exits between a liveness
    // check and the read would otherwise look like a stranger.
    for _ in 0..3 {
        match start_time(entry.pid) {
            Some(now) if now == entry.start_time => return Leader::Ours,
            Some(_) => return Leader::Other,
            None => {
                let runs = Pid::from_raw(entry.pid)
                    .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok());
                if !runs {
                    return Leader::Gone;
                }
                // Exiting, or not yet visible: look again.
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    Leader::Other
}

/// When `pid` started, or `None` if it is not running. Blocking: on macOS
/// it runs `ps`.
#[cfg(target_os = "linux")]
pub fn start_time(pid: i32) -> Option<StartTime> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold spaces or `)`, so
    // the fields are counted from the last `)`. The start time is field 22,
    // the 20th after the name.
    let ticks = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(StartTime(format!("linux:{}:{ticks}", boot.trim())))
}

/// When `pid` started, or `None` if it is not running. Blocking: on macOS
/// it runs `ps`.
#[cfg(not(target_os = "linux"))]
pub fn start_time(pid: i32) -> Option<StartTime> {
    let out = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        // `lstart` is printed in local time and the local language: pin both.
        .env("TZ", "UTC0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (out.status.success() && !text.is_empty()).then(|| StartTime(format!("utc:{text}")))
}

fn write_durably(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    sync_dir(path)
}

fn remove_durably(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    }
    sync_dir(path)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn only_an_exact_environment_entry_marks_a_process() {
        use std::io::Read as _;
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;
        use std::os::unix::process::CommandExt as _;

        if std::env::args_os().next().unwrap() == "BOTD_AGENT=1" {
            io::stderr().write_all(b"R").unwrap();
            io::stdin().read_line(&mut String::new()).unwrap();
            return;
        }
        for (value, expected) in [("1", true), ("10", false)] {
            // Spawn can return before the new process environment is readable.
            // The child signals on its own stderr and stays alive on stdin.
            let (mut ready, signal) = UnixStream::pair().unwrap();
            ready
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .arg0("BOTD_AGENT=1")
                .args([
                    "--exact",
                    "process::tests::only_an_exact_environment_entry_marks_a_process",
                ])
                .env(AGENT_MARKER, value)
                .env("OTHER", "text BOTD_AGENT=1")
                .stderr(Stdio::from(OwnedFd::from(signal)))
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let mut byte = [0];
            let result = ready.read_exact(&mut byte);
            if result.is_err() || byte != *b"R" {
                let _ = child.kill();
                let _ = child.wait();
                panic!("marker child did not signal readiness: {result:?}, {byte:?}");
            }
            let pid = child.id().cast_signed();
            let marked = agent_and_parent(pid).0;
            let parent = parent_of(pid);
            assert!(child.wait().unwrap().success());
            let own_pid = Some(std::process::id().cast_signed());
            assert_eq!(marked, expected);
            assert_eq!(parent, own_pid);
        }
    }

    /// A spec's `Debug` names its variables and leaves their values out.
    #[test]
    fn a_spec_prints_no_variable_values() {
        let spec = ProgramSpec {
            program: "/bin/true".into(),
            args: Vec::new(),
            cwd: "/".into(),
            env: vec![("ANTHROPIC_API_KEY".into(), "sk-secret".into())],
            stderr: Stderr::Kept,
            thread: None,
        };
        let shown = format!("{spec:?}");
        assert!(shown.contains("ANTHROPIC_API_KEY"), "{shown}");
        assert!(!shown.contains("sk-secret"), "{shown}");
    }

    /// The gate as the server leaves it when it dies before the release:
    /// stdin at its end. The program must not run.
    #[test]
    fn a_gate_whose_server_died_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", GATE, "botd-harness", "touch"])
            .arg(&ran)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(1));
        assert!(!ran.exists(), "the program ran without a release");
    }

    /// A function exported in the harness's environment cannot stand in
    /// for the gate's commands: the program still waits for its release.
    #[test]
    fn exported_functions_do_not_open_the_gate() {
        for name in ["read", "exit", "exec", "unset"] {
            let dir = tempfile::tempdir().unwrap();
            let ran = dir.path().join("ran");
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", GATE, "botd-harness", "touch"])
                .arg(&ran)
                .env(format!("BASH_FUNC_{name}%%"), "() { return 0; }")
                .stdin(Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(1), "{name}");
            assert!(!ran.exists(), "a function named {name} opened the gate");
        }
    }
}
