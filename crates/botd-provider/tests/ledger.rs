//! The process ledger: groups are killed whole, a killed server's groups are
//! reaped by the next one, a pid now used by another process is left alone,
//! nothing runs before it is recorded, and one folder has one owner.
//!
//! A "server" here is this test binary run again with `BOTD_LEDGER_SERVER`
//! set, filtered to the `server` test, which does nothing without it. A
//! "reaper" is the same with `BOTD_LEDGER_REAPER`, filtered to `reaper`.

#![cfg(unix)]

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_provider::{OwnedProcess, ProcessLedger, ProgramSpec, ServerInstanceId, start_time};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

const SERVER_MODE: &str = "BOTD_LEDGER_SERVER";
const REAPER_MODE: &str = "BOTD_LEDGER_REAPER";
/// A leader that starts a grandchild in its group, prints its pid, and waits.
const LEADER: &str = "sleep 600 & echo $!; wait";

/// Whether `pid` names a live process. A zombie is not live.
fn alive(pid: i32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

fn wait_dead(pid: i32) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn kill_group(pgid: i32) {
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pgid}")])
        .stderr(Stdio::null())
        .status();
}

/// Kills the groups it holds when dropped, so a failing test leaves
/// nothing running.
#[derive(Default)]
struct Groups(Vec<i32>);

impl Groups {
    /// Drops a group that is known to be gone, so its id is never signalled
    /// once it may be reused.
    fn forget(&mut self, pgid: u32) {
        let pgid = i32::try_from(pgid).unwrap();
        self.0.retain(|&g| g != pgid);
    }
}

impl Drop for Groups {
    fn drop(&mut self) {
        for &pgid in &self.0 {
            kill_group(pgid);
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn shell(script: &str) -> ProgramSpec {
    ProgramSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: std::env::temp_dir(),
        env: std::env::vars_os().collect::<Vec<(OsString, OsString)>>(),
        stderr: botd_provider::Stderr::Discarded,
        thread: None,
    }
}

async fn read_line(owned: &mut OwnedProcess) -> String {
    let stdout = owned.child_mut().stdout.as_mut().unwrap();
    let mut line = String::new();
    tokio::io::BufReader::new(stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    line.trim().to_owned()
}

/// Spawns `LEADER` through the ledger and returns the leader's and the
/// grandchild's pids.
async fn spawn_leader(ledger: &Arc<ProcessLedger>) -> (OwnedProcess, i32, i32) {
    let mut owned = ledger.spawn(shell(LEADER)).await.unwrap();
    let grandchild = read_line(&mut owned).await.parse().unwrap();
    let leader = owned.entry().pid;
    (owned, leader, grandchild)
}

/// The child "server": spawns a leader through the ledger at the given
/// folder, prints both pids, and waits to be killed.
#[test]
fn server() {
    let Some(dir) = std::env::var_os(SERVER_MODE) else {
        return;
    };
    runtime().block_on(async {
        let ledger = ProcessLedger::open(Path::new(&dir), ServerInstanceId::random()).unwrap();
        let (owned, leader, grandchild) = spawn_leader(&ledger).await;
        println!("pids {leader} {grandchild}");
        tokio::time::sleep(Duration::from_secs(600)).await;
        drop(owned);
    });
}

/// The child "reaper": reaps the folder as a new server and prints what
/// it did.
#[test]
fn reaper() {
    let Some(dir) = std::env::var_os(REAPER_MODE) else {
        return;
    };
    let reaped = ProcessLedger::open(Path::new(&dir), ServerInstanceId::random())
        .unwrap()
        .reap()
        .unwrap();
    println!(
        "reaped {} {} {}",
        reaped.killed.len(),
        reaped.reused.len(),
        reaped.gone.len()
    );
}

/// Runs this binary as `mode`, with `tz` as its time zone, and returns the
/// rest of the first line that starts with `marker`. The child is left
/// running, in `groups` until the caller has waited for it.
fn run_child(
    mode: &str,
    dir: &Path,
    tz: &str,
    marker: &str,
    groups: &mut Groups,
) -> (std::process::Child, String) {
    let test = if mode == SERVER_MODE {
        "server"
    } else {
        "reaper"
    };
    #[expect(
        clippy::zombie_processes,
        reason = "returned to the caller, which waits; the group guard kills it on a failure"
    )]
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(mode, dir)
        .env("TZ", tz)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    groups.0.push(i32::try_from(child.id()).unwrap());
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(stdout.read_line(&mut line).unwrap(), 0, "{test} exited");
        // libtest may have written `test server ... ` on the same line.
        if let Some((_, rest)) = line.trim().split_once(marker) {
            return (child, rest.to_owned());
        }
    }
}

