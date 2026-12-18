//! The managed PostgreSQL cluster: made once, started on a Unix socket only,
//! logged in to with a password, stopped on request, and stopped by itself
//! when botd dies.
//!
//! These need PostgreSQL 16 or newer, and a user that is not root, because
//! `initdb` refuses root. Without either the tests say so and pass, unless
//! `CI` is set: there a missing PostgreSQL is a failure.
//!
//! On Windows the cluster listens on loopback TCP instead: see
//! `cluster_windows.rs`.

#![cfg(unix)]

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use botd_store::testing::{postgres_bin_dir, require_postgres};
use botd_store::{Cluster, ClusterError, ClusterSpec, Find, Target, Tools};

const CHILD_ROOT: &str = "BOTD_TEST_CLUSTER_CHILD";

/// Writes a program `sh` can run. `sh` writes it, not this process: a file
/// this process has open for writing is open as well in every child another
/// test thread forks meanwhile, and running it then fails with "Text file
/// busy".
fn write_program(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = sh.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    drop(stdin);
    assert!(sh.wait().unwrap().success(), "sh wrote {}", path.display());
}

/// A directory short enough for a socket path, which a `TMPDIR` of the
/// platform's usual length leaves room for. It goes when the value drops.
fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("botd-c-")
        .tempdir()
        .unwrap()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The first line of `postmaster.pid`.
fn postmaster_pid(spec: &ClusterSpec) -> u32 {
    let text = std::fs::read_to_string(spec.data_dir().join("postmaster.pid")).unwrap();
    text.lines().next().unwrap().parse().unwrap()
}

/// Every process as `(pid, parent, state)`, from `ps`, which Linux and macOS
/// share.
fn processes() -> Vec<(u32, u32, String)> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,stat="])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((
                fields.next()?.parse().ok()?,
                fields.next()?.parse().ok()?,
                fields.next()?.to_owned(),
            ))
        })
        .collect()
}

/// Every process below `root`, however deep.
fn descendants(root: u32) -> HashSet<u32> {
    let all = processes();
    let mut found = HashSet::from([root]);
    loop {
        let before = found.len();
        for (pid, parent, _) in &all {
            if found.contains(parent) {
                found.insert(*pid);
            }
        }
        if found.len() == before {
            found.remove(&root);
            return found;
        }
    }
}

/// Whether the process is running. A zombie that nobody has collected yet is
/// not.
fn running(pid: u32) -> bool {
    processes()
        .iter()
        .any(|(p, _, state)| *p == pid && !state.starts_with('Z'))
}

fn kill(signal: &str, pid: u32) {
    let status = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(status.success(), "kill -{signal} {pid}");
}

#[test]
fn a_cluster_is_made_once_serves_a_socket_only_and_keeps_its_data() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());

    let cluster = Cluster::start(&spec).unwrap();
    let mut client = cluster.target().connect().unwrap();
    client
        .batch_execute("CREATE TABLE kept (n int); INSERT INTO kept VALUES (7)")
        .unwrap();
    let setting = |client: &mut postgres::Client, name: &str| -> String {
        client
            .query_one(&format!("SHOW {name}"), &[])
            .unwrap()
            .get(0)
    };
    assert_eq!(
        setting(&mut client, "listen_addresses"),
        "",
        "no TCP listener"
    );
    assert_eq!(
        setting(&mut client, "dynamic_shared_memory_type"),
        "mmap",
        "not POSIX shared memory, which systemd removes under a user-level service"
    );
    assert_eq!(mode(spec.socket_dir()), 0o700);
    assert_eq!(mode(&spec.socket_dir().join(".s.PGSQL.5432")), 0o700);
    assert_eq!(mode(spec.data_dir()), 0o700);
    drop(client);
    let socket = spec.socket_dir().join(".s.PGSQL.5432");
    cluster.stop().unwrap();
    assert!(
        !socket.exists() && !spec.data_dir().join("postmaster.pid").exists(),
        "stop waits until the server is gone"
    );

    // The second start finds the cluster and the database made by the first.
    let version = std::fs::metadata(spec.data_dir().join("PG_VERSION"))
        .unwrap()
        .modified()
        .unwrap();
    let cluster = Cluster::start(&spec).unwrap();
    assert_eq!(
        std::fs::metadata(spec.data_dir().join("PG_VERSION"))
            .unwrap()
            .modified()
            .unwrap(),
        version,
        "initdb ran once"
    );
    let mut client = cluster.target().connect().unwrap();
    let n: i32 = client.query_one("SELECT n FROM kept", &[]).unwrap().get(0);
    assert_eq!(n, 7);
    drop(client);
    cluster.stop().unwrap();
}

