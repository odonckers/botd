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
//! The cluster is made with `--auth-local=scram-sha-256 --auth-host=reject`
//! and one role, a superuser named `botd`, whose password `initdb` takes from a
//! file botd wrote first: 64 random hex digits, mode `0600`, beside the
//! cluster and outside it. The socket is in a directory only its owner can
//! enter, but every process of that user can, including the agents botd runs.
//! With trust login each of them would be a superuser by connecting; with a
//! password it takes reading the file as well. That keeps out a process that
//! only finds the socket, and a tool that tries it. It does not keep out an
//! agent running with the user's full rights, which can read the file too.
//! Roles with less than superuser rights are for later.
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
//! [`Cluster::stop`] waits for the server to end and says if it did not.
//! Dropping a [`Cluster`] only starts the shutdown and returns, so it never
//! holds up the thread that drops it: an async caller stops it on a blocking
//! thread, and drop is a last resort.
//!
//! # A server that was left running
//!
//! A `postgres` that outlives its script, because someone killed the script,
//! is stopped by the next [`Cluster::start`] with `pg_ctl stop` before it
//! starts a fresh one. Reusing it is not an option: botd would not be its
//! parent and could not stop it. `postmaster.pid` names a process, but after
//! a reboot or a long time that number can belong to any process at all, so
//! `pg_ctl` is only asked to stop a process whose command line, which `ps`
//! reports, is a `postgres` run on this data directory. Any other process
//! is left alone and the file is removed as stale.
//!
//! # Which PostgreSQL
//!
//! `store.postgres_bin` names the directory with `postgres`, `initdb` and
//! `pg_ctl`. When it is empty the first directory with all three whose
//! `postgres` is version 16 or newer is used, looking on `PATH`, then where
//! `pg_config --bindir` points, then in Debian's `/usr/lib/postgresql/*/bin`
//! and Homebrew's `postgresql@*/bin`, the newest version first. A cluster
//! belongs to the major version that made it: a different one is refused with
//! the two versions named, because `postgres` cannot open it.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use crate::target::Target;

/// The role and the database the cluster is made with.
const ROLE: &str = "botd";
const DATABASE: &str = "botd";

/// The oldest major version of PostgreSQL botd runs.
const MIN_MAJOR: u32 = 16;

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

/// Where the cluster lives and which `postgres` runs it. Made by one of the
/// constructors, which are the only ways to ask for a cluster that skips
/// `fsync` or whose directory is deleted when it stops.
#[derive(Clone, Debug)]
pub struct ClusterSpec {
    data_dir: PathBuf,
    socket_dir: PathBuf,
    log: PathBuf,
    bin_dir: Option<PathBuf>,
    /// Where the password is kept, for a cluster that logs in with one.
    password_file: Option<PathBuf>,
    /// No `fsync` anywhere, so a crash can corrupt it, and the watchdog
    /// deletes this directory once `postgres` has stopped. It holds the
    /// whole cluster.
    throwaway_root: Option<PathBuf>,
}

impl ClusterSpec {
    /// A cluster that keeps its data, as botd runs it.
    ///
    /// `data_dir` is the cluster's directory, made by `initdb` on the first
    /// start. `password_file` holds the password botd logs in with: made
    /// with the cluster, readable by its owner only, and kept outside
    /// `data_dir`. `socket_dir` holds the Unix socket and is made owner-only
    /// if it is missing. `log` is where `postgres` writes, appended to and
    /// moved aside at the start when it is large.
    #[must_use]
    pub const fn durable(
        data_dir: PathBuf,
        password_file: PathBuf,
        socket_dir: PathBuf,
        log: PathBuf,
    ) -> Self {
        Self {
            data_dir,
            socket_dir,
            log,
            bin_dir: None,
            password_file: Some(password_file),
            throwaway_root: None,
        }
    }

    /// The directory with `initdb`, `postgres` and `pg_ctl`. `None` looks
    /// for a PostgreSQL as the module docs say.
    #[must_use]
    pub fn with_bin_dir(mut self, bin_dir: Option<PathBuf>) -> Self {
        self.bin_dir = bin_dir;
        self
    }

