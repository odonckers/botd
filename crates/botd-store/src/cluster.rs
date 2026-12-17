//! The PostgreSQL cluster botd runs for itself.
//!
//! [`Cluster::start`] runs `initdb` once to create the cluster in the data
//! directory, starts `postgres` as a child process that listens on no
//! network port, only on a Unix socket in a directory only its owner can
//! enter, waits until it accepts connections, and creates the `botd`
//! database if it is missing. [`Cluster::stop`] shuts it down and waits.
//!
//! # Login
//!
//! The cluster is made with `--auth-local=trust --auth-host=reject`, and
//! its only role is a superuser named `botd`. Trust is safe here because
//! nothing else can reach the server: it has no TCP listener, the socket
//! directory is `0700`, and the socket file itself is `0700`. Peer
//! authentication would also check the caller's user name, but it needs
//! that name in the role, and botd cannot read it without the C library.
//!
//! # Shutdown
//!
//! `postgres` does not run as a plain child. A small shell script runs it,
//! and keeps the read end of a pipe whose write end botd holds. When that
//! pipe closes, because [`Cluster::stop`] dropped it or because botd died
//! in any way at all, the script asks `postgres` for a fast shutdown, so a
//! killed botd leaves no server behind. The script is in its own process
//! group, so a signal sent to botd's group does not reach it first.
//!
//! A `postgres` that outlives that anyway, because someone killed the
//! script, is stopped by the next [`Cluster::start`] with `pg_ctl stop`
//! before it starts a fresh one. Reusing it is not an option: botd would
//! not be its parent and could not stop it.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use crate::target::Target;

/// The role and the database the cluster is made with.
const ROLE: &str = "botd";
const DATABASE: &str = "botd";

/// How long a start may take before botd gives up. A start after a crash
/// replays the log first.
const START_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a shutdown may take.
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest a socket path may be: `sun_path` holds 104 bytes on macOS,
/// with the terminating zero.
const SOCKET_PATH_MAX: usize = 103;

/// The name of the socket file in the socket directory, for the default port.
const SOCKET_FILE: &str = ".s.PGSQL.5432";

/// The log is moved aside at start when it has grown past this.
const LOG_LIMIT: u64 = 8 * 1024 * 1024;

/// How much of the end of the log an error quotes.
const LOG_TAIL: u64 = 2048;

/// Runs `"$@"` in the background and waits on it, and ends it when stdin
/// closes. Its first argument is a directory to remove afterwards, or empty.
///
/// `cat` holds the lifeline on file descriptor 3, because a background
/// command's own stdin is `/dev/null`. SIGINT asks `postgres` for a fast
/// shutdown. The script's status is `postgres`'s.
const WATCHDOG: &str = r#"cleanup=$1; shift
exec 3<&0 </dev/null
"$@" >&2 3<&- &
pg=$!
( cat <&3 >/dev/null; kill -s INT "$pg" 2>/dev/null ) &
watcher=$!
wait "$pg"
status=$?
kill "$watcher" 2>/dev/null
if [ -n "$cleanup" ]; then rm -rf "$cleanup"; fi
exit "$status""#;

/// What a throwaway cluster adds: it trades every promise of durability for speed.
const THROWAWAY_SETTINGS: &[&str] = &[
    "-c",
    "fsync=off",
    "-c",
    "synchronous_commit=off",
    "-c",
    "full_page_writes=off",
    "-c",
    "max_connections=300",
];

/// Where the cluster lives and which `postgres` runs it.
#[derive(Clone, Debug)]
pub struct ClusterSpec {
    /// The cluster's directory, `$XDG_DATA_HOME/botd/postgres`. Created by
    /// `initdb` on the first start.
    pub data_dir: PathBuf,
    /// The directory of the Unix socket. Created owner-only if missing.
    pub socket_dir: PathBuf,
    /// The directory with `initdb`, `postgres` and `pg_ctl`; `None` looks
    /// for `postgres` on `PATH`.
    pub bin_dir: Option<PathBuf>,
    /// Where `postgres` writes its log. Appended to, and moved aside at the
    /// start when it is large.
    pub log: PathBuf,
    /// A cluster for tests: no `fsync` anywhere, so a crash can corrupt it,
    /// and the watchdog deletes this directory once `postgres` has
    /// stopped. It must hold the data directory and the log.
    pub throwaway: Option<PathBuf>,
}

/// Why a cluster did not start or stop.
#[derive(Debug)]
pub enum ClusterError {
    /// `initdb`, `postgres` or `pg_ctl` was not found.
    NotInstalled(String),
    Io {
        what: String,
        error: io::Error,
    },
    /// A command failed or the server did not come up. The text says why.
    Failed(String),
}

impl fmt::Display for ClusterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled(why) | Self::Failed(why) => f.write_str(why),
            Self::Io { what, error } => write!(f, "{what}: {error}"),
        }
    }
}

