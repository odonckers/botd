//! The environment an instance's provider processes get.

use std::ffi::{OsStr, OsString};

/// The whole environment of an instance's processes: the child gets these
/// variables and no others.
#[derive(Clone, Default)]
pub struct Environment {
    /// Variables the server passes on from its own environment without the
    /// user naming them, such as `PATH` and `HOME`. A variable that would
    /// tie the child to a parent agent session is removed from these.
    pub inherited: Vec<(OsString, OsString)>,
    /// Variables the instance's configuration sets or names. The child gets
    /// each as written, even one a parent session also uses, and each
    /// replaces an inherited variable of the same name.
    pub configured: Vec<(OsString, OsString)>,
}

/// Variables of a parent agent session that a provider started with them
/// would take for its own: the session's id, its messaging socket and
/// token, its effort, its background-task and compaction state. Every
/// `CLAUDE_CODE_*` and `CLAUDE_AGENT_SDK_*` variable is one, unless the
/// instance's configuration sets it. An agent that is not Claude Code runs
/// under botd, which may itself run in Claude Code's shell, so it is kept
/// from these too.
const HOST_SESSION_PREFIXES: [&str; 2] = ["CLAUDE_CODE_", "CLAUDE_AGENT_SDK_"];
const HOST_SESSION_VARIABLES: [&str; 8] = [
    "CLAUDECODE",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_AUTO_BACKGROUND_TASKS",
    "CLAUDE_AFTER_LAST_COMPACT",
    "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
    "CLAUDE_ADDITIONAL_DIRECTORIES",
    "AI_AGENT",
];

fn from_host_session(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        HOST_SESSION_VARIABLES.contains(&name)
            || HOST_SESSION_PREFIXES.iter().any(|p| name.starts_with(p))
    })
}

impl Environment {
    /// The child's environment: the inherited variables less any of a parent
    /// agent session's and any the configuration sets, then every configured
    /// variable as written. Nothing is added.
    pub fn child_env(&self) -> Vec<(OsString, OsString)> {
        let configured = |name: &OsStr| self.configured.iter().any(|(n, _)| n == name);
        self.inherited
            .iter()
            .filter(|(name, _)| !from_host_session(name) && !configured(name))
            .chain(&self.configured)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(n, v)| (OsString::from(n), OsString::from(v)))
            .collect()
    }

    fn names(env: &[(OsString, OsString)]) -> Vec<&str> {
        env.iter().map(|(n, _)| n.to_str().unwrap()).collect()
    }

    #[test]
    fn a_parent_sessions_inherited_variables_are_removed_and_the_rest_kept() {
        let env = Environment {
            inherited: vars(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_SESSION_ID", "parent"),
                ("CLAUDE_CODE_MESSAGING_TOKEN", "secret"),
                // Not in any fixed list: matched by prefix.
                ("CLAUDE_CODE_PROJECTS_SESSION", "1"),
                ("CLAUDE_CODE_MCP_SERVE_CHILD", "1"),
                ("CLAUDE_AGENT_SDK_CLIENT_APP", "parent"),
                ("CLAUDE_AUTO_BACKGROUND_TASKS", "true"),
                ("CLAUDE_CONFIG_DIR", "/home/me/.claude-work"),
                ("HOME", "/home/me"),
            ]),
            configured: Vec::new(),
        };
        assert_eq!(names(&env.child_env()), ["CLAUDE_CONFIG_DIR", "HOME"]);
    }

    #[test]
    fn every_variable_the_configuration_sets_is_kept_as_written() {
        let env = Environment {
            inherited: vars(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "from the parent"),
                ("HOME", "/home/me"),
            ]),
            configured: vars(&[
                ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
                ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "64000"),
                ("CLAUDE_CODE_OAUTH_TOKEN", "the instance's own"),
                ("CLAUDE_CONFIG_DIR", "/home/me/.claude-work"),
            ]),
        };
        let child = env.child_env();
        assert_eq!(
            names(&child),
            [
                "HOME",
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
                "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CONFIG_DIR",
            ]
        );
        assert_eq!(child[2].1, "64000");
    }
}
