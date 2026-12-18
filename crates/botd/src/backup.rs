//! `bot backup` and `bot restore`: the database and its attachments, copied
//! out to a folder and back into an empty database.
//!
//! Both run on the machine that holds the data and need no server. They take
//! the server lock to keep a server from starting under them, and start the
//! managed cluster themselves when no server runs it.

use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_config::{Config, Location, XdgPaths};
use botd_server::DatabaseSpec;
use botd_store::{Attachments, Cluster, ClusterSpec, Copied, Target, Tools};
use clap::Args;

use crate::exit;
use crate::status::bytes;

/// The dump inside a backup folder.
const DUMP: &str = "database.dump";
/// The attachment files inside a backup folder.
const ATTACHMENTS: &str = "attachments";

#[derive(Args)]
pub struct Backup {
    /// The folder to create, which must not exist. Defaults to
    /// `backups/botd-<time>` in the data directory.
    path: Option<PathBuf>,
}

#[derive(Args)]
pub struct Restore {
    /// A folder `bot backup` made.
    path: PathBuf,
}

pub fn backup(args: &Backup, flags: &[String]) -> ExitCode {
    run(flags, |paths, config| make(args, paths, config))
}

pub fn restore(args: &Restore, flags: &[String]) -> ExitCode {
    run(flags, |paths, config| load(args, paths, config))
}

fn run(
    flags: &[String],
    command: impl FnOnce(&XdgPaths, &Config) -> Result<String, String>,
) -> ExitCode {
    let (paths, effective) = match crate::serve::load("bot", flags) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    match command(&paths, &effective.config) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("bot: {why}");
            ExitCode::from(exit::FAILURE)
        }
    }
}

/// A folder under construction, removed unless [`keep`](Self::keep) moves it
/// to its name.
struct Partial(PathBuf);

impl Partial {
    /// Makes the folder, owner-only. It fails if there is one.
    fn create(name: &Path) -> Result<Self, String> {
        let mut partial = name.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&partial)
            .map_err(|e| {
                format!(
                    "cannot create {}: {e}. If a backup was interrupted, remove it",
                    partial.display()
                )
            })?;
        Ok(Self(partial))
    }

    fn keep(self, name: &Path) -> Result<(), String> {
        let moved =
            fs::rename(&self.0, name).map_err(|e| format!("naming {}: {e}", name.display()));
        if moved.is_ok() {
            std::mem::forget(self);
        }
        moved
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The database a command works on, and what keeps it still meanwhile.
struct Open {
    target: Target,
    tools: Tools,
    /// The cluster this command started, which it stops when it is done.
    cluster: Option<Cluster>,
    /// The server lock, held while this command runs a cluster of its own.
    _lock: Option<File>,
}

const SERVER_RUNS: &str =
    "a server, a backup or a restore is running on this data directory. Nothing was changed";

impl Open {
    /// The database to back up. Where a server holds the lock it runs the
    /// managed cluster, and this connects to it. Where none does, this starts
    /// the cluster, with the lock held so none can start meanwhile.
    fn to_back_up(spec: DatabaseSpec, paths: &XdgPaths) -> Result<Self, String> {
        match spec {
            DatabaseSpec::External { target, bin_dir } => Ok(Self {
                tools: Tools::find(bin_dir.as_deref(), None).map_err(|e| e.to_string())?,
                target,
                cluster: None,
                _lock: None,
            }),
            DatabaseSpec::Managed(spec) => {
                let tools = managed_tools(&spec)?;
                if let Some(lock) = lock(paths)? {
                    let cluster = Cluster::start(&spec).map_err(|e| e.to_string())?;
                    Ok(Self {
                        target: cluster.target().clone(),
                        tools,
                        cluster: Some(cluster),
                        _lock: Some(lock),
                    })
                } else {
                    Ok(Self {
                        target: spec.attach().map_err(|e| e.to_string())?,
                        tools,
                        cluster: None,
                        _lock: None,
                    })
                }
            }
        }
    }

    /// The empty database to restore into: for the managed database, a new
    /// cluster, which must not exist yet. Needs the lock either way.
    fn to_restore_into(spec: DatabaseSpec, paths: &XdgPaths) -> Result<Self, String> {
        let lock = lock(paths)?.ok_or(SERVER_RUNS)?;
        match spec {
            DatabaseSpec::External { target, bin_dir } => Ok(Self {
                tools: Tools::find(bin_dir.as_deref(), None).map_err(|e| e.to_string())?,
                target,
                cluster: None,
                _lock: Some(lock),
            }),
            DatabaseSpec::Managed(spec) => {
                if spec.major().map_err(|e| e.to_string())?.is_some() {
                    return Err(format!(
                        "{} already holds a database, and a restore does not replace data. Move \
                         it and {} aside to restore into a new one",
                        spec.data_dir().display(),
                        paths.path(Location::DatabasePassword).display()
                    ));
                }
                let tools = managed_tools(&spec)?;
                let cluster = Cluster::start(&spec).map_err(|e| {
                    forget_new_cluster(paths);
                    e.to_string()
                })?;
                Ok(Self {
                    target: cluster.target().clone(),
                    tools,
                    cluster: Some(cluster),
                    _lock: Some(lock),
                })
            }
        }
    }

    /// Stops the cluster this started, if any.
    fn finish(self) -> Result<(), String> {
        self.cluster
            .map_or(Ok(()), |cluster| cluster.stop().map_err(|e| e.to_string()))
    }
}

/// Removes the cluster a restore made and the password it made it with. The
/// cluster holds nothing yet, and removing it lets the next restore make
/// another, since a restore never goes into a cluster that exists.
fn forget_new_cluster(paths: &XdgPaths) {
    let _ = fs::remove_dir_all(paths.path(Location::Database));
    let _ = fs::remove_file(paths.path(Location::DatabasePassword));
}

/// The programs that match the cluster of `spec`, which need not exist yet.
fn managed_tools(spec: &ClusterSpec) -> Result<Tools, String> {
    Tools::find(spec.bin_dir(), Some(spec.data_dir())).map_err(|e| e.to_string())
}

/// Takes the server lock, or returns `None` when another process holds it.
fn lock(paths: &XdgPaths) -> Result<Option<File>, String> {
    let path = paths.path(Location::ServerLock);
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(parent) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(failed)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(failed(e)),
    }
}

