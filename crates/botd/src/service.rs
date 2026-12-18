//! `botd service install` and `botmemd service install|uninstall`: user
//! services for the daemons, a systemd user unit on Linux, a launchd agent
//! on macOS and a Task Scheduler task that runs at logon on Windows.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use botd_config::value::MemoryServer;
use clap::Subcommand;

use crate::exit;

/// A daemon that runs as a user service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Botd,
    Botmemd,
}

impl Unit {
    pub fn name(self) -> &'static str {
        match self {
            Self::Botd => "botd",
            Self::Botmemd => "botmemd",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Botd => "botd server",
            Self::Botmemd => "botmemd memory server",
        }
    }

    fn label(self) -> String {
        format!("dev.usetty3.{}", self.name())
    }

    /// Where the service manager reads this unit. On Windows, where Task
    /// Scheduler keeps tasks to itself, the task's definition, which
    /// `schtasks /Create /XML` registers.
    pub fn path(self, home: &Path) -> PathBuf {
        let config = || {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
        };
        if cfg!(target_os = "macos") {
            home.join(format!("Library/LaunchAgents/{}.plist", self.label()))
        } else if cfg!(windows) {
            config()
                .join("botd")
                .join("tasks")
                .join(format!("{}.xml", self.name()))
        } else {
            config().join(format!("systemd/user/{}.service", self.name()))
        }
    }

    /// The task's name in Task Scheduler, in a `botd` folder.
    fn task(self) -> String {
        format!(r"\botd\{}", self.name())
    }
}

#[derive(Subcommand)]
pub enum Service {
    /// Register `botd` as a user service: a systemd user unit on Linux, a
    /// launchd agent on macOS, a Task Scheduler task on Windows. botmemd's
    /// is registered too, unless `memory.server` names another memory
    /// server. Prints how to start them.
    Install,
}

#[derive(Subcommand)]
pub enum MemoryService {
    /// Register `botmemd` as a user service: a systemd user unit on Linux,
    /// a launchd agent on macOS, a Task Scheduler task on Windows. Prints
    /// how to start it.
    Install,
    /// Stop botmemd's user service and remove it.
    Uninstall,
}

/// A failure, reported to the user as it is.
type Failed = String;

fn home() -> Result<PathBuf, Failed> {
    botd_config::home_dir().ok_or_else(|| "HOME is not set".to_owned())
}

fn this_exe() -> Result<PathBuf, Failed> {
    std::env::current_exe().map_err(|_| "cannot find this executable's path".to_owned())
}

fn report(program: &str, result: Result<(), Failed>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{program}: {why}");
            ExitCode::from(exit::FAILURE)
        }
    }
}

/// `botd service install`.
pub fn service(command: &Service, flags: &[String]) -> ExitCode {
    let Service::Install = command;
    let memory_server = match crate::serve::load("botd", flags) {
        Ok((_, effective)) => effective.config.memory.server,
        Err(code) => return code,
    };
    report(
        "botd",
        (|| {
            let botd = this_exe()?;
            install(Unit::Botd, &botd)?;
            if memory_server == MemoryServer::Botmemd {
                let botmemd =
                    botd.with_file_name(format!("botmemd{}", std::env::consts::EXE_SUFFIX));
                if !botmemd.is_file() {
                    return Err(format!(
                        "botmemd is not installed beside botd, at {}; reinstall botd, or set \
                         memory.server to another memory server",
                        botmemd.display()
                    ));
                }
                install(Unit::Botmemd, &botmemd)?;
            }
            linger_hint();
            Ok(())
        })(),
    )
}

/// `botmemd service install` and `uninstall`.
pub fn memory_service(command: &MemoryService) -> ExitCode {
    report(
        "botmemd",
        match command {
            MemoryService::Install => this_exe().and_then(|exe| {
                install(Unit::Botmemd, &exe)?;
                linger_hint();
                Ok(())
            }),
            MemoryService::Uninstall => uninstall(Unit::Botmemd),
        },
    )
}

/// Writes the unit and prints how to start it.
fn install(unit: Unit, exe: &Path) -> Result<(), Failed> {
    let home = home()?;
    let path = unit.path(&home);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
    let (text, start) = if cfg!(target_os = "macos") {
        launchd(unit, &path, exe, &shell)
    } else if cfg!(windows) {
        task_scheduler(unit, &path, exe)?
    } else {
        systemd(unit, exe, &shell)
    };
    // Task Scheduler reads a definition in UTF-16 most reliably.
    let bytes = if cfg!(windows) {
        std::iter::once(0xFEFF)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect()
    } else {
        text.into_bytes()
    };
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, bytes))
        .map_err(|e| format!("writing {}: {e}", path.display()))?;
    println!("wrote {}", path.display());
    println!("start it with:\n  {start}");
    Ok(())
}

