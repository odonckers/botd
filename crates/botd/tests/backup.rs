//! `bot backup`, `bot restore` and the database in `botd status`, as
//! processes on a temporary XDG tree.
//!
//! The tests that run the managed cluster need PostgreSQL 16 or newer and a
//! user that is not root, and say so and pass where they have neither.

use std::fs::File;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use botd_config::{Dir, Location, XdgPaths};
use botd_engine::testing::require_postgres;
use botd_store::{Attachments, Cluster, ClusterSpec};
use support::Home;

mod support;

impl Home {
    fn run(&self, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path())
            .output()
            .expect("run botd")
    }

    fn bot(&self, args: &[&str]) -> Output {
        self.run(env!("CARGO_BIN_EXE_bot"), args)
    }

    fn botd(&self, args: &[&str]) -> Output {
        self.run(env!("CARGO_BIN_EXE_botd"), args)
    }

    /// Puts a table in the home's database and two files in its attachments.
    fn fill(&self) {
        self.db
            .session()
            .execute("CREATE TABLE marker (n int); INSERT INTO marker VALUES (1), (2), (3)");
        self.attach();
    }

    fn attach(&self) -> Attachments {
        let paths = self.paths();
        let folder = Attachments::open(paths.path(Location::Attachments)).unwrap();
        folder.put(&b"first attachment"[..]).unwrap();
        folder.put(&vec![9_u8; 100_000][..]).unwrap();
        // A write the server has not finished: not part of a backup.
        std::fs::write(
            paths.path(Location::Attachments).join(".tmp-unfinished"),
            b"half",
        )
        .unwrap();
        folder
    }
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The names in a folder, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_backup_holds_the_dump_and_the_attachments_and_never_replaces_one() {
    let home = Home::new();
    home.fill();
    let dest = home.path().join("out/botd-backup");
    std::fs::create_dir(dest.parent().unwrap()).unwrap();

    let made = home.bot(&["backup", dest.to_str().unwrap()]);
    let (out, err) = text(&made);
    assert!(made.status.success(), "{err}");
    assert!(
        out.starts_with(&format!("backup written to {}\n", dest.display())),
        "{out}"
    );
    assert!(out.contains("  attachments  2 files, 97.7 KiB"), "{out}");
    assert_eq!(names(&dest), ["attachments", "database.dump"]);
    assert_eq!(names(&dest.join("attachments")).len(), 2);
    assert_eq!(mode(&dest), 0o700, "a backup is for its owner");
    assert_eq!(mode(&dest.join("database.dump")), 0o600);
    assert_eq!(
        names(dest.parent().unwrap()),
        ["botd-backup"],
        "no half-made folder is left"
    );
    // The server's own folder is as it was, temporary file included.
    let live = home.paths().path(Location::Attachments);
    assert!(live.join(".tmp-unfinished").exists());

    let before = std::fs::read(dest.join("database.dump")).unwrap();
    let again = home.bot(&["backup", dest.to_str().unwrap()]);
    let (_, err) = text(&again);
    assert_eq!(again.status.code(), Some(1), "{err}");
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(std::fs::read(dest.join("database.dump")).unwrap(), before);

    let nowhere = home.bot(&[
        "backup",
        home.path().join("missing/backup").to_str().unwrap(),
    ]);
    assert_eq!(nowhere.status.code(), Some(1));
    assert!(text(&nowhere).1.contains("does not exist"));
}

#[test]
fn a_backup_with_no_name_goes_under_the_data_directory_by_the_time() {
    let home = Home::new();
    home.fill();
    let made = home.bot(&["backup"]);
    let (out, err) = text(&made);
    assert!(made.status.success(), "{err}");
    let folder = home.paths().path(Location::Backups);
    let made = names(&folder);
    assert_eq!(made.len(), 1, "{made:?}");
    let name = &made[0];
    assert!(
        name.len() == "botd-20261218-130501".len()
            && name.starts_with("botd-2")
            && name[5..].chars().all(|c| c.is_ascii_digit() || c == '-'),
        "{name}"
    );
    assert!(
        out.contains(&folder.join(name).display().to_string()),
        "{out}"
    );
    assert_eq!(mode(&folder), 0o700);
}