/// Runs a server under `tz` that leaves a leader and a grandchild, kills it
/// with SIGKILL, and returns their pids.
fn killed_server(dir: &Path, tz: &str, groups: &mut Groups) -> (i32, i32) {
    let (mut child, rest) = run_child(SERVER_MODE, dir, tz, "pids ", groups);
    let (a, b) = rest.split_once(' ').unwrap();
    let pids: (i32, i32) = (a.parse().unwrap(), b.parse().unwrap());
    groups.0.push(pids.0);
    child.kill().unwrap();
    child.wait().unwrap();
    groups.forget(child.id());
    pids
}

fn write_entry(dir: &Path, name: &str, pid: i32, start_time: &str) -> serde_json::Value {
    let entry = serde_json::json!({
        "pid": pid,
        "pgid": pid,
        "start_time": start_time,
        "server": "00000000-0000-4000-8000-000000000001",
        "program": "claude",
    });
    std::fs::write(dir.join(name), serde_json::to_vec(&entry).unwrap()).unwrap();
    entry
}

/// A program started for a thread knows it is an agent: it is told so by the
/// environment, whatever the provider.
#[test]
fn a_program_for_a_thread_carries_the_agent_marker_and_others_do_not() {
    let dir = tempfile::tempdir().unwrap();
    runtime().block_on(async {
        let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
        let mut spec = shell("echo \"marker=${BOTD_AGENT-unset}\"");
        spec.env
            .retain(|(name, _)| name != botd_provider::AGENT_MARKER);
        let mut plain = ledger.spawn(spec.clone()).await.unwrap();
        assert_eq!(read_line(&mut plain).await, "marker=unset");
        spec.thread = Some(botd_provider::domain::ThreadId::from_u128(1));
        let mut agent = ledger.spawn(spec).await.unwrap();
        assert_eq!(read_line(&mut agent).await, "marker=1");
    });
}

#[test]
fn closing_a_process_kills_its_whole_group_and_removes_its_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    runtime().block_on(async {
        let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
        let (owned, leader, grandchild) = spawn_leader(&ledger).await;
        groups.0.push(leader);
        let entries = ledger.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pid, leader);
        assert_eq!(entries[0].pgid, leader);
        assert_eq!(Some(&entries[0].start_time), start_time(leader).as_ref());
        assert!(alive(grandchild));
        owned.terminate(Duration::from_millis(100)).await;
        assert!(wait_dead(grandchild), "the grandchild outlived its group");
        assert!(wait_dead(leader));
        assert_eq!(ledger.entries().unwrap(), vec![]);
    });
}

/// The program's first act is to look for its own entry, and finds it; and
/// the line the server writes next reaches it whole, so the gate took only
/// its own line.
#[test]
fn a_program_runs_only_once_its_entry_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    runtime().block_on(async {
        let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
        let script = format!(
            "for f in '{}'/*-$$.json; do [ -e \"$f\" ] && echo recorded || echo unrecorded; done; \
             read -r line; echo \"got $line\"",
            dir.path().display()
        );
        let mut owned = ledger.spawn(shell(&script)).await.unwrap();
        groups.0.push(owned.entry().pgid);
        assert_eq!(read_line(&mut owned).await, "recorded");
        let stdin = owned.child_mut().stdin.as_mut().unwrap();
        stdin.write_all(b"hello\n").await.unwrap();
        stdin.flush().await.unwrap();
        assert_eq!(read_line(&mut owned).await, "got hello");
        owned.terminate(Duration::from_millis(100)).await;
    });
}

#[test]
fn a_killed_servers_groups_are_reaped_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    let (leader, grandchild) = killed_server(dir.path(), "UTC0", &mut groups);
    assert!(
        alive(leader) && alive(grandchild),
        "the server's group died with it"
    );
    assert_eq!(ProcessLedger::read_entries(dir.path()).unwrap().len(), 1);

    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let reaped = ledger.reap().unwrap();
    assert_eq!(reaped.killed.len(), 1, "{reaped:?}");
    assert!(wait_dead(leader));
    assert!(wait_dead(grandchild), "the grandchild outlived the reap");
    assert_eq!(ledger.entries().unwrap(), vec![]);
}

/// A server started in one time zone and the next in another agree on
/// the start time, so the orphan is killed.
#[test]
fn a_restart_in_another_time_zone_still_reaps() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    let (leader, grandchild) = killed_server(dir.path(), "Pacific/Kiritimati", &mut groups);
    let (mut reaper, counts) = run_child(
        REAPER_MODE,
        dir.path(),
        "Etc/GMT+12",
        "reaped ",
        &mut groups,
    );
    reaper.wait().unwrap();
    groups.forget(reaper.id());
    assert_eq!(counts, "1 0 0", "killed, reused, gone");
    assert!(wait_dead(leader));
    assert!(wait_dead(grandchild));
}