/// Stops the service, if the service manager runs it, and removes the
/// unit. With no unit installed there is nothing to do.
fn uninstall(unit: Unit) -> Result<(), Failed> {
    let path = unit.path(&home()?);
    if !path.exists() {
        println!("{}'s service is not installed", unit.name());
        return Ok(());
    }
    // The service manager may be absent or not running, as in a container;
    // the unit is removed either way.
    stop(unit, &path);
    std::fs::remove_file(&path).map_err(|e| format!("removing {}: {e}", path.display()))?;
    if !cfg!(target_os = "macos") && !cfg!(windows) {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
    }
    println!("removed {}", path.display());
    Ok(())
}

/// Stops the service and unregisters it from the service manager.
#[cfg(unix)]
fn stop(unit: Unit, path: &Path) {
    if cfg!(target_os = "macos") {
        let uid = rustix::process::getuid().as_raw();
        let _ = Command::new("launchctl")
            .arg("bootout")
            .arg(format!("gui/{uid}"))
            .arg(path)
            .status();
    } else {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now"])
            .arg(format!("{}.service", unit.name()))
            .status();
    }
}

/// Ends the task, and with it the daemon's processes, and deletes it.
#[cfg(windows)]
fn stop(unit: Unit, _path: &Path) {
    let _ = Command::new("schtasks")
        .args(["/End", "/TN", &unit.task()])
        .status();
    let _ = Command::new("schtasks")
        .args(["/Delete", "/F", "/TN", &unit.task()])
        .status();
}

/// The daemon runs through the user's login shell, so it has the PATH and
/// variables of a login, not of whatever ran the service manager.
fn login_command(exe: &Path) -> String {
    format!(r#"exec "{}""#, exe.display())
}

fn systemd(unit: Unit, exe: &Path, shell: &str) -> (String, String) {
    let text = format!(
        "[Unit]\n\
         Description={}\n\
         \n\
         [Service]\n\
         ExecStart={shell} -l -c '{}'\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         # 4: another one already runs, as one started by hand. Not a\n\
         # failure to restart from.\n\
         SuccessExitStatus=4\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        unit.description(),
        login_command(exe)
    );
    let start = format!(
        "systemctl --user daemon-reload && systemctl --user enable --now {}.service",
        unit.name()
    );
    (text, start)
}

/// Prints how to keep services running after logout, where systemd would
/// stop them.
fn linger_hint() {
    let lingers = std::env::var_os("USER")
        .is_some_and(|user| Path::new("/var/lib/systemd/linger").join(user).exists());
    if !cfg!(target_os = "macos") && !cfg!(windows) && !lingers {
        println!(
            "systemd stops user services when you log out; to keep bots running, run:\n  \
             loginctl enable-linger \"$USER\""
        );
    }
}

fn launchd(unit: Unit, path: &Path, exe: &Path, shell: &str) -> (String, String) {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>-l</string>
        <string>-c</string>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
"#,
        unit.label(),
        escape(shell),
        escape(&login_command(exe)),
    );
    let start = format!("launchctl bootstrap gui/$(id -u) {}", path.display());
    (text, start)
}

/// A task that starts the daemon when the user logs on, restarts it when it
/// fails, and never stops it for running long or on battery. It runs with
/// the user's own rights and the environment of their logon. Started with
/// a console of its own, the daemon lets it go, which closes the window.
fn task_scheduler(unit: Unit, path: &Path, exe: &Path) -> Result<(String, String), Failed> {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(name)) => format!("{domain}\\{name}"),
        (Err(_), Ok(name)) => name,
        (_, Err(_)) => return Err("USERNAME is not set".to_owned()),
    };
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>999</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
    </Exec>
  </Actions>
</Task>
"#,
        description = escape(unit.description()),
        user = escape(&user),
        command = escape(&exe.display().to_string()),
    );
    let task = unit.task();
    let start = format!(
        "schtasks /Create /F /TN {task} /XML \"{}\" && schtasks /Run /TN {task}",
        path.display()
    );
    Ok((text, start))
}
