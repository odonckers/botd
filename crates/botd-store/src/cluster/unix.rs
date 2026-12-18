//! The managed cluster on macOS and Linux: `postgres` on a Unix socket,
//! run by a watchdog script that stops it when botd lets go.

use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use super::{
    Binaries, ClusterError, ClusterSpec, DATABASE, ROLE, STOP_TIMEOUT, THROWAWAY_SETTINGS,
    io_error, open_log,
};
use crate::target::Target;

/// The longest a socket path may be: `sun_path` holds 104 bytes on macOS,
/// with the terminating zero.
const SOCKET_PATH_MAX: usize = 103;

/// The name of the socket file in the socket directory, for the default port.
pub(super) const SOCKET_FILE: &str = ".s.PGSQL.5432";

/// Runs `"$@"` in the background and waits on it, and ends it when stdin
/// closes. Its first argument is a directory to remove afterwards, or empty.
///
/// A background command's own stdin is `/dev/null`, so the lifeline moves to
/// file descriptor 3. A subshell watches it with `read`, a builtin, so that
/// killing the subshell leaves nothing behind that still holds the pipe:
/// with `cat`, a `postgres` that ended on its own left a `cat` waiting until
/// botd let go. When the pipe closes, SIGINT asks `postgres` for a fast
/// shutdown. The script's status is `postgres`'s.
const WATCHDOG: &str = r#"cleanup=$1; shift
exec 3<&0 </dev/null
"$@" >&2 3<&- &
pg=$!
( read -r _ <&3; kill -s INT "$pg" 2>/dev/null ) &
watcher=$!
wait "$pg"
status=$?
kill "$watcher" 2>/dev/null
wait "$watcher" 2>/dev/null
if [ -n "$cleanup" ]; then rm -rf "$cleanup"; fi
exit "$status""#;

/// The flags `initdb` gets for logins: a password, or trust for a
/// throwaway cluster, over the socket, and no TCP at all.
pub(super) fn auth_flags(password: bool) -> [&'static str; 2] {
    if password {
        ["--auth-local=scram-sha-256", "--auth-host=reject"]
    } else {
        ["--auth-local=trust", "--auth-host=reject"]
    }
}

pub(super) struct Running {
    /// The watchdog script, which ends when `postgres` does.
    script: Option<Child>,
    /// The write end of the lifeline. Closing it stops `postgres`.
    lifeline: Option<ChildStdin>,
}

/// Starts `postgres` behind the watchdog, and the target it serves.
pub(super) fn launch(
    bins: &Binaries,
    spec: &ClusterSpec,
    password: Option<&str>,
) -> Result<(Running, Target), ClusterError> {
    let log = open_log(&spec.log)?;
    let mut script = Command::new("/bin/sh")
        .arg("-c")
        .arg(WATCHDOG)
        .arg("botd-postgres")
        .arg(spec.throwaway_root.as_deref().unwrap_or(Path::new("")))
        .arg(&bins.postgres)
        .arg("-D")
        .arg(&spec.data_dir)
        .args(["-c", "listen_addresses="])
        .arg("-c")
        .arg(format!(
            "unix_socket_directories=\"{}\"",
            spec.socket_dir.display()
        ))
        .args(["-c", "unix_socket_permissions=0700"])
        .args(["-c", "port=5432"])
        .args(["-c", "log_checkpoints=off"])
        // The default, POSIX shared memory, is removed by systemd when
        // the user has no session left, which kills a server that a
        // user-level service runs.
        .args(["-c", "dynamic_shared_memory_type=mmap"])
        .args(if spec.throwaway_root.is_some() {
            THROWAWAY_SETTINGS
        } else {
            &[]
        })
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        // Its own process group: a Ctrl-C aimed at botd must not stop the
        // database before botd has stopped using it.
        .process_group(0)
        .spawn()
        .map_err(io_error("starting postgres"))?;
    let lifeline = script.stdin.take();
    let target = Target::socket(&spec.socket_dir, ROLE, DATABASE, password);
    // On an error, dropping `running` closes the lifeline and stops what started.
    let running = Running {
        script: Some(script),
        lifeline,
    };
    Ok((running, target))
}

