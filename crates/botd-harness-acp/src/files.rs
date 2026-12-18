//! What an agent's own files say that botd must not contradict: whether the
//! agent trusts a project, and whether a profile file overrides the tools
//! botd limited it to. Read from the files as the agent reads them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::agents::{AcpAgent, AgentFiles};

/// An agent's files, found from the environment its process gets.
pub struct Files {
    files: &'static AgentFiles,
    home: PathBuf,
}

impl Files {
    /// The files of `agent` for a process with `env`, or `None` for an agent
    /// botd knows no files of, or when no home folder can be found.
    pub fn of(agent: &'static AcpAgent, env: &[(OsString, OsString)]) -> Option<Self> {
        let files = agent.files.as_ref()?;
        let get = |name: &str| {
            env.iter()
                .rev()
                .find(|(n, _)| n == name)
                .map(|(_, v)| PathBuf::from(v))
                .filter(|v| !v.as_os_str().is_empty())
        };
        let user_home = get("HOME");
        let set = agent.home_variable.and_then(get);
        let home = match (set, &user_home) {
            (Some(set), Some(user)) => match set.strip_prefix("~") {
                Ok(rest) => user.join(rest),
                Err(_) => set,
            },
            (Some(set), None) => set,
            (None, Some(user)) => user.join(files.default_home),
            (None, None) => return None,
        };
        Some(Self { files, home })
    }

    /// The trusted folder that makes the agent trust `folder`: the closest
    /// entry of the trust store at or above it, when it is in the trusted
    /// list. An unreadable or malformed store holds no decision, as in the
    /// agent.
    pub fn trusts(&self, folder: &Path) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.home.join(self.files.trust_file)).ok()?;
        let doc: toml_edit::DocumentMut = text.parse().ok()?;
        let list = |key: &str| -> Option<Vec<String>> {
            let Some(item) = doc.get(key) else {
                return Some(Vec::new());
            };
            item.as_array()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        let trusted = list(self.files.trusted_key)?;
        let untrusted = list(self.files.untrusted_key)?;
        let resolved = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
        resolved.ancestors().find_map(|dir| {
            let text = dir.to_str()?;
            if trusted.iter().any(|t| t == text) {
                Some(Some(dir.to_owned()))
            } else if untrusted.iter().any(|t| t == text) {
                Some(None)
            } else {
                None
            }
        })?
    }

    /// The profile files, in the agent's home and in `project`, that set a
    /// key which decides the agent's tools. A file that is not valid TOML is
    /// not loaded by the agent, so it is not listed.
    pub fn tool_overrides(&self, project: &Path) -> Vec<PathBuf> {
        [
            self.home.join(self.files.user_agent_files),
            project.join(self.files.project_agent_files),
        ]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml") && path.is_file())
        .filter(|path| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                .is_some_and(|doc| self.files.tool_keys.iter().any(|k| doc.contains_key(k)))
        })
        .collect()
    }

    pub fn trust_file(&self) -> PathBuf {
        self.home.join(self.files.trust_file)
    }
}
