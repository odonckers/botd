//! Dumping the database to a file and loading a dump into an empty one, with
//! the PostgreSQL programs `pg_dump` and `pg_restore`.
//!
//! The dump is PostgreSQL's custom format, made in one snapshot, so a server
//! that keeps working while it runs changes nothing in it. It carries no
//! owner and no privileges, which belong to the server that loads it: the
//! tables belong to the role that restores them, and the roles that limit
//! what an agent reads, with their grants, are made again by the first read
//! of the activity log. See `botd_ensure_log_roles` in the schema.
//!
//! The password reaches the programs only in their environment, and is taken
//! out of what they print.

use std::cmp::Reverse;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::cluster::{cluster_bin_dir, is_executable, parse_major, search_dirs};
use crate::target::Target;

/// `pg_dump` and `pg_restore` from one PostgreSQL installation.
#[derive(Clone, Debug)]
pub struct Tools {
    pg_dump: PathBuf,
    pg_restore: PathBuf,
}

/// Why a dump or a restore did not happen.
#[derive(Debug)]
pub enum BackupError {
    /// `pg_dump` and `pg_restore` were not found where the text says it
    /// looked.
    NotInstalled(String),
    /// The database to restore into holds tables or functions already.
    NotEmpty(String),
    Io {
        what: String,
        error: io::Error,
    },
    /// A program failed or the server could not be reached. The text says why.
    Failed(String),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled(why) | Self::NotEmpty(why) | Self::Failed(why) => f.write_str(why),
            Self::Io { what, error } => write!(f, "{what}: {error}"),
        }
    }
}

impl std::error::Error for BackupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl Tools {
    /// The programs to use for a database.
    ///
    /// For the managed cluster in `cluster_data`, the directory the cluster
    /// itself runs from, so the programs are never older than the server.
    /// Otherwise `bin_dir` if given, or else the directory with the newest
    /// `pg_dump` among the places a PostgreSQL is looked for, which are
    /// `PATH`, then where `pg_config --bindir` points, then
    /// `/usr/lib/postgresql/*/bin` and Homebrew's `postgresql@*/bin`.
    pub fn find(bin_dir: Option<&Path>, cluster_data: Option<&Path>) -> Result<Self, BackupError> {
        let dirs = match (bin_dir, cluster_data) {
            (_, Some(data)) => {
                vec![
                    cluster_bin_dir(bin_dir, data)
                        .map_err(|e| BackupError::NotInstalled(e.to_string()))?,
                ]
            }
            (Some(dir), None) => vec![dir.to_owned()],
            (None, None) => search_dirs(),
        };
        let mut found: Vec<(u32, Self)> = dirs.iter().filter_map(|dir| Self::in_dir(dir)).collect();
        // The sort keeps the order of the search among equal versions.
        found.sort_by_key(|(major, _)| Reverse(*major));
        found
            .into_iter()
            .next()
            .map(|(_, tools)| tools)
            .ok_or_else(|| {
                let looked = dirs
                    .iter()
                    .map(|dir| dir.display().to_string())
                    .collect::<Vec<_>>();
                BackupError::NotInstalled(match looked.as_slice() {
                    [dir] => format!(
                        "{dir} does not hold executable `pg_dump` and `pg_restore` programs"
                    ),
                    _ => "`pg_dump` and `pg_restore` were not found on PATH, where `pg_config \
                          --bindir` points, in /usr/lib/postgresql/*/bin or in Homebrew's \
                          postgresql@*/bin"
                        .to_owned(),
                })
            })
    }

    fn in_dir(dir: &Path) -> Option<(u32, Self)> {
        let program = |name: &str| Some(dir.join(name)).filter(|path| is_executable(path));
        let pg_dump = program("pg_dump")?;
        let pg_restore = program("pg_restore")?;
        let output = Command::new(&pg_dump)
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let major = parse_major(&String::from_utf8_lossy(&output.stdout))?;
        Some((
            major,
            Self {
                pg_dump,
                pg_restore,
            },
        ))
    }

    /// Writes the database `from` names to `file`, which must not exist.
    /// Blocks until `pg_dump` ends.
    pub fn dump(&self, from: &Target, file: &Path) -> Result<(), BackupError> {
        let mut command = Command::new(&self.pg_dump);
        command
            .args(["--format=custom", "--no-owner", "--no-acl", "--no-password"])
            .arg("--file")
            .arg(file)
            .arg("--dbname")
            .arg(from.url());
        run(command, from, "pg_dump")
    }

    /// Loads the dump in `file` into the database `into` names, which must be
    /// empty, in one transaction: a restore that fails leaves it empty.
    /// Blocks until `pg_restore` ends.
    pub fn restore(&self, into: &Target, file: &Path) -> Result<(), BackupError> {
        ensure_empty(into)?;
        let mut command = Command::new(&self.pg_restore);
        command
            .args([
                "--no-owner",
                "--no-acl",
                "--no-password",
                "--single-transaction",
                "--exit-on-error",
            ])
            .arg("--dbname")
            .arg(into.url())
            .arg(file);
        run(command, into, "pg_restore")
    }
}

/// Runs `command` against `target`, which logs in with the password in the
/// environment, and reports its error output if it fails.
fn run(mut command: Command, target: &Target, name: &str) -> Result<(), BackupError> {
    let password = target.password();
    if let Some(password) = &password {
        command.env("PGPASSWORD", password);
    }
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| BackupError::Io {
            what: format!("running {name}"),
            error,
        })?;
    if output.status.success() {
        return Ok(());
    }
    let mut said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        said = said.replace(&password, "***");
    }
    Err(BackupError::Failed(format!(
        "{name} failed ({}) on {target}: {said}",
        output.status
    )))
}

/// Refuses a database that holds anything of its own in `public`, which a
/// restore would not replace. [`Tools::restore`] asks it too; a caller that
/// does other work first asks it before that.
pub fn ensure_empty(target: &Target) -> Result<(), BackupError> {
    let failed = |e: postgres::Error| {
        BackupError::Failed(format!(
            "cannot look in {target}: {}",
            e.as_db_error()
                .map_or_else(|| e.to_string(), |db| db.message().to_owned())
        ))
    };
    let mut client = target.connect().map_err(failed)?;
    let objects: i64 = client
        .query_one(
            "SELECT (SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace)
                  + (SELECT count(*) FROM pg_proc WHERE pronamespace = 'public'::regnamespace)",
            &[],
        )
        .map_err(failed)?
        .get(0);
    if objects == 0 {
        Ok(())
    } else {
        Err(BackupError::NotEmpty(format!(
            "{target} already holds tables, and a restore does not replace data"
        )))
    }
}