/// The socket is private to the user, but every process of the user can open
/// it, so a login needs the password too.
#[test]
fn logging_in_takes_the_password_in_the_file_beside_the_cluster() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let password_file = root.path().join("password");
    let cluster = Cluster::start(&spec).unwrap();

    assert_eq!(mode(&password_file), 0o600);
    assert!(
        !password_file.starts_with(spec.data_dir()),
        "outside PGDATA"
    );
    let password = std::fs::read_to_string(&password_file).unwrap();
    let password = password.trim();
    assert_eq!(password.len(), 64, "long and random");

    // The target the cluster hands out has the password, and a URL for
    // another process does not.
    let url = cluster.target().url();
    assert!(!url.contains(password), "{url}");
    let without = Target::from_url(&url).unwrap();
    // The server asks for a password, and the client has none to give.
    let error = without
        .connect()
        .err()
        .expect("no login without the password");
    assert!(
        format!("{error:?}").contains("password missing"),
        "{error:?}"
    );
    let mut client = cluster.target().connect().unwrap();
    let stored: String = client
        .query_one(
            "SELECT rolpassword FROM pg_authid WHERE rolname = 'botd'",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(stored.starts_with("SCRAM-SHA-256$"), "stored as a hash");
    assert!(!stored.contains(password));
    drop(client);
    cluster.stop().unwrap();

    // A restart reads the same file, and a lost file is an error that says
    // what to do, not a login that fails.
    Cluster::start(&spec).unwrap().stop().unwrap();
    std::fs::remove_file(&password_file).unwrap();
    let error = Cluster::start(&spec).err().expect("no password file");
    assert!(error.to_string().contains("password"), "{error}");
}

/// What `bot backup` does beside a server: reach the cluster it started, by
/// its socket and its password file, and dump it with the programs of the
/// version that made it. The password is not in the dump or in an error.
#[test]
fn a_cluster_a_server_runs_is_dumped_by_another_process_without_leaking_its_password() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let cluster = Cluster::start(&spec).unwrap();
    assert!(spec.major().unwrap().is_some_and(|major| major >= 16));
    assert!(spec.socket().exists());
    let password = std::fs::read_to_string(root.path().join("password")).unwrap();
    let password = password.trim();

    let attached = spec.attach().unwrap();
    let info = attached.inspect().unwrap();
    assert!(
        info.version.starts_with(char::is_numeric),
        "{}",
        info.version
    );
    assert!(info.size > 0);

    let tools = Tools::find(Find::ForCluster(&spec)).unwrap();
    let dump = root.path().join("database.dump");
    tools.dump(&attached, &dump).unwrap();
    let bytes = std::fs::read(&dump).unwrap();
    assert!(
        !bytes
            .windows(password.len())
            .any(|w| w == password.as_bytes())
    );

    // A login the server refuses says so without the password it was given.
    let wrong = ClusterSpec::durable(
        spec.data_dir().to_owned(),
        root.path().join("wrong-password"),
        spec.socket().parent().unwrap().to_owned(),
        spec.log().to_owned(),
    );
    std::fs::write(root.path().join("wrong-password"), "hunter2-hunter2\n").unwrap();
    let error = tools
        .dump(&wrong.attach().unwrap(), &root.path().join("other.dump"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("password authentication failed"), "{error}");
    assert!(!error.contains("hunter2"), "{error}");
    cluster.stop().unwrap();
}

/// A password file that is not the cluster's is refused by the server at
/// once, and waiting for the server to accept it would take the whole start
/// timeout.
#[test]
fn a_wrong_password_fails_the_start_at_once() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    Cluster::start(&spec).unwrap().stop().unwrap();
    std::fs::write(root.path().join("password"), format!("{:064}\n", 7)).unwrap();

    let began = Instant::now();
    let error = Cluster::start(&spec).err().expect("the login is refused");
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "took {:?}",
        began.elapsed()
    );
    let text = error.to_string();
    assert!(text.contains("refused botd's login"), "{text}");
    assert!(text.contains("password"), "{text}");
    // The server that was started for the attempt is gone with the error.
    wait_for("the server to stop", || {
        !spec.socket_dir().join(".s.PGSQL.5432").exists()
    });
}

