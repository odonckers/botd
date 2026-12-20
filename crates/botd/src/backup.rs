//! `botd backup` and `botd restore`: the database and its attachments, copied
//! out to a folder and back into an empty database.
//!
//! Both run on the machine that holds the data and need no server. They take
//! the server lock to keep a server from starting under them, and start the
//! managed cluster themselves when no server runs it.

use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_config::value::MemoryServer;
use botd_config::{Config, Location, XdgPaths};
use botd_server::{DatabaseSpec, try_server_lock};
use botd_store::{
    Attachments, Cluster, ClusterSpec, Copied, Find, Target, Tools, ensure_empty, ensure_store,
};
use clap::Args;

use crate::exit;
use crate::size::bytes;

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
    /// A folder `botd backup` made.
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
    let (paths, effective) = match crate::serve::load("botd", flags) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    match command(&paths, &effective.config) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("botd: {why}");
            ExitCode::from(exit::FAILURE)
        }
    }
}

/// A folder under construction, removed unless [`keep`](Self::keep) moves it
/// to its name.
struct Partial(PathBuf);

impl Partial {
    /// Makes the folder, owner-only. It fails if there is one. `name` is
    /// normalised, with no trailing slash, so the folder is beside it.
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

    /// Moves the folder to `name` and makes the move durable.
    fn keep(self, name: &Path) -> Result<(), String> {
        let moved = fs::rename(&self.0, name)
            .map_err(|e| format!("naming {}: {e}", name.display()))
            .and_then(|()| {
                let parent = name.parent().unwrap_or(Path::new("."));
                File::open(parent)
                    .and_then(|dir| dir.sync_all())
                    .map_err(|e| format!("syncing {}: {e}", parent.display()))
            });
        std::mem::forget(self);
        moved
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SERVER_RUNS: &str =
    "a server, a backup or a restore is running on this data directory. Nothing was changed";

/// Takes the server lock, or says another process holds it.
fn lock(paths: &XdgPaths) -> Result<Option<File>, String> {
    try_server_lock(paths).map_err(|e| e.to_string())
}

/// Whether a botd server answers on its socket, which a lock held by a
/// backup or a restore does not.
fn server_answers(paths: &XdgPaths) -> bool {
    UnixStream::connect(paths.path(Location::Socket)).is_ok()
}

/// A backup folder that is complete but not yet named.
struct Written {
    partial: Partial,
    dump_bytes: u64,
    copied: Copied,
}

fn make(args: &Backup, paths: &XdgPaths, config: &Config) -> Result<String, String> {
    let spec = DatabaseSpec::new(paths, config).map_err(|e| e.to_string())?;
    let dest = destination(args.path.as_deref(), paths)?;
    if dest.symlink_metadata().is_ok() {
        return Err(format!(
            "{} already exists, and a backup never replaces anything",
            dest.display()
        ));
    }
    let written = match &spec {
        DatabaseSpec::External { target, .. } => {
            let bin_dir = spec.bin_dir().map_err(|e| e.to_string())?;
            let tools = Tools::find(Find::ForServer {
                bin_dir: bin_dir.as_deref(),
                server: target,
            })
            .map_err(|e| e.to_string())?;
            write(&tools, target, &dest, paths)?
        }
        DatabaseSpec::Managed(cluster) => {
            let tools = Tools::find(Find::ForCluster(cluster)).map_err(|e| e.to_string())?;
            write_managed(&tools, cluster, &dest, paths)?
        }
    };
    let (dump_bytes, copied) = (written.dump_bytes, written.copied.clone());
    written.partial.keep(&dest)?;
    Ok(format!(
        "backup written to {}\n  database     {}\n  attachments  {}\n  memory       {}",
        dest.display(),
        bytes(dump_bytes),
        files(&copied),
        memory_note(&config.memory.server)
    ))
}

/// What a backup says of memories: botd does not copy them, because it
/// does not know where a memory server keeps them.
fn memory_note(server: &MemoryServer) -> &'static str {
    match server {
        MemoryServer::BotdMem => {
            "not included; botd-mem keeps them. Back them up with `botd-mem backup <folder>`"
        }
        MemoryServer::Off => "memory is off, so there is nothing to back up",
        MemoryServer::Socket(_) | MemoryServer::Url(_) => {
            "not included; your own memory server keeps them. Back them up with that server"
        }
    }
}

/// Dumps the managed database. Where a server holds the lock it runs the
/// cluster, and this connects to it. Where none does, this starts the
/// cluster, with the lock held so none can start meanwhile, and stops it.
fn write_managed(
    tools: &Tools,
    cluster: &ClusterSpec,
    dest: &Path,
    paths: &XdgPaths,
) -> Result<Written, String> {
    let Some(_lock) = lock(paths)? else {
        // A lock held is a server, a backup or a restore. Only a server
        // runs the cluster for good, and it answers on its socket.
        if !server_answers(paths) {
            return Err(SERVER_RUNS.to_owned());
        }
        let target = cluster.attach().map_err(|e| e.to_string())?;
        return write(tools, &target, dest, paths);
    };
    if cluster.major().map_err(|e| e.to_string())?.is_none() {
        return Err(format!(
            "there is no database to back up yet: {} holds no cluster. Start botd once first",
            cluster.data_dir().display()
        ));
    }
    let running = Cluster::start(cluster).map_err(|e| e.to_string())?;
    let written = write(tools, running.target(), dest, paths);
    let stopped = running.stop().map_err(|e| e.to_string());
    let written = written?;
    stopped?;
    Ok(written)
}

/// Dumps the database `target` names, then copies the attachments, into a
/// folder beside `dest`.
fn write(tools: &Tools, target: &Target, dest: &Path, paths: &XdgPaths) -> Result<Written, String> {
    ensure_store(target).map_err(|e| e.to_string())?;
    let partial = Partial::create(dest)?;
    let dump = partial.0.join(DUMP);
    tools.dump(target, &dump).map_err(|e| e.to_string())?;
    // The dump is whole before the files are read, so every file it links
    // is there to copy.
    let copied = Attachments::open(partial.0.join(ATTACHMENTS))
        .and_then(|folder| folder.import_from(&paths.path(Location::Attachments)))
        .map_err(|e| format!("copying the attachments: {e}"))?;
    warn_skipped(&copied);
    // pg_dump makes the file as the umask says. The folder is owner-only,
    // and the file is too, for the day it is copied out of it.
    fs::set_permissions(&dump, fs::Permissions::from_mode(0o600))
        .and_then(|()| File::open(&dump)?.sync_all())
        .map_err(|e| format!("finishing {}: {e}", dump.display()))?;
    let dump_bytes = fs::metadata(&dump).map_or(0, |m| m.len());
    Ok(Written {
        partial,
        dump_bytes,
        copied,
    })
}

/// Says which names in the attachment folder were not copied.
fn warn_skipped(copied: &Copied) {
    for name in &copied.skipped {
        eprintln!(
            "botd: warning: {name} in the attachments is not an attachment, and was left out"
        );
    }
}

/// The folder a backup goes to, as an absolute path with no trailing slash
/// whose parent exists.
fn destination(given: Option<&Path>, paths: &XdgPaths) -> Result<PathBuf, String> {
    let dest = if let Some(path) = given {
        std::path::absolute(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .components()
            .collect::<PathBuf>()
    } else {
        let folder = paths.path(Location::Backups);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
        folder.join(format!("botd-{}", stamp()))
    };
    if dest.file_name().is_none() {
        return Err(format!("{} does not name a new folder", dest.display()));
    }
    match dest.parent() {
        Some(parent) if parent.is_dir() => Ok(dest),
        _ => Err(format!(
            "the folder above {} does not exist",
            dest.display()
        )),
    }
}

/// `38 files, 6.0 MiB`.
fn files(copied: &Copied) -> String {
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
    // Held until this returns, cleanup after a failure included, so no
    // server starts on what a failed restore is removing.
    let _lock = lock(paths)?.ok_or(SERVER_RUNS)?;
    let copied = match &spec {
        DatabaseSpec::External { target, .. } => {
            let bin_dir = spec.bin_dir().map_err(|e| e.to_string())?;
            let tools = Tools::find(Find::ForServer {
                bin_dir: bin_dir.as_deref(),
                server: target,
            })
            .map_err(|e| e.to_string())?;
            restore_into(&tools, target, &args.path, paths)?
        }
        DatabaseSpec::Managed(cluster) => restore_into_new(cluster, &args.path, paths)?,
    };
    warn_skipped(&copied);
    Ok(format!(
        "restored {}\n  attachments  {}\nStart botd to use it.",
        args.path.display(),
        files(&copied)
    ))
}

/// Makes the managed cluster, which must not exist yet, restores into it and
/// stops it. A cluster this made and could not fill is removed, so the next
/// restore can make another.
fn restore_into_new(spec: &ClusterSpec, backup: &Path, paths: &XdgPaths) -> Result<Copied, String> {
    let claim = spec.claim_new().map_err(|e| e.to_string())?;
    let tools = Tools::find(Find::ForCluster(spec)).map_err(|e| e.to_string())?;
    let restored = Cluster::start(spec)
        .map_err(|e| e.to_string())
        .and_then(|cluster| {
            let restored = restore_into(&tools, cluster.target(), backup, paths);
            let stopped = cluster.stop().map_err(|e| e.to_string());
            // A cluster that restored but would not stop is kept.
            restored.and_then(|copied| stopped.map(|()| copied))
        });
    if restored.is_err() {
        claim.remove();
    }
    restored
}

/// Loads the backup into the empty database `target` names. Nothing is
/// changed in one that is not empty. The files come before the dump: they
/// are immutable, so a retry puts the same ones, and a database that fails
/// to restore is no worse for them.
fn restore_into(
    tools: &Tools,
    target: &Target,
    backup: &Path,
    paths: &XdgPaths,
) -> Result<Copied, String> {
    let empty = ensure_empty(target).map_err(|e| e.to_string())?;
    let copied = Attachments::open(paths.path(Location::Attachments))
        .and_then(|folder| folder.import_from(&backup.join(ATTACHMENTS)))
        .map_err(|e| format!("copying the attachments: {e}"))?;
    tools
        .restore(empty, &backup.join(DUMP))
        .map_err(|e| e.to_string())?;
    Ok(copied)
}
