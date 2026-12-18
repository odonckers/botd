//! Starting a local server when none answers on the socket.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::{
    ffi::OsStr,
    io::Read,
    os::unix::ffi::{OsStrExt, OsStringExt},
    time::Duration,
};

/// How to start a local server in the background.
#[derive(Clone, Debug)]
pub struct AutoStart {
    /// The server executable, usually the `botd` installed beside the client.
    pub program: PathBuf,
    /// Its arguments, usually none: `botd` with no arguments serves.
    pub args: Vec<OsString>,
    /// The only variables passed on besides what the login shell sets, such
    /// as the `XDG_*` directories that place the socket.
    pub env: Vec<(OsString, OsString)>,
    /// Where the server's standard error goes. Discarded when `None`.
    pub log: Option<PathBuf>,
}

/// The variables a login shell needs to find the user's profile.
#[cfg(unix)]
const BASICS: &[&str] = &["HOME", "USER", "LOGNAME", "SHELL"];

/// How long a login shell has to print its environment.
#[cfg(unix)]
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Printed before the environment, so what a profile prints is skipped.
#[cfg(unix)]
const MARKER: &str = "--botd-environment--";

impl AutoStart {
    /// Starts the server with no standard input or output, in the working
    /// folder `/`, and with the environment of the user's login shell
    /// rather than this process's, plus only [`env`](Self::env). The login
    /// shell is run only to print its environment, so any shell works. The
    /// server leaves this terminal's session itself when its standard input
    /// is not a terminal. It is not waited for.
    ///
    /// On Windows the environment is the one a new logon gets, from the
    /// registry, the working folder is the user's home, and the server
    /// starts with no console of its own and outside this console's group.
    pub(crate) fn spawn(&self) -> io::Result<()> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .env_clear()
            .envs(login_environment())
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        #[cfg(unix)]
        command.current_dir("/");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // Windows passes every inheritable handle on, and the server
            // would hold this process's output pipe open for its life.
            botd_os::process::keep_std_handles();
            command
                .current_dir(botd_config::home_dir().unwrap_or_else(std::env::temp_dir))
                .creation_flags(botd_os::process::DETACHED);
        }
        match &self.log {
            Some(log) => {
                if let Some(dir) = log.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log)?;
                command.stderr(file);
            }
            None => {
                command.stderr(Stdio::null());
            }
        }
        let mut child = command.spawn()?;
        // Reaped here when it exits while this process lives on.
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// The environment a new logon of the user gets. When the system cannot
/// say, this process's own, without any `BOTD_*` variable.
#[cfg(windows)]
fn login_environment() -> Vec<(OsString, OsString)> {
    botd_os::process::login_environment().unwrap_or_else(|_| {
        std::env::vars_os()
            .filter(|(k, _)| {
                !k.to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("BOTD_")
            })
            .collect()
    })
}

/// The environment of the user's login shell, from `$SHELL` or else
/// `/bin/sh`. When neither prints one, only [`BASICS`] from this process.
#[cfg(unix)]
fn login_environment() -> Vec<(OsString, OsString)> {
    let basics: Vec<(OsString, OsString)> = BASICS
        .iter()
        .filter_map(|k| std::env::var_os(k).map(|v| ((*k).into(), v)))
        .collect();
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty());
    shell
        .iter()
        .map(OsString::as_os_str)
        .chain([OsStr::new("/bin/sh")])
        .find_map(|shell| capture(shell, &basics))
        .unwrap_or(basics)
}

/// Runs `shell` as a login shell that prints its environment, NUL
/// separated where `env -0` works and one per line where it does not.
#[cfg(unix)]
fn capture(shell: &OsStr, basics: &[(OsString, OsString)]) -> Option<Vec<(OsString, OsString)>> {
    let print = |nul: bool| {
        let env = if nul { "env -0" } else { "env" };
        let mut child = Command::new(shell)
            .arg("-l")
            .arg("-c")
            .arg(format!("echo {MARKER}; {env}"))
            .env_clear()
            .envs(basics.iter().map(|(k, v)| (k, v)))
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.read_to_end(&mut out);
            let _ = tx.send(out);
        });
        let Ok(out) = rx.recv_timeout(LOGIN_TIMEOUT) else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        let ok = child.wait().ok()?.success();
        ok.then(|| parse(&out, nul)).flatten()
    };
    print(true).or_else(|| print(false))
}

/// The variables after [`MARKER`] in a shell's output.
#[cfg(unix)]
fn parse(out: &[u8], nul: bool) -> Option<Vec<(OsString, OsString)>> {
    let marker = format!("{MARKER}\n");
    let at = out
        .windows(marker.len())
        .position(|w| w == marker.as_bytes())?;
    let body = &out[at + marker.len()..];
    let mut vars: Vec<(OsString, OsString)> = Vec::new();
    let entries: Vec<&[u8]> = if nul {
        body.split(|b| *b == 0).collect()
    } else {
        body.split(|b| *b == b'\n').collect()
    };
    for entry in entries {
        match entry.iter().position(|b| *b == b'=') {
            Some(eq) if eq > 0 => vars.push((
                OsStr::from_bytes(&entry[..eq]).to_owned(),
                OsStr::from_bytes(&entry[eq + 1..]).to_owned(),
            )),
            // A line of a value that held a newline.
            _ if !nul && !entry.is_empty() => {
                let (_, value) = vars.last_mut()?;
                let mut joined = std::mem::take(value).into_vec();
                joined.push(b'\n');
                joined.extend_from_slice(entry);
                *value = OsString::from_vec(joined);
            }
            _ => {}
        }
    }
    (!vars.is_empty()).then_some(vars)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn get<'a>(vars: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsStr> {
        vars.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_os_str())
    }

    #[test]
    fn what_a_profile_prints_is_skipped_and_values_keep_their_newlines() {
        let out = format!("welcome!\n{MARKER}\nA=1\0B=two\nlines\0\0");
        let vars = parse(out.as_bytes(), true).unwrap();
        assert_eq!(get(&vars, "A"), Some(OsStr::new("1")));
        assert_eq!(get(&vars, "B"), Some(OsStr::new("two\nlines")));
        assert_eq!(get(&vars, "welcome!"), None);

        let out = format!("{MARKER}\nA=1\nB=two\nlines\n");
        let vars = parse(out.as_bytes(), false).unwrap();
        assert_eq!(get(&vars, "B"), Some(OsStr::new("two\nlines")));
        assert!(parse(b"no marker", true).is_none());
    }

    #[test]
    fn a_shell_that_is_not_posix_still_gives_its_environment() {
        // `capture` runs no shell syntax but `;` and `echo`, which every
        // common shell has. /bin/sh stands in for one here.
        let basics = vec![(OsString::from("HOME"), OsString::from("/"))];
        let vars = capture(OsStr::new("/bin/sh"), &basics).expect("an environment");
        assert!(get(&vars, "PATH").is_some(), "{vars:?}");
        assert_eq!(get(&vars, "HOME"), Some(OsStr::new("/")));
    }
}