    /// A cluster that keeps its data, as [`durable`](Self::durable) does,
    /// laid out inside `root`, for tests of the cluster itself. Nothing
    /// removes `root`.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn in_dir(root: &Path) -> Self {
        Self::durable(
            root.join("data"),
            root.join("password"),
            root.join("s"),
            root.join("postgres.log"),
        )
    }

    /// A cluster for tests, laid out inside `root` and deleted with it. It
    /// skips every promise of durability, logs in without a password, and
    /// the watchdog removes `root` once `postgres` has stopped, however it
    /// stopped. `root` is a directory the caller made for this and nothing
    /// else.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn throwaway(root: &Path) -> Self {
        let mut spec = Self::in_dir(root);
        spec.password_file = None;
        spec.throwaway_root = Some(root.to_owned());
        spec
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The directory `with_bin_dir` named, if one was.
    pub fn bin_dir(&self) -> Option<&Path> {
        self.bin_dir.as_deref()
    }

    /// The socket a running cluster listens on.
    pub fn socket(&self) -> PathBuf {
        self.socket_dir.join(SOCKET_FILE)
    }

    /// The major version of the cluster in the data directory, or `None`
    /// while `initdb` has not made one.
    pub fn major(&self) -> Result<Option<u32>, ClusterError> {
        cluster_major(&self.data_dir)
    }

    /// The `botd` database of the cluster, as [`Cluster::target`] names it,
    /// for a cluster this process did not start, such as the server's.
    /// Nothing is started or connected: the password is read from its file,
    /// and a connection that fails says whether anything is running.
    pub fn attach(&self) -> Result<Target, ClusterError> {
        let password = read_password(self)?;
        Ok(Target::socket(
            &self.socket_dir,
            ROLE,
            DATABASE,
            password.as_deref(),
        ))
    }

    /// Claims the paths for a cluster that does not exist yet, such as the
    /// one a restore makes, or says what is in the way: a data directory that
    /// holds anything, whether it is a cluster or not, or a password file.
    /// Nothing is changed. The caller, which holds the server lock, starts
    /// the cluster and keeps what it made, or takes it back with
    /// [`NewCluster::remove`].
    pub fn claim_new(&self) -> Result<NewCluster<'_>, ClusterError> {
        let in_the_way = |path: &Path, what: &str| {
            ClusterError::Failed(format!(
                "{} {what}, and a new cluster never replaces anything. Move it aside to make a \
                 new one",
                path.display()
            ))
        };
        match fs::read_dir(&self.data_dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return Err(in_the_way(&self.data_dir, "is not empty"));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(io_error(format!("looking in {}", self.data_dir.display()))(
                    e,
                ));
            }
        }
        if let Some(file) = &self.password_file
            && file.symlink_metadata().is_ok()
        {
            return Err(in_the_way(file, "exists"));
        }
        Ok(NewCluster(self))
    }

    pub fn socket_dir(&self) -> &Path {
        &self.socket_dir
    }

    pub fn log(&self) -> &Path {
        &self.log
    }
}

/// A claim on the paths of a cluster that does not exist yet, from
/// [`ClusterSpec::claim_new`].
#[derive(Debug)]
pub struct NewCluster<'a>(&'a ClusterSpec);

impl NewCluster<'_> {
    /// Removes what making the cluster left: the data directory, the
    /// directory `initdb` works in beside it, and the password file. The
    /// claim found none of them, so all of it is from this run.
    pub fn remove(self) {
        let spec = self.0;
        let _ = fs::remove_dir_all(&spec.data_dir);
        let _ = fs::remove_dir_all(staging_dir(&spec.data_dir));
        if let Some(file) = &spec.password_file {
            let _ = fs::remove_file(file);
        }
    }
}

