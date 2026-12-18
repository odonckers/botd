//! The terminal a program was started from.

use std::io::{self, BufRead as _};

/// Reads one line from standard input, a terminal, without echoing it, as
/// for a token. Echo comes back on however the read ends.
pub fn read_line_quietly() -> io::Result<String> {
    let stdin = io::stdin();
    let quiet = Quiet::new(&stdin)?;
    let mut text = String::new();
    let read = stdin.lock().read_line(&mut text);
    drop(quiet);
    read.map(|_| text)
}

/// Lets a server started in the background outlive the terminal or
/// console it came from.
///
/// - On Unix, when standard input is not a terminal, as when a client
///   starts the server, it leaves the terminal's session, so closing that
///   terminal does not end it. Under a service manager it already leads
///   its own session, and this fails harmlessly.
/// - On Windows, when no other process shares its console, as when Task
///   Scheduler or Explorer started it, it lets the console go, which closes
///   the window. Started from a shell, it shares the shell's console and
///   keeps it.
pub fn leave_terminal() {
    #[cfg(unix)]
    if !io::IsTerminal::is_terminal(&io::stdin()) {
        let _ = rustix::process::setsid();
    }
    #[cfg(windows)]
    windows::leave_own_console();
}

#[cfg(unix)]
struct Quiet<'a> {
    stdin: &'a io::Stdin,
    before: rustix::termios::Termios,
}

#[cfg(unix)]
impl<'a> Quiet<'a> {
    fn new(stdin: &'a io::Stdin) -> io::Result<Self> {
        use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
        let before = tcgetattr(stdin)?;
        let mut quiet = before.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        tcsetattr(stdin, OptionalActions::Now, &quiet)?;
        Ok(Self { stdin, before })
    }
}

#[cfg(unix)]
impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        let _ = rustix::termios::tcsetattr(
            self.stdin,
            rustix::termios::OptionalActions::Now,
            &self.before,
        );
    }
}

#[cfg(windows)]
use windows::Quiet;

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use std::io;
    use std::os::windows::io::AsRawHandle as _;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_ECHO_INPUT, FreeConsole, GetConsoleMode, GetConsoleProcessList,
        SetConsoleMode,
    };

    pub(super) struct Quiet {
        handle: HANDLE,
        before: CONSOLE_MODE,
    }

    impl Quiet {
        pub(super) fn new(stdin: &io::Stdin) -> io::Result<Self> {
            let handle: HANDLE = stdin.as_raw_handle();
            let mut before: CONSOLE_MODE = 0;
            // SAFETY: `handle` is this process's standard input, open for
            // the life of the process; `before` is a valid out pointer.
            if unsafe { GetConsoleMode(handle, &raw mut before) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: as above.
            if unsafe { SetConsoleMode(handle, before & !ENABLE_ECHO_INPUT) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle, before })
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            // SAFETY: the handle is still standard input; the mode is the
            // one it had.
            unsafe { SetConsoleMode(self.handle, self.before) };
        }
    }

    pub(super) fn leave_own_console() {
        let mut ids = [0u32; 2];
        // SAFETY: the buffer holds the two ids the call is told it may
        // write.
        let attached = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) };
        if attached == 1 {
            // SAFETY: no arguments; detaching from a console has no
            // preconditions. Writes to the old standard handles then fail
            // quietly.
            unsafe { FreeConsole() };
        }
    }
}
