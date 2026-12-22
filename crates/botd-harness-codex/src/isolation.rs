//! macOS offline acceptance fixture. No caller supplies a profile, path or command.
use botd_harness::{ProgramSpec, Stderr};
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path};
use tempfile::TempDir;

const PROGRAM: &str = "/opt/homebrew/Caskroom/codex/0.179.0/bin/codex";
const PROFILE: &str = include_str!("isolation/child.sb");

/// Keep the same home through exact-ID resume, then drop it after the last child exits.
pub(crate) struct Isolation {
    home: TempDir,
    port: u16,
}

impl Isolation {
    pub(crate) fn new(port: u16) -> io::Result<Self> {
        if port == 0 || fs::canonicalize(PROGRAM)? != Path::new(PROGRAM) {
            return Err(io::Error::other(
                "expected a bound loopback port and pinned Codex",
            ));
        }
        let home = tempfile::Builder::new()
            .prefix("botd-offline-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")?;
        fs::create_dir(home.path().join("tmp"))?;
        Ok(Self { home, port })
    }

    pub(crate) fn home(&self) -> &Path {
        self.home.path()
    }

    pub(crate) fn spec(&self) -> ProgramSpec {
        let port = self.port;
        let home = self.home();
        let provider = format!(
            r#"model_providers.offline={{name="Offline",base_url="http://127.0.0.1:{port}/v1",wire_api="responses"}}"#
        );
        ProgramSpec {
            program: "/usr/bin/sandbox-exec".into(),
            args: vec![
                "-D".into(),
                format!("PROGRAM={PROGRAM}").into(),
                "-D".into(),
                format!("HOME={}", home.display()).into(),
                "-p".into(),
                PROFILE.replace("PORT", &port.to_string()).into(),
                PROGRAM.into(),
                "app-server".into(),
                "--disable".into(),
                "shell_tool".into(),
                "--disable".into(),
                "multi_agent".into(),
                "-c".into(),
                r#"web_search="disabled""#.into(),
                "-c".into(),
                "features.goals=false".into(),
                "-c".into(),
                "model_provider=\"offline\"".into(),
                "-c".into(),
                provider.into(),
            ],
            cwd: home.into(),
            env: vec![
                ("HOME".into(), home.into()),
                ("CODEX_HOME".into(), home.into()),
                ("TMPDIR".into(), home.join("tmp").into()),
                ("PATH".into(), "/usr/bin:/bin".into()),
            ],
            stderr: Stderr::Discarded,
            thread: None,
        }
    }
}

pub(crate) mod provider;
mod scope;
#[cfg(test)]
mod tests;
pub(crate) use scope::Scope;
