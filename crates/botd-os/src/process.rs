//! Processes on Windows: job objects and the calls that go with them.
//!
//! A [`Job`] is the Windows counterpart of a process group a server owns.
//! A process assigned to it brings every process it starts later, and none
//! can leave. When the last handle to the job closes, because the job was
//! dropped or because the server exited in any way, the system ends every
//! process in it.
//!
//! To be sure a program starts nothing outside its job, start it with
//! [`SUSPENDED`] in its creation flags, [`Job::assign`] it, and only then
//! [`resume`] it.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::RawHandle;
use std::ptr;

use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, DETACHED_PROCESS,
    GetExitCodeProcess, GetProcessTimes, OpenProcess, OpenThread,
    PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, THREAD_SUSPEND_RESUME,
};

use crate::win::{Owned, size_u32};

/// The creation flag that starts a process with its first thread stopped.
pub const SUSPENDED: u32 = CREATE_SUSPENDED;

/// The creation flags of a server started in the background: no console,
/// and not in the starting console's process group, so its Ctrl-C does not
/// reach it.
pub const DETACHED: u32 = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;

/// A job object whose processes end when it is dropped.
pub struct Job(Owned);

impl Job {
    /// An unnamed job that ends its processes when its last handle closes.
    pub fn new() -> io::Result<Self> {
        // SAFETY: no attributes and no name make an unnamed job; the handle
        // goes straight into `Owned`.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(Owned(handle));
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure is the size the information class names.
        let ok = unsafe {
            SetInformationJobObject(
                job.0.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// Puts a process in the job. `process` is the handle of a live
    /// process, such as a child's; a stale one fails.
    // A handle is an index the kernel checks, never memory this reads.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn assign(&self, process: RawHandle) -> io::Result<()> {
        // SAFETY: the job handle is live; a bad process handle makes the
        // call fail, not misbehave.
        if unsafe { AssignProcessToJobObject(self.0.0, process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether the process `pid` is in the job. False when it cannot be
    /// opened, as when it has exited.
    pub fn contains(&self, pid: u32) -> bool {
        let Some(process) = open(pid) else {
            return false;
        };
        let mut inside = 0;
        // SAFETY: both handles are live for the call.
        let ok = unsafe { IsProcessInJob(process.0, self.0.0, &raw mut inside) };
        ok != 0 && inside != 0
    }

    /// How many processes in the job still run.
    pub fn active(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the structure is the size the information class names.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_u32::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Ends every process in the job. The job stays open.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the job handle is live.
        if unsafe { TerminateJobObject(self.0.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Opens `pid` to query it.
fn open(pid: u32) -> Option<Owned> {
    // SAFETY: the handle goes straight into `Owned`.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    (!handle.is_null()).then(|| Owned(handle))
}

/// Starts every thread of a process started with [`SUSPENDED`].
pub fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: the snapshot handle goes straight into `Owned`.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = Owned(snapshot);
    let mut entry = THREADENTRY32 {
        dwSize: size_u32::<THREADENTRY32>(),
        ..THREADENTRY32::default()
    };
    let mut resumed = 0;
    // SAFETY: `entry.dwSize` is set, as the walk requires.
    let mut more = unsafe { Thread32First(snapshot.0, &raw mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: the thread handle goes straight into `Owned`.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if thread.is_null() {
                return Err(io::Error::last_os_error());
            }
            let thread = Owned(thread);
            // SAFETY: the thread handle is live.
            if unsafe { ResumeThread(thread.0) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            resumed += 1;
        }
        // SAFETY: as for the first entry.
        more = unsafe { Thread32Next(snapshot.0, &raw mut entry) } != 0;
    }
    if resumed == 0 {
        return Err(io::Error::other(format!(
            "process {pid} has no thread to resume"
        )));
    }
    Ok(())
}

/// When `pid` was created, in 100-nanosecond ticks since 1601 UTC, or
/// `None` when it is not running.
pub fn start_time(pid: u32) -> Option<u64> {
    let process = open(pid)?;
    if !runs_handle(process.0) {
        return None;
    }
    let mut created = FILETIME::default();
    let mut other = [FILETIME::default(); 3];
    let [exited, kernel, user] = &mut other;
    // SAFETY: the handle is live and every out pointer is valid.
    let ok = unsafe {
        GetProcessTimes(
            process.0,
            &raw mut created,
            ptr::from_mut(exited),
            ptr::from_mut(kernel),
            ptr::from_mut(user),
        )
    };
    (ok != 0).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Whether a process with this id runs.
pub fn runs(pid: u32) -> bool {
    open(pid).is_some_and(|p| runs_handle(p.0))
}

fn runs_handle(process: HANDLE) -> bool {
    let mut code = 0u32;
    // SAFETY: the handle is live.
    let ok = unsafe { GetExitCodeProcess(process, &raw mut code) };
    #[allow(clippy::cast_sign_loss)]
    let still = STILL_ACTIVE as u32;
    ok != 0 && code == still
}

/// The environment a new logon of this user gets, from the registry, with
/// nothing of this process's. A server started in the background takes it,
/// as one started at logon would.
pub fn login_environment() -> io::Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    crate::win::login_environment()
}

/// Stops this process's standard handles passing to every process it
/// starts from now on. A child still gets them as its own standard
/// handles when asked, as Rust passes a copy. A server started in the
/// background then holds no pipe that its starter's reader waits on.
pub fn keep_std_handles() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle takes any of the three constants.
        let handle = unsafe { GetStdHandle(which) };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is this process's own, and a failure
            // leaves it as it was.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}
