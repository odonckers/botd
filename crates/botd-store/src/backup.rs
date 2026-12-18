//! Dumping the database to a file and loading a dump into an empty one, with
//! the PostgreSQL programs `pg_dump` and `pg_restore`.
//!
//! The dump is PostgreSQL's custom format, made in one snapshot, so a server
//! that keeps working while it runs changes nothing in it. It carries no
//! owner and no privileges, which belong to the server that loads it: the
//! tables belong to the role that restores them, and the roles that limit
//! what an agent reads, with their grants, are made again by the first read
//! of the activity log. The privileges botd takes away from `PUBLIC`, on its
//! functions and on advisory locks, are taken away again by
//! [`Tools::restore`], and by every open of the store, which also covers a
//! dump loaded by hand. See [`HARDENING`] and `botd_ensure_log_roles` in the
//! schema.
//!
//! The dump does hold the password of the activity log's login, in `meta`,
//! which is what lets the database make that role again. [`Tools::restore`]
//! removes the copy it loaded, so the restored database logs in with a new
//! one, and a dump is a secret for as long as the database it came from is
//! in use.
//!
//! The password reaches the programs only in their environment, and is taken
//! out of what they print.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::cluster::{ClusterSpec, cluster_bin_dir, parse_major, search_dirs};
use crate::meta::schema_version;
use crate::schema::{HARDENING, META_LOGIN_PASSWORD, SCHEMA_VERSION};
use crate::target::Target;

/// `pg_dump` and `pg_restore` from one PostgreSQL installation.
#[derive(Clone, Debug)]
pub struct Tools {
    pg_dump: PathBuf,
    pg_restore: PathBuf,
}

/// Which installation the programs come from.
#[derive(Clone, Copy, Debug)]
pub enum Find<'a> {
    /// The one that runs the managed cluster, as [`Cluster::start`] would
    /// choose it, so the programs are never older than the server. The
    /// cluster need not exist yet.
    ///
    /// [`Cluster::start`]: crate::Cluster::start
    ForCluster(&'a ClusterSpec),
    /// One for a server of the user's, which is asked its version: the
    /// installation of that major version, or else the oldest newer one.
    /// `bin_dir` is where to look, in place of `PATH`, where `pg_config
    /// --bindir` points, `/usr/lib/postgresql/*/bin` and Homebrew's
    /// `postgresql@*/bin`.
    ForServer {
        bin_dir: Option<&'a Path>,
        server: &'a Target,
    },
}

/// Why a dump or a restore did not happen.
#[derive(Debug)]
pub enum BackupError {
    /// `pg_dump` and `pg_restore` were not found where the text says it
    /// looked, or are older than the server.
    NotInstalled(String),
    /// The database to restore into holds tables or functions already.
    NotEmpty(String),
    /// The database to dump holds no store, which is what a restore that is
    /// still running, or one that never ran, leaves visible.
    NoStore(String),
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
            Self::NotInstalled(why)
            | Self::NotEmpty(why)
            | Self::NoStore(why)
            | Self::Failed(why) => f.write_str(why),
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

/// A database that [`ensure_empty`] found holding nothing, which is what
/// [`Tools::restore`] takes. The caller, which holds the server lock, keeps
/// it that way until the restore.
#[derive(Clone, Copy, Debug)]
pub struct EmptyDatabase<'a>(&'a Target);

impl Tools {
    /// The programs to use for a database.
    pub fn find(from: Find<'_>) -> Result<Self, BackupError> {
        match from {
            Find::ForCluster(spec) => {
                let dir = cluster_bin_dir(spec.bin_dir(), spec.data_dir())
                    .map_err(|e| BackupError::NotInstalled(e.to_string()))?;
                Self::in_dir(&dir).map(|(_, tools)| tools).ok_or_else(|| {
                    BackupError::NotInstalled(format!(
                        "{} does not hold executable `pg_dump` and `pg_restore` programs",
                        dir.display()
                    ))
                })
            }
            Find::ForServer { bin_dir, server } => {
                let wanted = server
                    .inspect()
                    .map_err(|e| BackupError::Failed(format!("cannot look in {server}: {e}")))?
                    .major;
                let dirs = bin_dir.map_or_else(search_dirs, |dir| vec![dir.to_owned()]);
                Self::for_major(&dirs, wanted)
            }
        }
    }