#[test]
fn a_restore_brings_back_the_tables_and_the_attachments_and_goes_over_nothing() {
    let from = Home::new();
    from.fill();
    let dest = from.path().join("backup");
    assert!(
        from.bot(&["backup", dest.to_str().unwrap()])
            .status
            .success()
    );

    let into = Home::new();
    let restored = into.bot(&["restore", dest.to_str().unwrap()]);
    let (out, err) = text(&restored);
    assert!(restored.status.success(), "{err}");
    assert!(out.contains("attachments  2 files"), "{out}");
    assert!(out.contains("Start botd"), "{out}");
    assert_eq!(
        into.db.session().column("SELECT n FROM marker ORDER BY n"),
        ["1", "2", "3"]
    );
    let copied = names(&into.paths().path(Location::Attachments));
    assert_eq!(copied, names(&dest.join("attachments")));

    // The database has tables now, and a second restore leaves them be.
    into.db.session().execute("INSERT INTO marker VALUES (4)");
    let second = into.bot(&["restore", dest.to_str().unwrap()]);
    let (_, err) = text(&second);
    assert_eq!(second.status.code(), Some(1), "{err}");
    assert!(err.contains("already holds tables"), "{err}");
    let other = Home::new();
    other
        .db
        .session()
        .execute("CREATE TABLE in_the_way (n int)");
    let refused = other.bot(&["restore", dest.to_str().unwrap()]);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused).1);
    assert!(
        !other.paths().path(Location::Attachments).exists(),
        "a refused restore copied the attachments"
    );
    assert_eq!(
        into.db.session().column("SELECT n FROM marker ORDER BY n"),
        ["1", "2", "3", "4"]
    );
}

#[test]
fn a_restore_waits_for_the_server_and_a_folder_that_is_not_a_backup_is_refused() {
    let from = Home::new();
    from.fill();
    let dest = from.path().join("backup");
    assert!(
        from.bot(&["backup", dest.to_str().unwrap()])
            .status
            .success()
    );

    let into = Home::new();
    let lock_path = into.paths().path(Location::ServerLock);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let server = File::create(&lock_path).unwrap();
    server.lock().unwrap();
    let refused = into.bot(&["restore", dest.to_str().unwrap()]);
    let (_, err) = text(&refused);
    assert_eq!(refused.status.code(), Some(1), "{err}");
    assert!(err.contains("running"), "{err}");
    assert_eq!(
        into.db
            .session()
            .scalar("SELECT to_regclass('public.marker') IS NULL"),
        "t"
    );
    assert!(!into.paths().path(Location::Attachments).exists());
    drop(server);

    let empty = into.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let not = into.bot(&["restore", empty.to_str().unwrap()]);
    let (_, err) = text(&not);
    assert_eq!(not.status.code(), Some(1), "{err}");
    assert!(err.contains("is not a backup"), "{err}");
}

#[test]
fn status_shows_the_users_own_database_and_no_password() {
    let home = Home::new();
    let status = Command::new(env!("CARGO_BIN_EXE_botd"))
        .arg("status")
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("PGPASSWORD", "swordfish-swordfish")
        .output()
        .unwrap();
    let (out, err) = text(&status);
    assert!(status.status.success(), "{err}");
    let url = home.db.url();
    let database = out
        .split("\nbotmemd\n")
        .next()
        .unwrap()
        .split("\ndatabase\n")
        .nth(1)
        .unwrap_or_else(|| panic!("no database section: {out}"));
    assert!(
        database.starts_with(&format!(
            "  kind     your own PostgreSQL\n  running  yes\n  url      {url}\n  version  PostgreSQL "
        )),
        "{database}"
    );
    assert!(database.contains("\n  size     "), "{database}");
    assert!(!out.contains("swordfish"), "{out}");
    assert!(!err.contains("swordfish"), "{err}");

    // A server that is not there is not running, and the reason is shown.
    let away = home.botd(&[
        "-c",
        "store.database=postgresql://botd@%2Fnowhere%2Fbotd/botd",
        "status",
    ]);
    let (out, _) = text(&away);
    assert!(
        out.contains("  kind     your own PostgreSQL\n  running  no\n  url      "),
        "{out}"
    );
    assert!(out.contains("\n  problem  "), "{out}");
}