/// Why a cluster did not start or stop.
#[derive(Debug)]
pub enum ClusterError {
    /// No PostgreSQL of version 16 or newer, with `initdb`, `postgres` and
    /// `pg_ctl`, was found where the text says it looked.
    NotInstalled(String),
    /// botd runs as root, which `initdb` and `postgres` refuse.
    Root,
    /// The cluster was made by another major version of PostgreSQL than the
    /// one that would run it. `postgres` cannot open it; `pg_upgrade` can
    /// convert it.
    WrongVersion {
        data_dir: PathBuf,
        cluster: u32,
        binaries: u32,
        bin_dir: PathBuf,
    },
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
            Self::Root => f.write_str("initdb and postgres refuse to run as root"),
            Self::WrongVersion {
                data_dir,
                cluster,
                binaries,
                bin_dir,
            } => write!(
                f,
                "the cluster in {} was made by PostgreSQL {cluster}, and the PostgreSQL in {} \
                 is version {binaries}, which cannot open it. Run PostgreSQL {cluster}'s \
                 binaries, or convert the cluster with pg_upgrade",
                data_dir.display(),
                bin_dir.display()
            ),
            Self::Io { what, error } => write!(f, "{what}: {error}"),
        }
    }
}

impl std::error::Error for ClusterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            _ => None,
        }
    }
}

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> ClusterError {
    let what = what.into();
    move |error| ClusterError::Io { what, error }
}

/// A running cluster. [`stop`](Self::stop) shuts the server down and waits;
/// dropping it starts the shutdown and returns.
pub struct Cluster {
    target: Target,
    running: Running,
}

struct Running {
    /// The watchdog script, which ends when `postgres` does.
    script: Option<Child>,
    /// The write end of the lifeline. Closing it stops `postgres`.
    lifeline: Option<ChildStdin>,
}

/// The programs of one PostgreSQL installation, and its version.
struct Binaries {
    dir: PathBuf,
    postgres: PathBuf,
    initdb: PathBuf,
    pg_ctl: PathBuf,
    major: u32,
}

impl Cluster {
    /// The directory of the PostgreSQL that [`start`](Self::start) runs when
    /// the spec names none, if there is one.
    #[cfg(feature = "testing")]
    pub(crate) fn found_bin_dir() -> Option<PathBuf> {
        Binaries::find(None, None).ok().map(|bins| bins.dir)
    }

    /// Creates the cluster if it does not exist, stops one that a crashed
    /// server left running, starts it, and waits until it accepts
    /// connections and the `botd` database exists.
    ///
    /// Blocks: see [`Target::connect`].
    pub fn start(spec: &ClusterSpec) -> Result<Self, ClusterError> {
        if rustix::process::getuid().is_root() {
            return Err(ClusterError::Root);
        }
        check_paths(spec)?;
        let bins = Binaries::find(spec.bin_dir.as_deref(), Some(&spec.data_dir))?;
        private_dir(&spec.socket_dir)?;
        initialize(&bins, spec)?;
        stop_leftover(&bins, &spec.data_dir)?;
        let password = read_password(spec)?;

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
            // On macOS, a postgres with no locale in its environment, as
            // under launchd, looks one up through a library that starts a
            // thread, and then refuses to start. The cluster is C anyway.
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            // Its own process group: a Ctrl-C aimed at botd must not stop the
            // database before botd has stopped using it.
            .process_group(0)
            .spawn()
            .map_err(io_error("starting postgres"))?;
        let lifeline = script.stdin.take();
        let target = Target::socket(&spec.socket_dir, ROLE, DATABASE, password.as_deref());
        // On an error, dropping `running` closes the lifeline and stops what started.
        let mut running = Running {
            script: Some(script),
            lifeline,
        };
        wait_until_ready(&mut running, &target, spec)?;
        Ok(Self { target, running })
    }

    /// The `botd` database on the cluster's socket, logged in as the cluster's role.
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The same cluster's `postgres` database, which a superuser can use to
    /// create and drop databases.
    pub fn admin_target(&self) -> Target {
        self.target.with_database("postgres")
    }

    /// Asks the server for a fast shutdown, which ends every connection
    /// and flushes what is committed, and waits until it has stopped. Blocks
    /// for as long as that takes, up to a minute, so an async caller runs it
    /// on a blocking thread.
    pub fn stop(mut self) -> Result<(), ClusterError> {
        self.running.shut_down()
    }
}