/// A server that was killed and left its `postgres` running: the next start
/// stops that one and starts its own.
#[test]
fn a_postgres_left_running_by_a_dead_server_is_stopped_by_the_next_start() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    Cluster::start(&spec).unwrap().stop().unwrap();

    // The orphan: a postgres on the same directory that nothing watches.
    let postgres = postgres_bin_dir().unwrap().join("postgres");
    let orphan = Command::new(postgres)
        .arg("-D")
        .arg(spec.data_dir())
        .args(["-c", "listen_addresses="])
        .arg("-c")
        .arg(format!(
            "unix_socket_directories={}",
            spec.socket_dir().display()
        ))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let socket = spec.socket_dir().join(".s.PGSQL.5432");
    wait_for("the orphan's socket", || socket.exists());
    assert_eq!(postmaster_pid(&spec), orphan.id());
    let mut orphan = orphan;

    let cluster = Cluster::start(&spec).unwrap();
    assert!(
        orphan.wait().unwrap().success(),
        "the orphan shut down cleanly"
    );
    let mut client = cluster.target().connect().unwrap();
    let fresh: bool = client
        .query_one(
            "SELECT pg_postmaster_start_time() > now() - interval '30 seconds'",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(fresh, "this is a fresh server, not the orphan");
    drop(client);
    cluster.stop().unwrap();
}

/// After a reboot, or just a long time, the number in `postmaster.pid` is
/// some other program's. It must never be sent a signal.
#[test]
fn a_postmaster_pid_that_names_another_program_is_stale_and_that_program_is_left_alone() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    Cluster::start(&spec).unwrap().stop().unwrap();
    let pid_file = spec.data_dir().join("postmaster.pid");

    let mut bystander = Command::new("sleep").arg("600").spawn().unwrap();
    let dead = {
        let mut gone = Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        gone.id()
    };
    for (what, contents) in [
        (
            "an unrelated running program",
            format!("{}\n", bystander.id()),
        ),
        (
            "a program, with the lines postgres writes after it",
            format!(
                "{}\n{}\n1700000000\n5432\n/tmp\n\n  1234 5678\nready\n",
                bystander.id(),
                spec.data_dir().display()
            ),
        ),
        ("a process that is gone", format!("{dead}\n")),
        ("something that is no number", "postgres\n".to_owned()),
        ("nothing", String::new()),
    ] {
        std::fs::write(&pid_file, contents).unwrap();
        let cluster = Cluster::start(&spec).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(
            bystander.try_wait().unwrap().is_none(),
            "{what}: the program was signalled"
        );
        let pid = postmaster_pid(&spec);
        assert_ne!(pid, bystander.id(), "{what}: the stale file was replaced");
        assert!(running(pid), "{what}: postgres is running");
        cluster.stop().unwrap();
    }
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}

/// A cluster that PostgreSQL of another major version made cannot be opened
/// by this one, and nothing about it is changed.
#[test]
fn a_cluster_of_another_major_version_is_refused_with_both_versions() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    Cluster::start(&spec).unwrap().stop().unwrap();
    let version_file = spec.data_dir().join("PG_VERSION");
    let mine = std::fs::read_to_string(&version_file).unwrap();
    std::fs::write(&version_file, "15\n").unwrap();

    let error = Cluster::start(&spec).err().expect("another version");
    match &error {
        ClusterError::WrongVersion {
            cluster, binaries, ..
        } => {
            assert_eq!(*cluster, 15);
            assert!(*binaries >= 16);
        }
        other => panic!("{other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("15") && text.contains("pg_upgrade"), "{text}");
    assert_eq!(std::fs::read_to_string(&version_file).unwrap(), "15\n");
    std::fs::write(&version_file, mine).unwrap();
}

/// A directory that is named, as `store.postgres_bin` names one, is the
/// only place that is looked in.
#[test]
fn a_named_directory_without_postgresql_16_is_an_error_that_says_so() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let empty = root.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let old = root.path().join("old");
    std::fs::create_dir(&old).unwrap();
    for (name, body) in [
        ("postgres", "echo 'postgres (PostgreSQL) 15.4'"),
        ("initdb", "exit 1"),
        ("pg_ctl", "exit 1"),
    ] {
        write_program(&old.join(name), &format!("#!/bin/sh\n{body}\n"));
    }
    for (dir, said) in [(&empty, "does not hold"), (&old, "version 15")] {
        let spec =
            ClusterSpec::in_dir(&root.path().join("cluster")).with_bin_dir(Some(dir.clone()));
        match Cluster::start(&spec) {
            Err(ClusterError::NotInstalled(text)) => {
                assert!(text.contains(&dir.display().to_string()), "{text}");
                assert!(text.contains(said), "{text}");
            }
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("started without PostgreSQL"),
        }
    }
    assert!(
        !root.path().join("cluster").exists(),
        "nothing was made before the programs were found"
    );
}