impl Running {
    /// How the script ended, when it has.
    pub(super) fn ended(&mut self) -> Result<Option<String>, ClusterError> {
        Ok(self
            .script
            .as_mut()
            .map(Child::try_wait)
            .transpose()
            .map_err(io_error("waiting for postgres"))?
            .flatten()
            .map(|status| status.to_string()))
    }

    /// Closes the lifeline, which makes the watchdog ask `postgres` to
    /// shut down.
    fn signal(&mut self) {
        drop(self.lifeline.take());
    }

    pub(super) fn shut_down(&mut self) -> Result<(), ClusterError> {
        self.signal();
        let Some(script) = self.script.as_mut() else {
            return Ok(());
        };
        let deadline = Instant::now() + STOP_TIMEOUT;
        loop {
            match script.try_wait() {
                Ok(Some(_)) => {
                    self.script = None;
                    return Ok(());
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => {
                    return Err(ClusterError::Failed(format!(
                        "postgres is still shutting down after {} seconds",
                        STOP_TIMEOUT.as_secs()
                    )));
                }
                Err(e) => return Err(io_error("waiting for postgres")(e)),
            }
        }
    }
}

impl Drop for Running {
    /// The last resort, for a cluster that nobody stopped: start the
    /// shutdown, which the watchdog carries out, and reap the script on a
    /// thread of its own, so that the thread that drops this never waits.
    fn drop(&mut self) {
        self.signal();
        if let Some(mut script) = self.script.take() {
            let _ = std::thread::Builder::new()
                .name("botd-postgres-reaper".to_owned())
                .spawn(move || script.wait());
        }
    }
}

/// The socket's path must fit a socket address and survive being written
/// into a `postgres` option.
pub(super) fn check_socket(spec: &ClusterSpec) -> Result<(), ClusterError> {
    let socket = spec.socket_dir.join(SOCKET_FILE);
    if socket.as_os_str().len() > SOCKET_PATH_MAX {
        return Err(ClusterError::Failed(format!(
            "{} is too long for a Unix socket, which holds at most {SOCKET_PATH_MAX} bytes of \
             path; set XDG_RUNTIME_DIR to a shorter directory",
            socket.display()
        )));
    }
    let text = spec.socket_dir.to_string_lossy();
    if text.contains(['"', '\n', '\\']) {
        return Err(ClusterError::Failed(format!(
            "{text} holds a quote, a backslash or a line break, which postgres cannot take in a \
             socket directory"
        )));
    }
    Ok(())
}

/// Flushes the folder a cluster was renamed into.
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir).and_then(|dir| dir.sync_all())
}

