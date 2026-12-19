//! `botd service install|restart` and `botmemd service install|uninstall`: user
//! services for the daemons, a systemd user unit on Linux and a launchd
//! agent on macOS.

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
        format!("sh.botd.{}", self.name())
    }

    /// The launchd label botd 0.1 installed under, before the rename.
    fn old_label(self) -> String {
        format!("dev.usetty3.{}", self.name())
    }

    /// Where the service manager reads this unit.
    pub fn path(self, home: &Path) -> PathBuf {
        if cfg!(target_os = "macos") {
            home.join(format!("Library/LaunchAgents/{}.plist", self.label()))
        } else {
            let config = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"));
            config.join(format!("systemd/user/{}.service", self.name()))
        }
    }
}

#[derive(Subcommand)]
pub enum Service {
    /// Register `botd` as a user service: a systemd user unit on Linux, a
    /// launchd agent on macOS. botmemd's is registered too, unless
    /// `memory.server` names another memory server. Prints how to start them.
    Install,
    /// Restart the installed services, botd's and botmemd's, so they run
    /// the installed version with the settings that apply only at start.
    Restart,
}

#[derive(Subcommand)]
pub enum MemoryService {
    /// Register `botmemd` as a user service: a systemd user unit on Linux,
    /// a launchd agent on macOS. Prints how to start it.
    Install,
    /// Stop botmemd's user service and remove it.
    Uninstall,
}

/// A failure, reported to the user as it is.
type Failed = String;

fn home() -> Result<PathBuf, Failed> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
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
    if let Service::Restart = command {
        return report("botd", restart());
    }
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
                let botmemd = botd.with_file_name("botmemd");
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

/// Writes each installed unit again for this executable, so an upgrade
/// that moved it is followed, and restarts it, starting it if it was
/// stopped.
fn restart() -> Result<(), Failed> {
    let home = home()?;
    let botd = this_exe()?;
    let installed: Vec<Unit> = [Unit::Botmemd, Unit::Botd]
        .into_iter()
        .filter(|unit| unit.path(&home).exists())
        .collect();
    if installed.is_empty() {
        return Err("no service is installed; run botd service install first".to_owned());
    }
    for unit in installed {
        let exe = match unit {
            Unit::Botd => botd.clone(),
            Unit::Botmemd => botd.with_file_name("botmemd"),
        };
        write_unit(unit, &home, &exe)?;
        let path = unit.path(&home);
        let ok = if cfg!(target_os = "macos") {
            // launchd reads a plist only when it is bootstrapped.
            let domain = format!("gui/{}", rustix::process::getuid().as_raw());
            let _ = Command::new("launchctl")
                .args(["bootout", &domain])
                .arg(&path)
                .status();
            Command::new("launchctl")
                .args(["bootstrap", &domain])
                .arg(&path)
                .status()
        } else {
            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
            Command::new("systemctl")
                .args(["--user", "restart"])
                .arg(format!("{}.service", unit.name()))
                .status()
        }
        .map_err(|e| format!("restarting {}: {e}", unit.name()))?
        .success();
        if !ok {
            return Err(format!("restarting {} failed", unit.name()));
        }
        println!("restarted {}", unit.name());
    }
    Ok(())
}

/// Writes the unit and prints how to start it.
fn install(unit: Unit, exe: &Path) -> Result<(), Failed> {
    let home = home()?;
    let start = write_unit(unit, &home, exe)?;
    println!("wrote {}", unit.path(&home).display());
    println!("start it with:\n  {start}");
    Ok(())
}

/// Writes the unit that runs `exe`, in place of any older one, and returns
/// the command that starts it.
fn write_unit(unit: Unit, home: &Path, exe: &Path) -> Result<String, Failed> {
    if cfg!(target_os = "macos") {
        remove_old_launchd(unit, home);
    }
    let path = unit.path(home);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
    let (text, start) = if cfg!(target_os = "macos") {
        launchd(unit, &path, exe, &shell)
    } else {
        systemd(unit, exe, &shell)
    };
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, text))
        .map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(start)
}

/// Stops and removes the launch agent botd 0.1 installed under its old
/// label, so the renamed one does not run beside it.
fn remove_old_launchd(unit: Unit, home: &Path) {
    let old = home.join(format!("Library/LaunchAgents/{}.plist", unit.old_label()));
    if !old.exists() {
        return;
    }
    let uid = rustix::process::getuid().as_raw();
    let _ = Command::new("launchctl")
        .arg("bootout")
        .arg(format!("gui/{uid}"))
        .arg(&old)
        .status();
    if std::fs::remove_file(&old).is_ok() {
        println!("removed {}", old.display());
    }
}

/// Stops the service, if the service manager runs it, and removes the
/// unit. With no unit installed there is nothing to do.
fn uninstall(unit: Unit) -> Result<(), Failed> {
    let home = home()?;
    if cfg!(target_os = "macos") {
        remove_old_launchd(unit, &home);
    }
    let path = unit.path(&home);
    if !path.exists() {
        println!("{}'s service is not installed", unit.name());
        return Ok(());
    }
    // The service manager may be absent or not running, as in a container;
    // the unit is removed either way.
    if cfg!(target_os = "macos") {
        let uid = rustix::process::getuid().as_raw();
        let _ = Command::new("launchctl")
            .arg("bootout")
            .arg(format!("gui/{uid}"))
            .arg(&path)
            .status();
    } else {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now"])
            .arg(format!("{}.service", unit.name()))
            .status();
    }
    std::fs::remove_file(&path).map_err(|e| format!("removing {}: {e}", path.display()))?;
    if !cfg!(target_os = "macos") {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
    }
    println!("removed {}", path.display());
    Ok(())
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
    if !cfg!(target_os = "macos") && !lingers {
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