fn make(args: &Backup, paths: &XdgPaths, config: &Config) -> Result<String, String> {
    let spec = DatabaseSpec::new(paths, config).map_err(|e| e.to_string())?;
    if let DatabaseSpec::Managed(cluster) = &spec
        && cluster.major().map_err(|e| e.to_string())?.is_none()
    {
        return Err(format!(
            "there is no database to back up yet: {} holds no cluster. Start botd once first",
            cluster.data_dir().display()
        ));
    }
    let dest = destination(args.path.as_deref(), paths)?;
    if dest.symlink_metadata().is_ok() {
        return Err(format!(
            "{} already exists, and a backup never replaces anything",
            dest.display()
        ));
    }
    let partial = Partial::create(&dest)?;
    let open = Open::to_back_up(spec, paths)?;
    let dump = partial.0.join(DUMP);
    let copied = open
        .tools
        .dump(&open.target, &dump)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            // The dump is whole before the files are read, so every file it
            // links is there to copy.
            Attachments::open(partial.0.join(ATTACHMENTS))
                .and_then(|folder| folder.import_from(&paths.path(Location::Attachments)))
                .map_err(|e| format!("copying the attachments: {e}"))
        });
    let stopped = open.finish();
    let copied = copied?;
    stopped?;
    // pg_dump makes the file as the umask says. The folder is owner-only,
    // and the file is too, for the day it is copied out of it.
    fs::set_permissions(&dump, fs::Permissions::from_mode(0o600))
        .and_then(|()| File::open(&dump)?.sync_all())
        .map_err(|e| format!("finishing {}: {e}", dump.display()))?;
    let size = fs::metadata(&dump).map_or(0, |m| m.len());
    partial.keep(&dest)?;
    Ok(format!(
        "backup written to {}\n  database     {}\n  attachments  {}",
        dest.display(),
        bytes(size),
        files(copied)
    ))
}

/// The folder a backup goes to, as an absolute path whose parent exists.
fn destination(given: Option<&Path>, paths: &XdgPaths) -> Result<PathBuf, String> {
    let dest = if let Some(path) = given {
        std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        let folder = paths.path(Location::Backups);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
        folder.join(format!("botd-{}", stamp()))
    };
    match dest.parent() {
        Some(parent) if parent.is_dir() => Ok(dest),
        _ => Err(format!(
            "the folder above {} does not exist",
            dest.display()
        )),
    }
}

/// `38 files, 6.0 MiB`.
fn files(copied: Copied) -> String {
    let noun = if copied.files == 1 { "file" } else { "files" };
    format!("{} {noun}, {}", copied.files, bytes(copied.bytes))
}

/// Now in UTC, as `20261218-130501`.
fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or_default());
    crate::time::utc(now)
        .replace(['-', ':'], "")
        .replace(' ', "-")
}

fn load(args: &Restore, paths: &XdgPaths, config: &Config) -> Result<String, String> {
    let dump = args.path.join(DUMP);
    if !dump.is_file() {
        return Err(format!(
            "{} is not a backup: it has no {DUMP}",
            args.path.display()
        ));
    }
    let spec = DatabaseSpec::new(paths, config).map_err(|e| e.to_string())?;
    let open = Open::to_restore_into(spec, paths)?;
    let created = open.cluster.is_some();
    // Nothing is changed in a database that cannot be restored into. The
    // files come before the dump: they are immutable, so a retry puts the
    // same ones, and a database that fails to restore is no worse for them.
    let loaded = botd_store::ensure_empty(&open.target)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            Attachments::open(paths.path(Location::Attachments))
                .and_then(|folder| folder.import_from(&args.path.join(ATTACHMENTS)))
                .map_err(|e| format!("copying the attachments: {e}"))
        })
        .and_then(|copied| {
            open.tools
                .restore(&open.target, &dump)
                .map(|()| copied)
                .map_err(|e| e.to_string())
        });
    let stopped = open.finish();
    if loaded.is_err() && created {
        forget_new_cluster(paths);
    }
    let copied = loaded?;
    stopped?;
    Ok(format!(
        "restored {}\n  attachments  {}\nStart botd to use it.",
        args.path.display(),
        files(copied)
    ))
}
