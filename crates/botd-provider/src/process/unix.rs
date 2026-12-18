//! Provider process trees on macOS and Linux: process groups, behind a
//! shell gate.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, Command};

use super::{LedgerEntry, OwnedProcess, ProgramSpec, StartTime, Stderr};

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

/// The line that releases the gate.
const RELEASE: &[u8] = b"go\n";

/// The process group a provider process leads.
pub(super) struct Tree(i32);

impl Tree {
    /// Kills every process in the group.
    pub(super) fn kill(&self) {
        let _ = kill_group(self.0, Signal::KILL);
    }

    /// Waits up to `limit` for the group to be gone, and says whether it is.
    pub(super) fn wait_gone(&self, limit: Duration) -> bool {
        wait_for_group_exit(self.0, limit)
    }
}

/// Starts `spec` as the leader of a new process group, held by the gate.
pub(super) fn spawn_held(spec: &ProgramSpec) -> io::Result<(Child, Tree)> {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(GATE)
        .arg("botd-provider")
        .args(env_arguments(&spec.env))
        .arg(&spec.program)
        .args(&spec.args)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&spec.cwd)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(match spec.stderr {
            Stderr::Kept | Stderr::Piped => Stdio::piped(),
            Stderr::Discarded => Stdio::null(),
        })
        .kill_on_drop(false);
    let child = command.spawn()?;
    let pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .ok_or_else(|| io::Error::other("the child has no pid"))?;
    Ok((child, Tree(pid)))
}

/// Lets the held program run: writes the gate's line.
pub(super) async fn release(owned: &mut OwnedProcess) -> io::Result<()> {
    let stdin = owned
        .child
        .stdin
        .as_mut()
        .ok_or_else(|| io::Error::other("the child has no stdin"))?;
    stdin.write_all(RELEASE).await?;
    stdin.flush().await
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

/// What [`reap`] did with an entry.
pub(super) enum Reap {
    Killed,
    Reused,
    Gone,
    Survived,
}

/// Kills the group of an entry another server left, when it is still the
/// recorded one.
pub(super) fn reap(entry: &LedgerEntry, wait: Duration) -> Reap {
    match leader(entry) {
        Leader::Other => Reap::Reused,
        Leader::Gone if !group_exists(entry.pgid) => Reap::Gone,
        Leader::Ours | Leader::Gone => {
            let sent = kill_group(entry.pgid, Signal::KILL);
            if sent && wait_for_group_exit(entry.pgid, wait) {
                Reap::Killed
            } else {
                Reap::Survived
            }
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

pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate as the server leaves it when it dies before the release:
    /// stdin at its end. The program must not run.
    #[test]
    fn a_gate_whose_server_died_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", GATE, "botd-provider", "touch"])
            .arg(&ran)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(1));
        assert!(!ran.exists(), "the program ran without a release");
    }

    /// A function exported in the provider's environment cannot stand in
    /// for the gate's commands: the program still waits for its release.
    #[test]
    fn exported_functions_do_not_open_the_gate() {
        for name in ["read", "exit", "exec", "unset"] {
            let dir = tempfile::tempdir().unwrap();
            let ran = dir.path().join("ran");
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", GATE, "botd-provider", "touch"])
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
