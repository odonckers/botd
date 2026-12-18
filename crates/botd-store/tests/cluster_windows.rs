//! The managed PostgreSQL cluster on Windows: made once, started by
//! `pg_ctl` on a loopback port only, logged in to with a password, stopped
//! on request, and ended with botd's job when botd dies.
//!
//! These need PostgreSQL 16 or newer. Without it the tests say so and pass,
//! unless `CI` is set: there a missing PostgreSQL is a failure.

#![cfg(windows)]

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use botd_store::testing::require_postgres;
use botd_store::{Cluster, ClusterSpec, Target};

const CHILD_ROOT: &str = "BOTD_TEST_CLUSTER_CHILD";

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

/// The first line of `postmaster.pid`.
fn postmaster_pid(spec: &ClusterSpec) -> u32 {
    let text = std::fs::read_to_string(spec.data_dir().join("postmaster.pid")).unwrap();
    text.lines().next().unwrap().trim().parse().unwrap()
}

#[test]
fn a_cluster_is_made_once_listens_on_loopback_only_and_keeps_its_data() {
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
    let listen: String = client
        .query_one("SHOW listen_addresses", &[])
        .unwrap()
        .get(0);
    assert_eq!(listen, "127.0.0.1", "loopback only");
    drop(client);
    let pid = postmaster_pid(&spec);
    cluster.stop().unwrap();
    assert!(
        !botd_os::process::runs(pid),
        "stop waits until the server is gone"
    );

    let cluster = Cluster::start(&spec).unwrap();
    let mut client = cluster.target().connect().unwrap();
    let n: i32 = client.query_one("SELECT n FROM kept", &[]).unwrap().get(0);
    assert_eq!(n, 7);
    drop(client);
    cluster.stop().unwrap();
}

#[test]
fn logging_in_takes_the_password_in_the_file_beside_the_cluster() {
    if !require_postgres() {
        return;
    }
    let root = scratch();
    let spec = ClusterSpec::in_dir(root.path());
    let cluster = Cluster::start(&spec).unwrap();
    let password = std::fs::read_to_string(root.path().join("password")).unwrap();
    assert_eq!(password.trim().len(), 64, "long and random");

    let url = cluster.target().url();
    assert!(!url.contains(password.trim()), "{url}");
    let without = Target::from_url(&url).unwrap();
    let error = without
        .connect()
        .err()
        .expect("no login without the password");
    assert!(
        format!("{error:?}").contains("password missing"),
        "{error:?}"
    );
    cluster.stop().unwrap();
}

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
    wait_for("the server to stop", || !botd_os::process::runs(pid));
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

/// Killing botd, which runs no destructor, still ends the server: it runs
/// in botd's job.
#[test]
fn a_killed_server_takes_its_postgres_down_with_it() {
    if !require_postgres() {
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
        .env(CHILD_ROOT, root.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while !lines.next().unwrap().unwrap().ends_with("ready") {}
    let pid = postmaster_pid(&ClusterSpec::throwaway(root.path()));
    assert!(botd_os::process::runs(pid));

    child.kill().unwrap();
    child.wait().unwrap();
    wait_for("the orphaned postgres to stop", || {
        !botd_os::process::runs(pid)
    });
}
