//! The managed PostgreSQL cluster: made once, started on a Unix socket only,
//! stopped on request, and stopped by itself when botd dies.
//!
//! These need PostgreSQL 16 or newer on `PATH`, and a user that is not root,
//! because `initdb` refuses root. Without either the tests say so and pass,
//! unless `CI` is set: there a missing PostgreSQL is a failure.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use botd_store::{Cluster, ClusterSpec};

const CHILD_ROOT: &str = "BOTD_TEST_CLUSTER_CHILD";

fn runnable() -> bool {
    if rustix::process::getuid().is_root() {
        eprintln!("skipped: initdb refuses to run as root");
        return false;
    }
    if !Cluster::installed(None) {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI needs PostgreSQL on PATH"
        );
        eprintln!("skipped: PostgreSQL is not on PATH");
        return false;
    }
    true
}

fn spec(root: &Path) -> ClusterSpec {
    ClusterSpec {
        data_dir: root.join("data"),
        socket_dir: root.join("s"),
        bin_dir: None,
        log: root.join("postgres.log"),
        throwaway: Some(root.to_owned()),
    }
}

/// A scratch directory short enough for a socket path, which `tempdir` under
/// a long `TMPDIR` might not be.
fn scratch() -> PathBuf {
    let root = std::env::temp_dir().join(format!("botd-c-{}", uuid_like()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn uuid_like() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!("{:x}{:x}", std::process::id(), nanos)
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_cluster_is_made_once_serves_a_socket_only_and_keeps_its_data() {
    if !runnable() {
        return;
    }
    let root = scratch();
    let mut spec = spec(&root);
    // Keep the directory when the cluster stops, to start it again.
    spec.throwaway = None;

    let cluster = Cluster::start(&spec).unwrap();
    let mut client = cluster.target().connect().unwrap();
    client
        .batch_execute("CREATE TABLE kept (n int); INSERT INTO kept VALUES (7)")
        .unwrap();
    let listening: String = client
        .query_one("SHOW listen_addresses", &[])
        .unwrap()
        .get(0);
    assert_eq!(listening, "", "no TCP listener");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&spec.socket_dir), 0o700);
    assert_eq!(mode(&spec.socket_dir.join(".s.PGSQL.5432")), 0o700);
    assert_eq!(mode(&spec.data_dir), 0o700);
    drop(client);
    let socket = spec.socket_dir.join(".s.PGSQL.5432");
    cluster.stop().unwrap();
    assert!(
        !socket.exists() && !spec.data_dir.join("postmaster.pid").exists(),
        "stop waits until the server is gone"
    );

    // The second start finds the cluster and the database made by the first.
    let version = std::fs::metadata(spec.data_dir.join("PG_VERSION"))
        .unwrap()
        .modified()
        .unwrap();
    let cluster = Cluster::start(&spec).unwrap();
    assert_eq!(
        std::fs::metadata(spec.data_dir.join("PG_VERSION"))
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
    std::fs::remove_dir_all(root).unwrap();
}

/// A server that was killed and left its `postgres` running: the next start
/// stops that one and starts its own.
#[test]
fn a_postgres_left_running_by_a_dead_server_is_stopped_by_the_next_start() {
    if !runnable() {
        return;
    }
    let root = scratch();
    let mut spec = spec(&root);
    spec.throwaway = None;
    Cluster::start(&spec).unwrap().stop().unwrap();

    // The orphan: a postgres on the same directory that nothing watches.
    let postgres = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("postgres"))
        .find(|p| p.is_file())
        .unwrap();
    let orphan = Command::new(postgres)
        .arg("-D")
        .arg(&spec.data_dir)
        .args(["-c", "listen_addresses="])
        .arg("-c")
        .arg(format!(
            "unix_socket_directories={}",
            spec.socket_dir.display()
        ))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let socket = spec.socket_dir.join(".s.PGSQL.5432");
    wait_for("the orphan's socket", || socket.exists());
    let pid = std::fs::read_to_string(spec.data_dir.join("postmaster.pid")).unwrap();
    let pid: i32 = pid.lines().next().unwrap().parse().unwrap();
    assert_eq!(pid, i32::try_from(orphan.id()).unwrap());

    let cluster = Cluster::start(&spec).unwrap();
    let mut client = cluster.target().connect().unwrap();
    client.batch_execute("SELECT 1").unwrap();
    let now: i32 = client
        .query_one(
            "SELECT pg_postmaster_start_time() > now() - interval '30 seconds'",
            &[],
        )
        .map(|r| i32::from(r.get::<_, bool>(0)))
        .unwrap();
    assert_eq!(now, 1, "this is a fresh server, not the orphan");
    drop(client);
    cluster.stop().unwrap();
    let mut orphan = orphan;
    assert!(
        orphan.wait().unwrap().success(),
        "the orphan shut down cleanly"
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// The child of the next test: starts a cluster and waits to be killed.
#[test]
fn cluster_child() {
    let Some(root) = std::env::var_os(CHILD_ROOT) else {
        return;
    };
    let cluster = Cluster::start(&spec(Path::new(&root))).unwrap();
    println!("ready");
    std::thread::sleep(Duration::from_mins(5));
    drop(cluster);
}

/// Killing botd with SIGKILL, which runs no destructor, still stops the
/// server, and a throwaway cluster's directory goes with it.
#[test]
fn a_killed_server_takes_its_postgres_down_with_it() {
    if !runnable() {
        return;
    }
    let root = scratch();
    let mut child = Command::new(std::env::current_exe().unwrap())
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

    child.kill().unwrap();
    child.wait().unwrap();
    wait_for(
        "the orphaned postgres to stop and its directory to go",
        || !root.exists(),
    );
}