#[test]
fn status_shows_a_managed_database_that_is_not_running() {
    let home = Home::new();
    let paths = home.paths();
    let status = home.botd(&["-c", "store.database=managed", "status"]);
    let (out, err) = text(&status);
    assert!(status.status.success(), "{err}");
    let socket = paths
        .path(Location::Database)
        .parent()
        .map(|_| paths.dir(Dir::Runtime).join(".s.PGSQL.5432"));
    assert!(
        out.contains(&format!(
            "database\n  kind     managed PostgreSQL, run by botd\n  running  no\n  data     {}\n  socket   {}\n  size     0 B on disk\n",
            paths.path(Location::Database).display(),
            socket.unwrap().display()
        )),
        "{out}"
    );
}

/// A cluster laid out as a server runs it in `paths`.
fn managed_spec(paths: &XdgPaths) -> ClusterSpec {
    ClusterSpec::durable(
        paths.path(Location::Database),
        paths.path(Location::DatabasePassword),
        paths.dir(Dir::Runtime).to_owned(),
        paths.path(Location::Logs).join("postgres.log"),
    )
}

/// What a server leaves behind: a managed cluster holding a table, and
/// attachments. The cluster is stopped when this returns.
fn leave_a_managed_database(home: &Home) {
    let paths = home.paths();
    std::fs::create_dir_all(paths.path(Location::Logs)).unwrap();
    let cluster = Cluster::start(&managed_spec(&paths)).unwrap();
    cluster
        .target()
        .connect()
        .unwrap()
        .batch_execute("CREATE TABLE marker (n int); INSERT INTO marker VALUES (1), (2), (3)")
        .unwrap();
    home.attach();
    cluster.stop().unwrap();
}

fn marker_rows(paths: &XdgPaths) -> Vec<i32> {
    let cluster = Cluster::start(&managed_spec(paths)).unwrap();
    let rows = cluster
        .target()
        .connect()
        .unwrap()
        .query("SELECT n FROM marker ORDER BY n", &[])
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    cluster.stop().unwrap();
    rows
}

#[test]
fn the_managed_database_is_backed_up_and_restored_with_no_server_running() {
    if !require_postgres() {
        return;
    }
    let from = Home::new();
    let none = from.bot(&["-c", "store.database=managed", "backup"]);
    let (_, err) = text(&none);
    assert_eq!(none.status.code(), Some(1), "{err}");
    assert!(err.contains("no database to back up yet"), "{err}");

    leave_a_managed_database(&from);
    let paths = from.paths();
    let dest = from.path().join("backup");
    let made = from.bot(&[
        "-c",
        "store.database=managed",
        "backup",
        dest.to_str().unwrap(),
    ]);
    let (out, err) = text(&made);
    assert!(made.status.success(), "{err}");
    assert!(out.contains("attachments  2 files"), "{out}");
    assert!(
        UnixStream::connect(managed_spec(&paths).socket()).is_err(),
        "the cluster the backup started is stopped"
    );
    assert_eq!(names(&dest), ["attachments", "database.dump"]);

    // A fresh home: the restore makes the cluster and its password.
    let into = Home::new();
    let into_paths = into.paths();
    let restored = into.bot(&[
        "-c",
        "store.database=managed",
        "restore",
        dest.to_str().unwrap(),
    ]);
    let (_, err) = text(&restored);
    assert!(restored.status.success(), "{err}");
    assert_eq!(mode(&into_paths.path(Location::DatabasePassword)), 0o600);
    assert!(UnixStream::connect(managed_spec(&into_paths).socket()).is_err());
    assert_eq!(marker_rows(&into_paths), [1, 2, 3]);
    assert_eq!(
        names(&into_paths.path(Location::Attachments)),
        names(&dest.join("attachments"))
    );

    // The status of a stopped cluster names its version and size.
    let status = into.botd(&["-c", "store.database=managed", "status"]);
    let (out, _) = text(&status);
    assert!(out.contains("  running  no\n"), "{out}");
    assert!(out.contains("\n  version  PostgreSQL 1"), "{out}");
    assert!(out.contains(" on disk\n"), "{out}");

    // It goes over nothing: a second restore into the same home stops first.
    let password = std::fs::read(into_paths.path(Location::DatabasePassword)).unwrap();
    let second = into.bot(&[
        "-c",
        "store.database=managed",
        "restore",
        dest.to_str().unwrap(),
    ]);
    let (_, err) = text(&second);
    assert_eq!(second.status.code(), Some(1), "{err}");
    assert!(err.contains("does not replace data"), "{err}");
    assert_eq!(
        std::fs::read(into_paths.path(Location::DatabasePassword)).unwrap(),
        password
    );
    assert_eq!(marker_rows(&into_paths), [1, 2, 3]);
}