/// Stops a `postgres` that a crashed server left running on the data
/// directory, with a fast shutdown, and waits for it. A `postmaster.pid`
/// that does not name such a server is removed.
///
/// The number in the file is the last server's. After a reboot, or just long
/// enough, it names whatever process has it now, and `pg_ctl` would send that
/// process an interrupt. So the process is asked what it is first.
pub(super) fn stop_leftover(bins: &Binaries, data: &Path) -> Result<(), ClusterError> {
    let pid_file = data.join("postmaster.pid");
    let text = match fs::read_to_string(&pid_file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error(format!("reading {}", pid_file.display()))(e)),
    };
    let ours = match text
        .lines()
        .next()
        .and_then(|line| line.trim().parse().ok())
    {
        Some(pid) => command_of(pid)
            .map_err(io_error("asking ps about the process in postmaster.pid"))?
            .is_some_and(|command| is_postmaster_of(&command, data)),
        None => false,
    };
    if !ours {
        return match fs::remove_file(&pid_file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(io_error(format!("removing {}", pid_file.display()))(e))
            }
            _ => Ok(()),
        };
    }
    let output = Command::new(&bins.pg_ctl)
        .arg("-D")
        .arg(data)
        .args(["stop", "--mode=fast", "--wait"])
        .arg(format!("--timeout={}", STOP_TIMEOUT.as_secs()))
        .stdin(Stdio::null())
        .output()
        .map_err(io_error(format!("running {}", bins.pg_ctl.display())))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(ClusterError::Failed(format!(
            "a postgres left running on {} would not stop: {}",
            data.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// The command line of process `pid`, `None` when there is no such process.
/// Asks `ps`, which Linux and macOS both have, and on a Linux without it
/// reads `/proc`.
fn command_of(pid: u32) -> io::Result<Option<String>> {
    let ps = Command::new("ps")
        .args(["-ww", "-o", "command=", "-p"])
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match ps {
        Ok(output) => {
            let command = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            Ok((output.status.success() && !command.is_empty()).then_some(command))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match fs::read(format!("/proc/{pid}/cmdline")) {
                Ok(bytes) => Ok(Some(
                    String::from_utf8_lossy(&bytes)
                        .trim_end_matches('\0')
                        .replace('\0', " "),
                )),
                // `/proc` is there and has no such process.
                Err(_) if Path::new("/proc/self").exists() => Ok(None),
                // No `ps`, and no `/proc` to ask instead.
                Err(_) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Whether `command`, a process's command line, is a `postgres` run on the
/// data directory `data`: `.../postgres -D <data> ...`.
fn is_postmaster_of(command: &str, data: &Path) -> bool {
    let Some((program, args)) = command.split_once(" -D ") else {
        return false;
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let data = data.to_string_lossy();
    matches!(program, "postgres" | "postmaster")
        && args
            .strip_prefix(data.as_ref())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// The cluster's database on its socket.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Windows twin fails when no port is recorded"
)]
pub(super) fn attach(spec: &ClusterSpec, password: Option<&str>) -> Result<Target, ClusterError> {
    Ok(Target::socket(&spec.socket_dir, ROLE, DATABASE, password))
}

/// Whether something listens on the cluster's socket.
pub(super) fn answers(spec: &ClusterSpec) -> bool {
    std::os::unix::net::UnixStream::connect(spec.socket_dir.join(SOCKET_FILE)).is_ok()
}

/// The cluster's socket.
pub(super) fn listens_on(spec: &ClusterSpec) -> String {
    spec.socket_dir.join(SOCKET_FILE).display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_postgres_run_on_the_data_directory_is_ours() {
        let data = Path::new("/home/u/.local/share/botd/postgres");
        for (command, ours) in [
            (
                "/usr/lib/postgresql/16/bin/postgres -D /home/u/.local/share/botd/postgres -c listen_addresses=",
                true,
            ),
            ("postgres -D /home/u/.local/share/botd/postgres", true),
            (
                "/opt/pg/bin/postmaster -D /home/u/.local/share/botd/postgres -c x=y",
                true,
            ),
            // Another cluster, a path that only starts alike, and other programs.
            (
                "/usr/lib/postgresql/16/bin/postgres -D /home/u/.local/share/botd/postgres2",
                false,
            ),
            ("/usr/lib/postgresql/16/bin/postgres -D /tmp/other", false),
            ("sleep 300", false),
            (
                "/bin/sh -c postgres -D /home/u/.local/share/botd/postgres",
                false,
            ),
            (
                "vim /home/u/.local/share/botd/postgres/postmaster.pid",
                false,
            ),
            ("", false),
        ] {
            assert_eq!(is_postmaster_of(command, data), ours, "{command}");
        }
    }

    #[test]
    fn this_process_is_found_by_its_number_and_a_dead_one_is_not() {
        let me = command_of(std::process::id()).unwrap().unwrap();
        assert!(me.contains("botd_store"), "{me}");
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        assert_eq!(command_of(pid).unwrap().as_deref(), Some("sleep 30"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(command_of(pid).unwrap(), None);
    }
}