    /// The programs of `major`, or the oldest newer ones: a `pg_dump` older
    /// than its server refuses, and one much newer writes a dump that an
    /// older server cannot load.
    fn for_major(dirs: &[PathBuf], major: u32) -> Result<Self, BackupError> {
        let mut found: Vec<(u32, Self)> = dirs.iter().filter_map(|dir| Self::in_dir(dir)).collect();
        // The sort keeps the order of the search among equal versions.
        found.sort_by_key(|(found, _)| *found);
        let newest = found.last().map(|(found, _)| *found);
        if let Some(tools) = found
            .into_iter()
            .find_map(|(found, tools)| (found >= major).then_some(tools))
        {
            return Ok(tools);
        }
        Err(BackupError::NotInstalled(match newest {
            Some(older) => format!(
                "the newest `pg_dump` found is version {older}, and the server is version \
                 {major}, which needs `pg_dump` of its own version or newer. Install PostgreSQL \
                 {major}'s client programs, or set store.postgres_bin"
            ),
            None => match dirs {
                [dir] => format!(
                    "{} does not hold executable `pg_dump` and `pg_restore` programs",
                    dir.display()
                ),
                _ => "`pg_dump` and `pg_restore` were not found on PATH, where `pg_config \
                      --bindir` points, in /usr/lib/postgresql/*/bin or in Homebrew's \
                      postgresql@*/bin. Install PostgreSQL's client programs, or set \
                      store.postgres_bin"
                    .to_owned(),
            },
        }))
    }