#[test]
fn a_restore_that_fails_removes_the_cluster_it_made_so_the_next_can_make_another() {
    if !require_postgres() {
        return;
    }
    let from = Home::new();
    leave_a_managed_database(&from);
    let dest = from.path().join("backup");
    assert!(
        from.bot(&[
            "-c",
            "store.database=managed",
            "backup",
            dest.to_str().unwrap()
        ])
        .status
        .success()
    );
    let dump = dest.join("database.dump");
    let whole = std::fs::read(&dump).unwrap();
    std::fs::write(&dump, &whole[..whole.len() / 2]).unwrap();

    let into = Home::new();
    let paths = into.paths();
    let failed = into.bot(&[
        "-c",
        "store.database=managed",
        "restore",
        dest.to_str().unwrap(),
    ]);
    let (_, err) = text(&failed);
    assert_eq!(failed.status.code(), Some(1), "{err}");
    assert!(
        !paths.path(Location::Database).exists(),
        "a cluster is left"
    );
    assert!(!paths.path(Location::DatabasePassword).exists());

    std::fs::write(&dump, whole).unwrap();
    let again = into.bot(&[
        "-c",
        "store.database=managed",
        "restore",
        dest.to_str().unwrap(),
    ]);
    assert!(again.status.success(), "{}", text(&again).1);
    assert_eq!(marker_rows(&paths), [1, 2, 3]);
}

#[test]
fn a_backup_beside_a_running_server_uses_its_cluster_and_leaves_it_running() {
    if !require_postgres() {
        return;
    }
    let home = Home::new();
    let paths = home.paths();
    std::fs::create_dir_all(paths.path(Location::Logs)).unwrap();
    // This test is the server: it runs the cluster and holds the lock.
    let spec = managed_spec(&paths);
    let cluster = Cluster::start(&spec).unwrap();
    cluster
        .target()
        .connect()
        .unwrap()
        .batch_execute("CREATE TABLE marker (n int); INSERT INTO marker VALUES (7)")
        .unwrap();
    let lock = File::create(paths.path(Location::ServerLock)).unwrap();
    lock.lock().unwrap();

    let dest: PathBuf = home.path().join("backup");
    let made = home.bot(&[
        "-c",
        "store.database=managed",
        "backup",
        dest.to_str().unwrap(),
    ]);
    let (_, err) = text(&made);
    assert!(made.status.success(), "{err}");
    assert!(
        UnixStream::connect(spec.socket()).is_ok(),
        "the server's cluster was stopped"
    );
    assert!(
        std::fs::metadata(dest.join("database.dump"))
            .unwrap()
            .size()
            > 0
    );

    // And the status of a running one.
    let status = home.botd(&["-c", "store.database=managed", "status"]);
    let (out, _) = text(&status);
    assert!(
        out.contains("kind     managed PostgreSQL, run by botd\n  running  yes\n"),
        "{out}"
    );
    assert!(out.contains("\n  version  PostgreSQL 1"), "{out}");
    assert!(!out.contains("on disk"), "{out}");
    let password = std::fs::read_to_string(paths.path(Location::DatabasePassword)).unwrap();
    assert!(
        !out.contains(password.trim()),
        "the password is in the status"
    );
    drop(lock);
    cluster.stop().unwrap();
}