/// Dropping a cluster nobody stopped still stops the server, without the
/// dropping thread waiting for it.
#[test]
fn a_dropped_cluster_stops_its_server() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let cluster = Cluster::start(&spec).unwrap();
    let pid = postmaster_pid(&spec);
    drop(cluster);
    wait_for("the server to stop", || !running(pid));
}

/// When `postgres` ends, the script that ran it ends everything it started:
/// nothing is left holding the lifeline pipe for as long as botd lives.
#[test]
fn a_postgres_that_ends_on_its_own_leaves_nothing_of_the_watchdog_behind() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let cluster = Cluster::start(&spec).unwrap();
    let postmaster = postmaster_pid(&spec);
    let script = processes()
        .iter()
        .find(|(pid, _, _)| *pid == postmaster)
        .map(|(_, parent, _)| *parent)
        .unwrap();
    let before = descendants(script);
    assert!(before.contains(&postmaster));
    assert!(before.len() >= 2, "the script has a watcher: {before:?}");

    // Not through the lifeline: the cluster still holds it.
    kill("TERM", postmaster);
    wait_for("everything the script started to end", || {
        before.iter().all(|pid| !running(*pid))
    });
    drop(cluster);
}

/// The child of the next test: starts a cluster and waits to be killed.
#[test]
fn cluster_child() {
    let Some(root) = std::env::var_os(CHILD_ROOT) else {
        return;
    };
    let cluster = Cluster::start(&ClusterSpec::throwaway(Path::new(&root))).unwrap();
    println!("ready");
    std::thread::sleep(Duration::from_mins(5));
    drop(cluster);
}

/// Killing botd with SIGKILL, which runs no destructor, still stops the
/// server, and a throwaway cluster's directory goes with it.
#[test]
fn a_killed_server_takes_its_postgres_down_with_it() {
    if !require_postgres() {
        return;
    }
    let root: PathBuf = scratch().keep();
    let mut child: Child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cluster_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ROOT, &root)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while !lines.next().unwrap().unwrap().ends_with("ready") {}
    assert!(root.join("data/postmaster.pid").exists());
    assert!(
        !root.join("password").exists(),
        "a throwaway cluster has no password"
    );

    child.kill().unwrap();
    child.wait().unwrap();
    wait_for(
        "the orphaned postgres to stop and its directory to go",
        || !root.exists(),
    );
}

/// What a restore claims before it makes a cluster, and takes back when it
/// fails: nothing that was there before is touched.
#[test]
fn a_new_cluster_is_claimed_over_nothing_and_removed_with_what_it_made() {
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let data = spec.data_dir().to_owned();
    let staging = root.path().join("data.initdb");

    // Nothing there, or an empty directory, is claimed.
    spec.claim_new().unwrap();
    std::fs::create_dir(&data).unwrap();
    let claim = spec.claim_new().unwrap();

    // What the run made: the cluster, initdb's own directory, the password.
    std::fs::write(data.join("PG_VERSION"), "16\n").unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::write(staging.join("half"), "x").unwrap();
    std::fs::write(root.path().join("password"), "secret\n").unwrap();
    claim.remove();
    assert!(!data.exists() && !staging.exists());
    assert!(!root.path().join("password").exists());
    assert!(root.path().exists());
}

#[test]
fn a_directory_that_holds_anything_or_a_password_is_in_the_way_and_left_alone() {
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let data = spec.data_dir().to_owned();
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("mine.txt"), "not a cluster").unwrap();
    let error = spec.claim_new().unwrap_err().to_string();
    assert!(error.contains("is not empty"), "{error}");
    assert_eq!(
        std::fs::read(data.join("mine.txt")).unwrap(),
        b"not a cluster"
    );

    std::fs::remove_dir_all(&data).unwrap();
    std::fs::write(root.path().join("password"), "mine\n").unwrap();
    let error = spec.claim_new().unwrap_err().to_string();
    assert!(
        error.contains("password") && error.contains("exists"),
        "{error}"
    );
    assert_eq!(
        std::fs::read(root.path().join("password")).unwrap(),
        b"mine\n"
    );
}
