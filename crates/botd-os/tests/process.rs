//! Job objects end their processes with them.
#![cfg(windows)]

use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn sleeper(flags: u32) -> std::process::Child {
    Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
        .creation_flags(flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn gone_within(pid: u32, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while botd_os::process::runs(pid) {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[test]
fn a_suspended_process_runs_once_assigned_and_resumed_and_ends_with_its_job() {
    let job = botd_os::process::Job::new().unwrap();
    let mut child = sleeper(botd_os::process::SUSPENDED);
    let pid = child.id();
    job.assign(child.as_raw_handle()).unwrap();
    botd_os::process::resume(pid).unwrap();
    assert!(job.contains(pid));
    assert!(!job.contains(std::process::id()));
    assert_eq!(job.active().unwrap(), 1);
    assert!(botd_os::process::start_time(pid).is_some());
    drop(job);
    assert!(
        gone_within(pid, Duration::from_secs(10)),
        "the job's process outlived it"
    );
    let _ = child.wait();
    assert!(botd_os::process::start_time(pid).is_none());
}

#[test]
fn terminate_ends_the_processes_and_keeps_the_job() {
    let job = botd_os::process::Job::new().unwrap();
    let mut child = sleeper(0);
    job.assign(child.as_raw_handle()).unwrap();
    job.terminate().unwrap();
    let _ = child.wait();
    assert!(gone_within(child.id(), Duration::from_secs(10)));
    assert_eq!(job.active().unwrap(), 0);
}