impl std::error::Error for ClusterError {}

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> ClusterError {
    let what = what.into();
    move |error| ClusterError::Io { what, error }
}

/// A running cluster. Dropping it shuts the server down.
pub struct Cluster {
    target: Target,
    running: Option<Running>,
}

struct Running {
    /// The watchdog script, which ends when `postgres` does.
    script: Child,
    /// The write end of the lifeline. Closing it stops `postgres`.
    lifeline: Option<ChildStdin>,
}

struct Binaries {
    postgres: PathBuf,
    initdb: PathBuf,
    pg_ctl: PathBuf,
}

impl Cluster {
    /// Whether `initdb`, `postgres` and `pg_ctl` can be found.
    pub fn installed(bin_dir: Option<&Path>) -> bool {
        Binaries::find(bin_dir).is_ok()
    }

    /// Creates the cluster if it does not exist, stops one that a crashed
    /// server left running, starts it, and waits until it accepts
    /// connections and the `botd` database exists.
    ///
    /// Blocks. The client it connects with cannot run on a thread inside a
    /// Tokio runtime, so an async caller uses `spawn_blocking`.
    pub fn start(spec: &ClusterSpec) -> Result<Self, ClusterError> {
        check_paths(spec)?;
        let bins = Binaries::find(spec.bin_dir.as_deref())?;
        private_dir(&spec.socket_dir)?;
        initialize(&bins, spec)?;
        stop_leftover(&bins, &spec.data_dir)?;

        let log = open_log(&spec.log)?;
        let mut script = Command::new("/bin/sh")
            .arg("-c")
            .arg(WATCHDOG)
            .arg("botd-postgres")
            .arg(spec.throwaway.as_deref().unwrap_or(Path::new("")))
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
            .args(if spec.throwaway.is_some() {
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
        let mut running = Running { script, lifeline };

        // On an error, dropping `running` closes the lifeline and stops what started.
        wait_until_ready(&mut running.script, spec)?;
        Ok(Self {
            target: Target::socket(&spec.socket_dir, ROLE, DATABASE),
            running: Some(running),
        })
    }

    /// The `botd` database on the cluster's socket.
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The same cluster's `postgres` database, which a superuser can use to
    /// create and drop databases.
    pub fn admin_target(&self) -> Target {
        self.target.with_database("postgres")
    }

    /// Asks the server for a fast shutdown, which ends every connection
    /// and flushes what is committed, and waits until it has stopped.
    pub fn stop(mut self) -> Result<(), ClusterError> {
        match self.running.take() {
            Some(running) => running.shut_down(),
            None => Ok(()),
        }
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            let _ = running.shut_down();
        }
    }
}

impl Running {
    fn shut_down(mut self) -> Result<(), ClusterError> {
        drop(self.lifeline.take());
        let deadline = Instant::now() + STOP_TIMEOUT;
        loop {
            match self.script.try_wait() {
                Ok(Some(_)) => return Ok(()),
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

impl Binaries {
    /// `postgres`, `initdb` and `pg_ctl` from one directory, so their
    /// versions agree: `bin_dir` if given, else the first directory of
    /// `PATH` that has a `postgres`. A relative entry of `PATH` is skipped,
    /// so what runs does not depend on the working directory.
    fn find(bin_dir: Option<&Path>) -> Result<Self, ClusterError> {
        let dir = match bin_dir {
            Some(dir) => dir.to_owned(),
            None => std::env::var_os("PATH")
                .into_iter()
                .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
                .find(|dir| dir.is_absolute() && is_executable(&dir.join("postgres")))
                .ok_or_else(|| {
                    ClusterError::NotInstalled(
                        "PostgreSQL is not installed: there is no `postgres` on PATH. Install \
                         PostgreSQL 16 or newer, or set `store.postgres_bin` to the directory \
                         that holds it"
                            .to_owned(),
                    )
                })?,
        };
        let program = |name: &str| {
            let path = dir.join(name);
            if is_executable(&path) {
                Ok(path)
            } else {
                Err(ClusterError::NotInstalled(format!(
                    "{} is not an executable file; `store.postgres_bin` must name the directory \
                     with `postgres`, `initdb` and `pg_ctl`",
                    path.display()
                )))
            }
        };
        Ok(Self {
            postgres: program("postgres")?,
            initdb: program("initdb")?,
            pg_ctl: program("pg_ctl")?,
        })
    }
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The paths must be absolute, and the socket's must fit a socket address
/// and survive being written into a `postgres` option.
fn check_paths(spec: &ClusterSpec) -> Result<(), ClusterError> {
    for dir in [&spec.data_dir, &spec.socket_dir] {
        if !dir.is_absolute() {
            return Err(ClusterError::Failed(format!(
                "{} is not an absolute path",
                dir.display()
            )));
        }
    }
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

/// Creates `dir` readable only by its owner, or narrows an existing one.
fn private_dir(dir: &Path) -> Result<(), ClusterError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io_error(format!("creating {}", dir.display())))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(io_error(format!("restricting {}", dir.display())))
}

/// Runs `initdb` into a directory beside the cluster and renames it into
/// place, so a crash during `initdb` leaves no half-made cluster to refuse
/// or to trust. Does nothing when the cluster exists.
fn initialize(bins: &Binaries, spec: &ClusterSpec) -> Result<(), ClusterError> {
    let data = &spec.data_dir;
    if data.join("PG_VERSION").exists() {
        return Ok(());
    }
    let parent = data.parent().ok_or_else(|| {
        ClusterError::Failed(format!("{} has no parent directory", data.display()))
    })?;
    private_dir(parent)?;
    let staging = data.with_extension("initdb");
    if staging.exists() {
        fs::remove_dir_all(&staging)
            .map_err(io_error(format!("removing {}", staging.display())))?;
    }
    let mut initdb = Command::new(&bins.initdb);
    initdb
        .arg("-D")
        .arg(&staging)
        .args(["-U", ROLE])
        .args(["--auth-local=trust", "--auth-host=reject"])
        // Fixed, so a cluster does not depend on the environment that
        // happened to start botd for the first time.
        .args(["--encoding=UTF8", "--locale=C"]);
    if spec.throwaway.is_some() {
        initdb.arg("--no-sync");
    }
    let output = initdb
        .stdin(Stdio::null())
        .output()
        .map_err(io_error(format!("running {}", bins.initdb.display())))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&staging);
        return Err(ClusterError::Failed(format!(
            "initdb failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    if data.is_dir() {
        // An empty directory is fine; a full one that is no cluster is not
        // ours to replace, and the rename fails.
        let _ = fs::remove_dir(data);
    }
    fs::rename(&staging, data).map_err(io_error(format!(
        "moving the new cluster to {}",
        data.display()
    )))?;
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(io_error(format!("syncing {}", parent.display())))
}

/// Stops a `postgres` that a crashed server left running on the data
/// directory, with a fast shutdown, and waits for it. A `postmaster.pid`
/// that names no running server is left for `postgres` to replace.
fn stop_leftover(bins: &Binaries, data: &Path) -> Result<(), ClusterError> {
    if !data.join("postmaster.pid").exists() {
        return Ok(());
    }
    let running = Command::new(&bins.pg_ctl)
        .arg("-D")
        .arg(data)
        .arg("status")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(io_error(format!("running {}", bins.pg_ctl.display())))?
        .success();
    if !running {
        return Ok(());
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

/// Opens the log for appending, owner-only, after moving a large one aside.
fn open_log(path: &Path) -> Result<File, ClusterError> {
    if let Some(parent) = path.parent() {
        private_dir(parent)?;
    }
    if fs::metadata(path).is_ok_and(|m| m.len() > LOG_LIMIT) {
        let mut old = path.as_os_str().to_owned();
        old.push(".old");
        fs::rename(path, old).map_err(io_error(format!("moving {} aside", path.display())))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(io_error(format!("opening {}", path.display())))
}

/// Polls until the server accepts a connection, then makes sure the `botd`
/// database exists. Fails at once when the script ends first.
fn wait_until_ready(script: &mut Child, spec: &ClusterSpec) -> Result<(), ClusterError> {
    let admin = Target::socket(&spec.socket_dir, ROLE, "postgres");
    let deadline = Instant::now() + START_TIMEOUT;
    let mut pause = Duration::from_millis(20);
    let mut last: String;
    let mut client = loop {
        if let Some(status) = script
            .try_wait()
            .map_err(io_error("waiting for postgres"))?
        {
            return Err(ClusterError::Failed(format!(
                "postgres stopped while starting ({status}). The end of {}:\n{}",
                spec.log.display(),
                log_tail(&spec.log)
            )));
        }
        match admin.connect() {
            Ok(client) => break client,
            Err(e) => last = e.to_string(),
        }
        if Instant::now() >= deadline {
            return Err(ClusterError::Failed(format!(
                "postgres did not accept connections within {} seconds ({last}). The end of \
                 {}:\n{}",
                START_TIMEOUT.as_secs(),
                spec.log.display(),
                log_tail(&spec.log)
            )));
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(250));
    };
    let database_error = |e: postgres::Error| {
        ClusterError::Failed(format!("creating the `{DATABASE}` database: {e}"))
    };
    let exists = client
        .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&DATABASE])
        .map_err(database_error)?
        .is_some();
    if !exists {
        client
            .batch_execute(&format!("CREATE DATABASE {DATABASE}"))
            .map_err(database_error)?;
    }
    Ok(())
}

/// The last few lines of the log, for an error.
fn log_tail(path: &Path) -> String {
    let read = || -> io::Result<String> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL)))?;
        let mut bytes = Vec::new();
        file.take(LOG_TAIL).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    read().unwrap_or_else(|e| format!("(the log cannot be read: {e})"))
}