impl Running {
    /// Closes the lifeline, which makes the watchdog ask `postgres` to
    /// shut down.
    fn signal(&mut self) {
        drop(self.lifeline.take());
    }

    fn shut_down(&mut self) -> Result<(), ClusterError> {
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

/// The directory [`Cluster::start`] would run the cluster in `data_dir` from,
/// for programs beside `postgres` that must match its version, such as
/// `pg_dump`. `data_dir` may not hold a cluster yet.
pub(crate) fn cluster_bin_dir(
    bin_dir: Option<&Path>,
    data_dir: &Path,
) -> Result<PathBuf, ClusterError> {
    Binaries::find(bin_dir, Some(data_dir)).map(|bins| bins.dir)
}

impl Binaries {
    /// `postgres`, `initdb` and `pg_ctl` from one directory, so their
    /// versions agree: `bin_dir` if given, else the first directory the
    /// module docs list that has all three and a `postgres` of version 16 or
    /// newer. When `data_dir` already holds a cluster, the first such
    /// directory whose `postgres` is the cluster's major version wins, so a
    /// newer PostgreSQL beside the one that made the cluster does not hide it.
    fn find(bin_dir: Option<&Path>, data_dir: Option<&Path>) -> Result<Self, ClusterError> {
        if let Some(dir) = bin_dir {
            let bins = Self::in_dir(dir).ok_or_else(|| {
                ClusterError::NotInstalled(format!(
                    "{} does not hold executable `postgres`, `initdb` and `pg_ctl` programs",
                    dir.display()
                ))
            })?;
            return if bins.major >= MIN_MAJOR {
                Ok(bins)
            } else {
                Err(ClusterError::NotInstalled(too_old(&bins)))
            };
        }
        let cluster = data_dir.and_then(|data| cluster_major(data).ok().flatten());
        Self::find_among(search_dirs(), cluster)
    }

    fn find_among(dirs: Vec<PathBuf>, cluster: Option<u32>) -> Result<Self, ClusterError> {
        let mut enough = Vec::new();
        let mut oldest_enough_not = None;
        for dir in dirs {
            let Some(bins) = Self::in_dir(&dir) else {
                continue;
            };
            if bins.major >= MIN_MAJOR {
                enough.push(bins);
            } else {
                oldest_enough_not.get_or_insert(bins);
            }
        }
        // Where none matches the cluster, the newest is kept, so that the
        // version check names both versions.
        let chosen = cluster
            .and_then(|major| enough.iter().position(|bins| bins.major == major))
            .unwrap_or(0);
        if chosen < enough.len() {
            return Ok(enough.swap_remove(chosen));
        }
        let mut why = format!(
            "PostgreSQL {MIN_MAJOR} or newer was not found. botd looked on PATH, where \
             `pg_config --bindir` points, in /usr/lib/postgresql/*/bin and in Homebrew's \
             postgresql@*/bin"
        );
        if let Some(bins) = oldest_enough_not {
            why = format!("{why}. {}", too_old(&bins));
        }
        Err(ClusterError::NotInstalled(why))
    }

    fn in_dir(dir: &Path) -> Option<Self> {
        let program = |name: &str| Some(dir.join(name)).filter(|path| is_executable(path));
        let postgres = program("postgres")?;
        let major = major_version(&postgres)?;
        Some(Self {
            dir: dir.to_owned(),
            initdb: program("initdb")?,
            pg_ctl: program("pg_ctl")?,
            postgres,
            major,
        })
    }
}

fn too_old(bins: &Binaries) -> String {
    format!(
        "the PostgreSQL in {} is version {}, and botd needs {MIN_MAJOR} or newer",
        bins.dir.display(),
        bins.major
    )
}

/// The directories that may hold a PostgreSQL, in the order they are tried.
pub(crate) fn search_dirs() -> Vec<PathBuf> {
    let path: Vec<PathBuf> = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        // A relative entry of `PATH` is skipped, so what runs does not depend
        // on the working directory.
        .filter(|dir| dir.is_absolute())
        .collect();
    let pg_config = path
        .iter()
        .map(|dir| dir.join("pg_config"))
        .find(|program| is_executable(program))
        .and_then(|program| {
            let output = Command::new(program)
                .arg("--bindir")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let dir = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
            (output.status.success() && dir.is_absolute()).then_some(dir)
        });
    let mut dirs = path;
    dirs.extend(pg_config);
    dirs.extend(versioned_dirs(Path::new("/usr/lib/postgresql"), "", "bin"));
    // Homebrew's prefix: where the user's `brew` says, then the defaults
    // on Apple silicon, on Intel Macs and on Linux.
    let homebrew = std::env::var_os("HOMEBREW_PREFIX")
        .map(|prefix| PathBuf::from(prefix).join("opt"))
        .filter(|opt| opt.is_absolute());
    let defaults = [
        "/opt/homebrew/opt",
        "/usr/local/opt",
        "/home/linuxbrew/.linuxbrew/opt",
    ]
    .map(PathBuf::from);
    for brew in homebrew.into_iter().chain(defaults) {
        dirs.extend(versioned_dirs(&brew, "postgresql@", "bin"));
        dirs.push(brew.join("postgresql").join("bin"));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    dirs
}

/// `<parent>/<prefix><version>/<child>` for every version directory in
/// `parent`, the newest version first.
fn versioned_dirs(parent: &Path, prefix: &str, child: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut versions: Vec<(u32, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name.to_str()?.strip_prefix(prefix)?.parse().ok()?;
            Some((version, entry.path().join(child)))
        })
        .collect();
    versions.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    versions.into_iter().map(|(_, dir)| dir).collect()
}

/// The major version of a `postgres` program, from `postgres --version`.
fn major_version(postgres: &Path) -> Option<u32> {
    let output = Command::new(postgres)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| parse_major(&String::from_utf8_lossy(&output.stdout)))?
}

/// The major version in `postgres (PostgreSQL) 16.4 (Debian 16.4-1)`, which
/// is also what a release candidate or a development build, `17beta1` or
/// `18devel`, starts with.
pub(crate) fn parse_major(version: &str) -> Option<u32> {
    let number = version.split_once("(PostgreSQL) ")?.1;
    let digits = number.len()
        - number
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    number[..digits].parse().ok()
}

pub(crate) fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The paths must be absolute, and the socket's must fit a socket address
/// and survive being written into a `postgres` option.
fn check_paths(spec: &ClusterSpec) -> Result<(), ClusterError> {
    for dir in [&spec.data_dir, &spec.socket_dir]
        .into_iter()
        .chain(&spec.password_file)
        .chain(&spec.throwaway_root)
    {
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

/// Makes the cluster if it does not exist, or checks that the PostgreSQL
/// about to run it is the version that made it.
///
/// The cluster is made by `initdb` in a directory beside it, which is then
/// renamed into place, so a crash during `initdb` leaves no half-made cluster
/// to refuse or to trust. The password is written first: a crash after that
/// leaves a password for no cluster, which the next start replaces.
fn initialize(bins: &Binaries, spec: &ClusterSpec) -> Result<(), ClusterError> {
    let data = &spec.data_dir;
    if data.join("PG_VERSION").exists() {
        return check_version(bins, data);
    }
    let parent = data.parent().ok_or_else(|| {
        ClusterError::Failed(format!("{} has no parent directory", data.display()))
    })?;
    private_dir(parent)?;
    let staging = staging_dir(data);
    if staging.exists() {
        fs::remove_dir_all(&staging)
            .map_err(io_error(format!("removing {}", staging.display())))?;
    }
    let mut initdb = Command::new(&bins.initdb);
    initdb
        .arg("-D")
        .arg(&staging)
        .args(["-U", ROLE])
        // Fixed, so a cluster does not depend on the environment that
        // happened to start botd for the first time.
        .args(["--encoding=UTF8", "--locale=C"]);
    match (&spec.password_file, &spec.throwaway_root) {
        (Some(file), _) => {
            write_password(file)?;
            initdb
                .args(["--auth-local=scram-sha-256", "--auth-host=reject"])
                .arg(format!("--pwfile={}", file.display()));
        }
        (None, _) => {
            initdb.args(["--auth-local=trust", "--auth-host=reject"]);
        }
    }
    if spec.throwaway_root.is_some() {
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

/// The directory `initdb` makes the cluster in, beside `data`, before it is
/// moved into place.
fn staging_dir(data: &Path) -> PathBuf {
    data.with_extension("initdb")
}

/// The major version of the cluster in `data`, or `None` when it holds no
/// cluster yet.
fn cluster_major(data: &Path) -> Result<Option<u32>, ClusterError> {
    let file = data.join("PG_VERSION");
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(format!("reading {}", file.display()))(e)),
    };
    text.trim()
        .split('.')
        .next()
        .and_then(|n| n.parse().ok())
        .map(Some)
        .ok_or_else(|| {
            ClusterError::Failed(format!(
                "{} does not hold a PostgreSQL version",
                file.display()
            ))
        })
}

/// Refuses a cluster that the PostgreSQL in `bins` did not make.
fn check_version(bins: &Binaries, data: &Path) -> Result<(), ClusterError> {
    match cluster_major(data)? {
        Some(cluster) if cluster != bins.major => Err(ClusterError::WrongVersion {
            data_dir: data.to_owned(),
            cluster,
            binaries: bins.major,
            bin_dir: bins.dir.clone(),
        }),
        _ => Ok(()),
    }
}

/// Writes a new random password to `path`, readable by its owner only, and
/// flushes it, because a cluster made with it is lost without it.
fn write_password(path: &Path) -> Result<(), ClusterError> {
    let password = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let parent = path.parent().ok_or_else(|| {
        ClusterError::Failed(format!("{} has no parent directory", path.display()))
    })?;
    private_dir(parent)?;
    let what = format!("writing {}", path.display());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(io_error(&what))?;
    // `mode` applies only to a file that is new.
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .and_then(|()| writeln!(file, "{password}"))
        .and_then(|()| file.sync_all())
        .map_err(io_error(what))
}

/// The password botd logs in with, for a cluster that has one.
fn read_password(spec: &ClusterSpec) -> Result<Option<String>, ClusterError> {
    let Some(file) = &spec.password_file else {
        return Ok(None);
    };
    let text = fs::read_to_string(file).map_err(io_error(format!(
        "reading {}, without which botd cannot log in to the cluster in {}",
        file.display(),
        spec.data_dir.display()
    )))?;
    match text.trim() {
        "" => Err(ClusterError::Failed(format!("{} is empty", file.display()))),
        password => Ok(Some(password.to_owned())),
    }
}

/// Stops a `postgres` that a crashed server left running on the data
/// directory, with a fast shutdown, and waits for it. A `postmaster.pid`
/// that does not name such a server is removed.
///
/// The number in the file is the last server's. After a reboot, or just long
/// enough, it names whatever process has it now, and `pg_ctl` would send that
/// process an interrupt. So the process is asked what it is first.
fn stop_leftover(bins: &Binaries, data: &Path) -> Result<(), ClusterError> {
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
fn wait_until_ready(
    running: &mut Running,
    target: &Target,
    spec: &ClusterSpec,
) -> Result<(), ClusterError> {
    let admin = target.with_database("postgres");
    let deadline = Instant::now() + START_TIMEOUT;
    let mut pause = Duration::from_millis(20);
    let mut last: String;
    let mut client = loop {
        if let Some(status) = running
            .script
            .as_mut()
            .map(Child::try_wait)
            .transpose()
            .map_err(io_error("waiting for postgres"))?
            .flatten()
        {
            return Err(ClusterError::Failed(format!(
                "postgres stopped while starting ({status}). The end of {}:\n{}",
                spec.log.display(),
                log_tail(&spec.log)
            )));
        }
        match admin.connect() {
            Ok(client) => break client,
            // A server that is up and refuses the login will refuse it again:
            // waiting does not make the password right.
            Err(e) if is_login_refusal(&e) => {
                return Err(ClusterError::Failed(format!(
                    "postgres refused botd's login: {}. The password in {} is not the \
                     cluster's",
                    e.as_db_error()
                        .map_or_else(|| e.to_string(), |db| db.message().to_owned()),
                    spec.password_file.as_deref().map_or_else(
                        || "its password file".to_owned(),
                        |f| f.display().to_string()
                    ),
                )));
            }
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

/// Whether the server answered a login with an error of SQLSTATE class 28,
/// invalid authorization: the wrong password or no right to log in.
fn is_login_refusal(error: &postgres::Error) -> bool {
    error
        .code()
        .is_some_and(|state| state.code().starts_with("28"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_major_version_is_what_postgres_prints_first() {
        for (text, major) in [
            (
                "postgres (PostgreSQL) 16.4 (Debian 16.4-1.pgdg120+1)",
                Some(16),
            ),
            ("postgres (PostgreSQL) 17beta1\n", Some(17)),
            ("postgres (PostgreSQL) 18devel", Some(18)),
            ("postgres (PostgreSQL) 9.6.24", Some(9)),
            ("postgres (PostgreSQL) ", None),
            ("something else 16", None),
        ] {
            assert_eq!(parse_major(text), major, "{text}");
        }
    }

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

    /// Writes a program `sh` can run. `sh` writes it, not this process: a
    /// file this process has open for writing is open as well in every child
    /// another test thread forks meanwhile, and running it then fails with
    /// "Text file busy".
    fn write_program(path: &Path, text: &str) {
        let mut sh = Command::new("sh")
            .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = sh.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        drop(stdin);
        assert!(sh.wait().unwrap().success(), "sh wrote {}", path.display());
    }

    /// A directory with `postgres`, `initdb` and `pg_ctl` programs, of which
    /// only `postgres` does anything: it prints `major` as its version.
    fn fake_installation(root: &Path, major: u32) -> PathBuf {
        let dir = root.join(major.to_string());
        fs::create_dir_all(&dir).unwrap();
        for name in ["postgres", "initdb", "pg_ctl"] {
            write_program(
                &dir.join(name),
                &format!("#!/bin/sh\necho 'postgres (PostgreSQL) {major}.1'\n"),
            );
        }
        dir
    }

    #[test]
    fn an_existing_cluster_gets_the_installation_of_its_own_version() {
        let root = tempfile::tempdir().unwrap();
        let sixteen = fake_installation(root.path(), 16);
        let seventeen = fake_installation(root.path(), 17);
        let dirs = vec![seventeen.clone(), sixteen.clone()];
        let found = |cluster| Binaries::find_among(dirs.clone(), cluster).unwrap().dir;
        assert_eq!(found(Some(16)), sixteen);
        assert_eq!(found(Some(17)), seventeen);
        // A new cluster takes the first, and one that no installation can open
        // still gets one, so that the version check names both versions.
        assert_eq!(found(None), seventeen);
        assert_eq!(found(Some(15)), seventeen);
    }

    #[test]
    fn the_cluster_version_is_read_from_pg_version() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(cluster_major(data.path()).unwrap(), None);
        fs::write(data.path().join("PG_VERSION"), "16\n").unwrap();
        assert_eq!(cluster_major(data.path()).unwrap(), Some(16));
        fs::write(data.path().join("PG_VERSION"), "nonsense").unwrap();
        assert!(cluster_major(data.path()).is_err());
    }

    #[test]
    fn versioned_directories_come_newest_first() {
        let root = std::env::temp_dir().join(format!("botd-v-{}", uuid::Uuid::new_v4().simple()));
        for name in [
            "9.6",
            "14",
            "16",
            "17",
            "postgresql@15",
            "postgresql@17",
            "notes",
        ] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let found = |prefix| versioned_dirs(&root, prefix, "bin");
        assert_eq!(
            found(""),
            [
                root.join("17/bin"),
                root.join("16/bin"),
                root.join("14/bin")
            ]
        );
        assert_eq!(
            found("postgresql@"),
            [
                root.join("postgresql@17/bin"),
                root.join("postgresql@15/bin")
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }
}