#[test]
fn a_group_whose_leader_died_is_still_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    let (leader, grandchild) = killed_server(dir.path(), "UTC0", &mut groups);
    // The leader dies on its own; the grandchild keeps the group alive.
    Command::new("kill")
        .args(["-KILL", &leader.to_string()])
        .status()
        .unwrap();
    assert!(wait_dead(leader));
    assert!(alive(grandchild));

    let reaped = ProcessLedger::open(dir.path(), ServerInstanceId::random())
        .unwrap()
        .reap()
        .unwrap();
    assert_eq!(reaped.killed.len(), 1, "{reaped:?}");
    assert!(wait_dead(grandchild), "the orphaned group member survived");
}

#[test]
fn a_pid_reused_by_another_process_is_not_killed() {
    let dir = tempfile::tempdir().unwrap();
    // An unrelated process leading its own group, as a reused pid would.
    let mut unrelated = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(unrelated.id()).unwrap();
    let _groups = Groups(vec![pid]);
    let left_behind = write_entry(
        dir.path(),
        &format!("old-{pid}.json"),
        pid,
        "utc:Thu Jan  1 00:00:00 1970",
    );

    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let reaped = ledger.reap().unwrap();
    assert_eq!(reaped.reused.len(), 1, "{reaped:?}");
    assert_eq!(
        serde_json::to_value(&reaped.reused[0]).unwrap(),
        left_behind
    );
    assert_eq!(reaped.killed, vec![]);
    assert!(alive(pid), "an unrelated process was killed");
    assert_eq!(ledger.entries().unwrap(), vec![]);
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
}

#[test]
fn an_entry_whose_group_is_gone_is_removed_quietly() {
    let dir = tempfile::tempdir().unwrap();
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = i32::try_from(gone.id()).unwrap();
    gone.wait().unwrap();
    write_entry(dir.path(), &format!("old-{pid}.json"), pid, "utc:x");
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let reaped = ledger.reap().unwrap();
    assert_eq!(reaped.gone.len(), 1, "{reaped:?}");
    assert_eq!(ledger.entries().unwrap(), vec![]);
}

/// One unreadable entry does not stop the reap: it is set aside and
/// reported, and the readable entries are reaped.
#[test]
fn an_unreadable_entry_is_set_aside_and_the_rest_are_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let mut groups = Groups::default();
    let (leader, grandchild) = killed_server(dir.path(), "UTC0", &mut groups);
    let junk = dir.path().join("junk.json");
    std::fs::write(&junk, b"{\"pid\": 1").unwrap();

    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let reaped = ledger.reap().unwrap();
    assert_eq!(reaped.unreadable, vec![junk.clone()]);
    assert_eq!(reaped.killed.len(), 1, "{reaped:?}");
    assert!(wait_dead(leader) && wait_dead(grandchild));
    assert!(!junk.exists());
    assert!(dir.path().join("junk.json.unreadable").exists());
    // Set aside, it is not reported again.
    assert_eq!(ledger.reap().unwrap(), botd_provider::Reaped::default());
}

/// A crash between writing an entry and renaming it leaves a `.tmp` file.
/// A complete one is reaped like an entry; a partial one is removed.
#[test]
fn an_entry_a_crash_left_unrenamed_is_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i32::try_from(held.id()).unwrap();
    let _groups = Groups(vec![pid]);
    let start = serde_json::to_value(start_time(pid).unwrap()).unwrap();
    // After a real crash the dead server's children belong to init, which
    // collects them as they die. Here the leader is this test's child, and
    // on Linux an uncollected child keeps its group alive, so something has
    // to collect it while the reap waits for the group to go.
    let collector = std::thread::spawn(move || held.wait());
    write_entry(
        dir.path(),
        &format!("old-{pid}.tmp"),
        pid,
        start.as_str().unwrap(),
    );
    let partial = dir.path().join("old-1.tmp");
    std::fs::write(&partial, b"{\"pid\":").unwrap();

    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let reaped = ledger.reap().unwrap();
    assert_eq!(reaped.killed.len(), 1, "{reaped:?}");
    assert_eq!(reaped.unreadable, vec![partial.clone()]);
    collector.join().unwrap().unwrap();
    assert!(!alive(pid));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "only the lock is left"
    );
}