    fn in_dir(dir: &Path) -> Option<(u32, Self)> {
        let program = |name: &str| {
            Some(dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
                .filter(|path| botd_os::private::is_executable_file(path))
        };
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

    /// Loads the dump in `file` into the database `into` names, in one
    /// transaction: a restore that fails leaves it empty. Then takes the
    /// privileges `--no-acl` left off botd's functions away from `PUBLIC`
    /// again, and removes the activity log login's password, which the dump
    /// held, so the next open of the log makes a new one. If that last step
    /// fails the dump is loaded, and the next open of the store does the
    /// first half. Blocks until `pg_restore` ends.
    pub fn restore(&self, into: EmptyDatabase<'_>, file: &Path) -> Result<(), BackupError> {
        let into = into.0;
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
            // The file is not an option, whatever its name starts with.
            .arg("--")
            .arg(file);
        run(command, into, "pg_restore")?;
        after_restore(into).map_err(|e| {
            BackupError::Failed(format!(
                "the dump is loaded into {into}, but finishing it failed: {e}"
            ))
        })
    }
}

/// What `pg_restore --no-acl` left undone, in one transaction.
fn after_restore(target: &Target) -> Result<(), postgres::Error> {
    let mut client = target.connect()?;
    let mut tx = client.transaction()?;
    // A dump of another schema version has no `botd_` functions to harden,
    // or has other ones: the open that migrates it hardens it.
    let version = schema_version(&mut tx).unwrap_or_default();
    if version == SCHEMA_VERSION {
        tx.batch_execute(HARDENING)?;
    }
    if version > 0 {
        tx.execute("DELETE FROM meta WHERE key = $1", &[&META_LOGIN_PASSWORD])?;
    }
    tx.commit()
}

/// Variables that libpq reads, and that change which server a session
/// reaches or how it behaves once it has. A dump of the managed cluster is
/// taken over its socket as the cluster says, and neither a service entry nor
/// a `PGOPTIONS` of the user's may change that.
const SESSION_VARIABLES: &[&str] = &[
    "PGOPTIONS",
    "PGSERVICE",
    "PGSERVICEFILE",
    "PGSYSCONFDIR",
    "PGTARGETSESSIONATTRS",
    "PGLOADBALANCEHOSTS",
    "PGHOSTADDR",
    "PGSSLMODE",
    "PGGSSENCMODE",
    "PGCHANNELBINDING",
    "PGREQUIREAUTH",
    "PGCLIENTENCODING",
    "PGDATESTYLE",
    "PGTZ",
    "PGGEQO",
];

/// Takes the settings that change a session out of the environment of
/// `command`, where `target` is the managed cluster. A server of the user's keeps them: its `PGSSLMODE` is
/// the user's to set.
fn clear_session(command: &mut Command, target: &Target) {
    if target.is_managed() {
        for name in SESSION_VARIABLES {
            command.env_remove(name);
        }
    }
}

/// Runs `command` against `target`, which logs in with the password in the
/// environment, and reports its error output if it fails.
fn run(mut command: Command, target: &Target, name: &str) -> Result<(), BackupError> {
    let password = target.password();
    if let Some(password) = &password {
        command.env("PGPASSWORD", password);
    }
    clear_session(&mut command, target);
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

/// Looks in `target` for what a restore would collide with, and returns the
/// proof that there is none: a database that holds anything of its own in
/// `public`, which a restore would not replace, is refused.
pub fn ensure_empty(target: &Target) -> Result<EmptyDatabase<'_>, BackupError> {
    let mut client = target.connect().map_err(|e| cannot_look(target, &e))?;
    let objects: i64 = client
        .query_one(
            "SELECT (SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace)
                  + (SELECT count(*) FROM pg_proc WHERE pronamespace = 'public'::regnamespace)",
            &[],
        )
        .map_err(|e| cannot_look(target, &e))?
        .get(0);
    if objects == 0 {
        Ok(EmptyDatabase(target))
    } else {
        Err(BackupError::NotEmpty(format!(
            "{target} already holds tables, and a restore does not replace data"
        )))
    }
}

/// Refuses a database that holds no store: no schema version, as a restore
/// that has not committed, one that failed, or a database nothing has made
/// tables in leaves it. A dump of it would be a backup of nothing.
pub fn ensure_store(target: &Target) -> Result<(), BackupError> {
    let mut client = target.connect().map_err(|e| cannot_look(target, &e))?;
    let version = schema_version(&mut client)
        .map_err(|e| BackupError::Failed(format!("cannot look in {target}: {e}")))?;
    if version == 0 {
        Err(BackupError::NoStore(format!(
            "{target} holds no botd database yet, so there is nothing to back up. If a restore \
             or a first start is running, wait for it"
        )))
    } else {
        Ok(())
    }
}

fn cannot_look(target: &Target, e: &postgres::Error) -> BackupError {
    BackupError::Failed(format!(
        "cannot look in {target}: {}",
        e.as_db_error()
            .map_or_else(|| e.to_string(), |db| db.message().to_owned())
    ))
}

// Unix only: the stand-in programs are shell scripts, and the managed
// target is a Unix socket.
#[cfg(all(test, unix))]
mod tests {
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::{BackupError, Tools, clear_session};
    use crate::target::Target;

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

    /// A directory with `pg_dump` and `pg_restore` programs that say they
    /// are of `major`, and run nothing.
    fn installation(root: &Path, major: u32) -> PathBuf {
        let dir = root.join(major.to_string());
        std::fs::create_dir(&dir).unwrap();
        for name in ["pg_dump", "pg_restore"] {
            write_program(
                &dir.join(name),
                &format!("#!/bin/sh\necho '{name} (PostgreSQL) {major}.2'\n"),
            );
        }
        dir
    }

    fn major_of(tools: &Tools) -> String {
        let output = Command::new(&tools.pg_dump)
            .arg("--version")
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn the_programs_are_the_servers_version_or_else_the_oldest_newer() {
        let root = tempfile::tempdir().unwrap();
        let dirs: Vec<PathBuf> = [18, 16, 17, 15]
            .into_iter()
            .map(|major| installation(root.path(), major))
            .collect();
        let found =
            |dirs: &[PathBuf], major| Tools::for_major(dirs, major).map(|tools| major_of(&tools));
        // [18, 16, 17, 15]
        assert!(found(&dirs, 16).unwrap().contains("(PostgreSQL) 16"));
        assert!(found(&dirs, 15).unwrap().contains("(PostgreSQL) 15"));
        // No 16 here: 17 is the oldest that is not older, and 18 is newer.
        let without_16 = [dirs[0].clone(), dirs[2].clone(), dirs[3].clone()];
        assert!(found(&without_16, 16).unwrap().contains("(PostgreSQL) 17"));
        // Nothing of the server's version or newer.
        let old = [dirs[1].clone(), dirs[3].clone()];
        let refused = found(&old, 17).unwrap_err();
        assert!(matches!(refused, BackupError::NotInstalled(_)), "{refused}");
        let refused = refused.to_string();
        assert!(
            refused.contains("version 16") && refused.contains("version 17"),
            "{refused}"
        );
        let nowhere = Tools::for_major(&[root.path().join("none")], 16).unwrap_err();
        assert!(nowhere.to_string().contains("none"), "{nowhere}");
    }

    /// What the command's environment says of `name`: `Some(None)` where it
    /// removes the variable.
    fn removed(command: &Command, name: &str) -> bool {
        command
            .get_envs()
            .any(|(key, value)| key == name && value.is_none())
    }

    #[test]
    fn the_managed_socket_is_reached_whatever_the_users_libpq_settings_say() {
        let socket = Target::socket(Path::new("/run/botd"), "botd", "botd", None);
        let mut command = Command::new("pg_dump");
        clear_session(&mut command, &socket);
        for name in [
            "PGOPTIONS",
            "PGSERVICE",
            "PGTARGETSESSIONATTRS",
            "PGSSLMODE",
        ] {
            assert!(removed(&command, name), "{name} reaches pg_dump");
        }
        assert!(!removed(&command, "PGPASSWORD"));
    }

    #[test]
    fn a_server_of_the_users_keeps_the_settings_that_reach_it() {
        let server = Target::from_url("postgresql://botd@db.example/botd").unwrap();
        let mut command = Command::new("pg_dump");
        clear_session(&mut command, &server);
        assert_eq!(command.get_envs().count(), 0);
    }
}