/// Two live owners would reap each other's groups.
#[test]
fn a_ledger_folder_has_one_live_owner() {
    let dir = tempfile::tempdir().unwrap();
    let first = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let second = ProcessLedger::open(dir.path(), ServerInstanceId::random());
    assert_eq!(
        second.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::ResourceBusy)
    );
    drop(first);
    // Another test thread forking a child holds a copy of the lock until
    // the child's exec closes it, so the release can take a moment here. A
    // server that died holds nothing.
    let until = Instant::now() + Duration::from_secs(2);
    let again = loop {
        let again = ProcessLedger::open(dir.path(), ServerInstanceId::random());
        if again.is_ok() || Instant::now() > until {
            break again;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(again.is_ok(), "{:?}", again.err());
}

/// What `spec` writes to stdout before it exits.
async fn output(ledger: &Arc<ProcessLedger>, spec: ProgramSpec) -> (String, OwnedProcess) {
    let mut owned = ledger.spawn(spec).await.unwrap();
    let mut out = String::new();
    tokio::io::AsyncReadExt::read_to_string(owned.child_mut().stdout.as_mut().unwrap(), &mut out)
        .await
        .unwrap();
    owned.child_mut().wait().await.unwrap();
    (out, owned)
}

fn env_of(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(n, v)| ((*n).into(), (*v).into()))
        .collect()
}

/// The gate's shell adds nothing to the program's environment, and leaves
/// the caller's own values of the names a shell sets.
#[test]
fn the_program_gets_exactly_the_environment_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let env = |pairs: &[(&str, &str)]| ProgramSpec {
        program: "/usr/bin/env".into(),
        args: vec![],
        cwd: dir.path().to_owned(),
        env: env_of(pairs),
        stderr: botd_provider::Stderr::Kept,
        thread: None,
    };
    runtime().block_on(async {
        let (out, _) = output(&ledger, env(&[("A", "1")])).await;
        assert_eq!(out, "A=1\n");
        let given = [("A", "1"), ("PWD", "/nowhere"), ("SHLVL", "7")];
        let (out, _) = output(&ledger, env(&given)).await;
        let mut lines: Vec<_> = out.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["A=1", "PWD=/nowhere", "SHLVL=7"]);
    });
}

/// A program that is not an absolute path to an executable file is
/// refused with a reason, before anything starts.
#[test]
fn a_program_the_gate_would_not_run_is_refused_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let not_executable = dir.path().join("script");
    std::fs::write(&not_executable, "echo hi\n").unwrap();
    let spec = |program: &Path| ProgramSpec {
        program: program.to_owned(),
        args: vec![],
        cwd: dir.path().to_owned(),
        env: vec![],
        stderr: botd_provider::Stderr::Kept,
        thread: None,
    };
    runtime().block_on(async {
        for (program, kind, says) in [
            ("sh", std::io::ErrorKind::InvalidInput, "absolute path"),
            ("-c", std::io::ErrorKind::InvalidInput, "absolute path"),
            (
                "/no/such/program",
                std::io::ErrorKind::NotFound,
                "cannot be found",
            ),
            ("/tmp/a=b", std::io::ErrorKind::InvalidInput, "`=`"),
        ] {
            let Err(e) = ledger.spawn(spec(Path::new(program))).await else {
                panic!("{program} started");
            };
            assert_eq!(e.kind(), kind, "{program}: {e}");
            assert!(e.to_string().contains(says), "{program}: {e}");
        }
        let Err(e) = ledger.spawn(spec(&not_executable)).await else {
            panic!("a file that is not executable started");
        };
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
    });
    assert_eq!(ledger.entries().unwrap(), vec![]);
}

/// What a provider says on stderr when it cannot start is kept for the
/// adapter, and a process that writes a lot of it never waits on the pipe.
#[test]
fn stderr_is_kept_and_never_blocks_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let mut spec = shell("head -c 1000000 /dev/zero >&2; echo 'please sign in' >&2; echo done");
    spec.stderr = botd_provider::Stderr::Kept;
    runtime().block_on(async {
        let (out, owned) = tokio::time::timeout(Duration::from_secs(20), output(&ledger, spec))
            .await
            .expect("the process waited on its stderr");
        assert_eq!(out, "done\n");
        // The drain may still be catching up with the last write.
        let until = Instant::now() + Duration::from_secs(5);
        while !owned.stderr().ends_with("please sign in\n") {
            assert!(Instant::now() < until, "{:?}", owned.stderr().len());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(owned.stderr().len(), botd_provider::STDERR_KEPT);
    });
}

/// Set-aside entries do not pile up: a reap keeps the newest sixteen.
#[test]
fn unreadable_entries_set_aside_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..20 {
        std::fs::write(dir.path().join(format!("junk{n}.json")), b"{").unwrap();
    }
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    assert_eq!(ledger.reap().unwrap().unreadable.len(), 20);
    let aside = std::fs::read_dir(dir.path())
        .unwrap()
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "unreadable")
        })
        .count();
    assert_eq!(aside, 16);
}
