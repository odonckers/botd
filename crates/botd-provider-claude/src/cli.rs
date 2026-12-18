//! How the adapter runs the `claude` CLI: the versions it supports, the
//! flags it passes and the environment the child gets.

use std::ffi::{OsStr, OsString};

use botd_provider::domain::{ModelSelection, PermissionMode, ToolKind, Tools};
use serde_json::json;

use crate::Environment;

/// The oldest CLI the adapter was checked against. The `command_lifecycle`
/// lines and the control requests it relies on were read from this version.
pub const MIN_VERSION: Version = Version(2, 1, 348);

/// The newest minor version the adapter was checked against, as major and
/// minor. A later minor may change the protocol, so it is refused rather
/// than misread. Before raising it, check that `-p` still signs in with the
/// user's plan: Claude Code plans to make `--bare`, which skips the plan
/// sign-in, the default for `-p`.
pub const MAX_TESTED: (u32, u32) = (2, 1);

/// A CLI version, as `claude --version` and `initialize` report it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Reads `2.1.348` or `2.1.348 (Claude Code)`.
    pub fn parse(text: &str) -> Option<Self> {
        let number = text.split_whitespace().next()?;
        let mut parts = number.split('.').map(str::parse::<u32>);
        let version = Self(
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        );
        parts.next().is_none().then_some(version)
    }

    pub fn supported(self) -> bool {
        self >= MIN_VERSION && (self.0, self.1) <= MAX_TESTED
    }
}

/// Why a version is refused, for the handshake's error.
pub fn unsupported(version: &str) -> String {
    let Version(major, minor, patch) = MIN_VERSION;
    let (top_major, top_minor) = MAX_TESTED;
    format!(
        "Claude Code {version} is not supported: botd speaks the protocol of {major}.{minor}.{patch} through {top_major}.{top_minor}.x"
    )
}

/// Variables of a parent agent session that a `claude` started with them
/// would take for its own: the session's id, its messaging socket and
/// token, its effort, its background-task and compaction state. Every
/// `CLAUDE_CODE_*` and `CLAUDE_AGENT_SDK_*` variable is one, unless the
/// instance's configuration sets it.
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

/// The child's environment: the inherited variables less any of a parent
/// agent session's and any the configuration sets, then every configured
/// variable as written. Nothing is added.
pub fn child_env(env: &Environment) -> Vec<(OsString, OsString)> {
    let configured = |name: &OsStr| env.configured.iter().any(|(n, _)| n == name);
    env.inherited
        .iter()
        .filter(|(name, _)| !from_host_session(name) && !configured(name))
        .chain(&env.configured)
        .cloned()
        .collect()
}

/// The CLI's name for a botd permission mode. Each is a mode the CLI
/// enforces itself.
pub const fn permission_mode(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::ApprovalRequired => "default",
        PermissionMode::AutoAcceptEdits => "acceptEdits",
        PermissionMode::Auto => "auto",
        PermissionMode::FullAccess => "bypassPermissions",
    }
}

/// The botd permission mode a CLI mode name stands for, if any. `plan` and
/// `dontAsk` have none.
pub fn permission_mode_named(name: &str) -> Option<PermissionMode> {
    [
        PermissionMode::ApprovalRequired,
        PermissionMode::AutoAcceptEdits,
        PermissionMode::Auto,
        PermissionMode::FullAccess,
    ]
    .into_iter()
    .find(|m| permission_mode(*m) == name)
}

/// The model to pass, or `None` for the CLI's own default.
pub fn model(selection: &ModelSelection) -> Option<&str> {
    let model = selection.model.0.trim();
    (!model.is_empty() && model != "default").then_some(model)
}

/// The model options the CLI takes: `effort`, with the levels of its
/// `--effort` flag.
pub const EFFORT: &str = "effort";
const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The effort `selection` asks for, or why the CLI cannot run it.
pub fn effort(selection: &ModelSelection) -> Result<Option<&str>, String> {
    for (key, value) in &selection.options {
        if key != EFFORT {
            return Err(format!("Claude Code has no model option {key}"));
        }
        if !EFFORT_LEVELS.contains(&value.as_str()) {
            return Err(format!(
                "Claude Code has no effort {value}: it takes {}",
                EFFORT_LEVELS.join(", ")
            ));
        }
    }
    Ok(selection.options.get(EFFORT).map(String::as_str))
}

/// Tools the adapter keeps from the model. `AskUserQuestion` asks through a
/// channel botd does not answer yet, and `EnterPlanMode` switches to a mode
/// botd's permission modes cannot name. The rest start model turns of the
/// CLI's own later, outside any botd turn: `Monitor` and `ScheduleWakeup`
/// wake the model, the cron tools schedule prompts, and `Workflow` runs in
/// the background.
const DISALLOWED_TOOLS: &str =
    "AskUserQuestion,EnterPlanMode,Monitor,ScheduleWakeup,CronCreate,CronDelete,CronList,Workflow";

/// Settings for the CLI's own `--settings` layer. Background tasks are off:
/// a finished one makes the CLI start a model turn of its own to report it,
/// and so does a long command the CLI moves to the background by itself.
const SETTINGS: &str = r#"{"env":{"CLAUDE_CODE_DISABLE_BACKGROUND_TASKS":"1"}}"#;

/// Whether a message would run one of the CLI's slash commands, named or
/// aliased in `commands`, instead of reaching the model. The CLI reads a
/// command only from the very start of the message.
pub fn names_command<'a>(text: &str, mut commands: impl Iterator<Item = &'a str>) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let word = rest.split_whitespace().next().unwrap_or_default();
    !word.is_empty() && commands.any(|c| c == word)
}

/// Which conversation the process opens.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Conversation {
    New { session_id: String },
    Resume { session_id: String },
}

/// The CLI's built-in tools for one kind. A name the CLI lacks is ignored
/// by `--tools`, so a tool missing from one version costs nothing.
const fn tool_names(kind: ToolKind) -> &'static [&'static str] {
    match kind {
        ToolKind::Web => &["WebSearch", "WebFetch"],
        ToolKind::Read => &["Read", "Glob", "Grep"],
        ToolKind::Edit => &["Edit", "Write", "NotebookEdit"],
        ToolKind::Shell => &["Bash", "PowerShell"],
    }
}

/// The flags that hold the agent to `tools`, none when it may use every
/// kind. `--tools` is an allowlist of built-in tools, so a tool the CLI
/// adds later stays off. MCP servers are no kind botd names, so
/// `--strict-mcp-config` with no config of its own turns them all off.
pub fn tool_args(tools: &Tools) -> Vec<OsString> {
    if tools.is_all() {
        return Vec::new();
    }
    let names: Vec<&str> = tools.iter().flat_map(tool_names).copied().collect();
    vec![
        format!("--tools={}", names.join(",")).into(),
        "--strict-mcp-config".into(),
    ]
}

/// The environment variable that holds a session's token for the botd tool
/// endpoint. The CLI expands it in the endpoint's `Authorization` header, so
/// the token is in the process's environment and never in its arguments.
pub const TOOL_TOKEN_ENV: &str = "BOTD_TOOL_TOKEN";

/// The name the CLI knows the endpoint by: its tools are `mcp__botd__*`.
const TOOL_SERVER: &str = "botd";

/// The flags that give the agent the botd tool endpoint at `url`, and let it
/// call the endpoint's tools without asking: they act only as the thread
/// and within its bot. With the tools held to a few kinds, `tool_args` has
/// already turned the CLI's other MCP servers off, so this is the only one.
pub fn endpoint_args(url: &str) -> Vec<OsString> {
    let config = json!({
        "mcpServers": {
            TOOL_SERVER: {
                "type": "http",
                "url": url,
                "headers": {"Authorization": format!("Bearer ${{{TOOL_TOKEN_ENV}}}")},
            }
        }
    });
    vec![
        "--mcp-config".into(),
        config.to_string().into(),
        format!("--allowedTools=mcp__{TOOL_SERVER}").into(),
    ]
}

/// The arguments of one session process. No credential is ever among them:
/// credentials reach the CLI through the instance's environment.
///
/// `bypass` says whether the CLI may bypass permissions at all: it refuses
/// to start with `--allow-dangerously-skip-permissions` as root. With the
/// flag, a running session can switch to `bypassPermissions` later.
///
/// `trusted` says whether the user trusts the project. Without trust the CLI
/// reads only the user's own settings, so the project's settings files,
/// their hooks and its `.mcp.json` servers stay unloaded. `--bare` would do
/// that too, but it also drops the plan sign-in.
pub fn session_args(
    conversation: &Conversation,
    model: &ModelSelection,
    effort: Option<&str>,
    mode: PermissionMode,
    tools: &Tools,
    bypass: bool,
    trusted: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--disallowedTools",
        DISALLOWED_TOOLS,
        "--settings",
        SETTINGS,
        "--permission-mode",
        permission_mode(mode),
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if bypass {
        args.push("--allow-dangerously-skip-permissions".into());
    }
    if !trusted {
        args.extend(["--setting-sources".into(), "user".into()]);
    }
    if let Some(model) = self::model(model) {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    args.extend(tool_args(tools));
    let (flag, id) = match conversation {
        Conversation::New { session_id } => ("--session-id", session_id),
        Conversation::Resume { session_id } => ("--resume", session_id),
    };
    args.extend([flag.into(), id.into()]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_from_both_forms_and_only_the_checked_range_is_supported() {
        assert_eq!(
            Version::parse("2.1.348 (Claude Code)"),
            Some(Version(2, 1, 348))
        );
        assert_eq!(Version::parse("2.1.348"), Some(Version(2, 1, 348)));
        assert_eq!(Version::parse("2.1"), None);
        assert_eq!(Version::parse("not a version"), None);
        assert!(Version(2, 1, 348).supported());
        assert!(Version(2, 1, 900).supported());
        assert!(!Version(2, 1, 347).supported());
        // A minor version past the newest one checked is refused.
        assert!(!Version(2, 2, 0).supported());
        assert!(!Version(3, 0, 0).supported());
    }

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
        assert_eq!(names(&child_env(&env)), ["CLAUDE_CONFIG_DIR", "HOME"]);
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
        let child = child_env(&env);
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

    fn selection(options: &[(&str, &str)]) -> ModelSelection {
        ModelSelection {
            model: botd_provider::domain::ModelId("opus".to_owned()),
            options: options
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn effort_is_the_only_model_option_and_takes_the_clis_levels() {
        assert_eq!(effort(&selection(&[])), Ok(None));
        assert_eq!(
            effort(&selection(&[("effort", "xhigh")])),
            Ok(Some("xhigh"))
        );
        assert!(effort(&selection(&[("effort", "extreme")])).is_err());
        assert!(effort(&selection(&[("fast", "on")])).is_err());
        let args = session_args(
            &Conversation::New {
                session_id: "s".to_owned(),
            },
            &selection(&[("effort", "high")]),
            Some("high"),
            PermissionMode::ApprovalRequired,
            &Tools::all(),
            false,
            true,
        );
        let at = args.iter().position(|a| a == "--effort").expect("--effort");
        assert_eq!(args[at + 1], "high");
    }

    #[test]
    fn the_endpoint_is_an_http_server_whose_header_names_the_token_variable() {
        let args = endpoint_args("http://127.0.0.1:4242/mcp");
        assert_eq!(args[0], "--mcp-config");
        let config: serde_json::Value = serde_json::from_str(args[1].to_str().unwrap()).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"botd": {
                "type": "http",
                "url": "http://127.0.0.1:4242/mcp",
                "headers": {"Authorization": "Bearer ${BOTD_TOOL_TOKEN}"},
            }}})
        );
        // Its tools run without asking: they act only as the thread.
        assert_eq!(args[2], "--allowedTools=mcp__botd");
        assert_eq!(args.len(), 3);
    }

    #[test]
    fn every_kind_leaves_the_clis_tools_and_mcp_servers_alone() {
        assert_eq!(tool_args(&Tools::all()), Vec::<OsString>::new());
    }

    #[test]
    fn fewer_kinds_allow_only_their_built_in_tools_and_no_mcp_server() {
        let web_and_read: Tools = [ToolKind::Web, ToolKind::Read].into_iter().collect();
        assert_eq!(
            tool_args(&web_and_read),
            [
                "--tools=WebSearch,WebFetch,Read,Glob,Grep",
                "--strict-mcp-config"
            ]
        );
        assert_eq!(
            tool_args(&Tools::from_iter([])),
            ["--tools=", "--strict-mcp-config"]
        );
    }

    #[test]
    fn no_session_changes_the_clis_identity_or_drops_its_sign_in() {
        let modes = [
            PermissionMode::ApprovalRequired,
            PermissionMode::AutoAcceptEdits,
            PermissionMode::Auto,
            PermissionMode::FullAccess,
        ];
        let conversations = [
            Conversation::New {
                session_id: "s".to_owned(),
            },
            Conversation::Resume {
                session_id: "s".to_owned(),
            },
        ];
        let tool_sets = [Tools::all(), Tools::from_iter([])];
        let forbidden = [
            "--bare",
            "--system-prompt",
            "--system-prompt-file",
            "--append-system-prompt",
            "--append-system-prompt-file",
        ];
        for conversation in &conversations {
            for mode in modes {
                for tools in &tool_sets {
                    for (bypass, trusted) in
                        [(false, false), (false, true), (true, false), (true, true)]
                    {
                        let args = session_args(
                            conversation,
                            &selection(&[("effort", "high")]),
                            Some("high"),
                            mode,
                            tools,
                            bypass,
                            trusted,
                        );
                        for arg in &args {
                            let flag = arg.to_str().unwrap().split('=').next().unwrap();
                            assert!(!forbidden.contains(&flag), "{flag} in {args:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bypass_is_allowed_at_launch_only_where_the_cli_accepts_it() {
        let args = |bypass| {
            session_args(
                &Conversation::New {
                    session_id: "s".to_owned(),
                },
                &selection(&[]),
                None,
                PermissionMode::ApprovalRequired,
                &Tools::all(),
                bypass,
                true,
            )
        };
        let flag = "--allow-dangerously-skip-permissions";
        assert!(args(true).iter().any(|a| a == flag));
        assert!(!args(false).iter().any(|a| a == flag));
    }

    #[test]
    fn only_a_trusted_project_loads_its_own_settings_hooks_and_mcp_servers() {
        let args = |trusted| {
            session_args(
                &Conversation::New {
                    session_id: "s".to_owned(),
                },
                &selection(&[]),
                None,
                PermissionMode::ApprovalRequired,
                &Tools::all(),
                false,
                trusted,
            )
        };
        let sources = |args: &[OsString]| {
            args.windows(2)
                .filter(|w| w[0] == "--setting-sources")
                .map(|w| w[1].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(sources(&args(false)), ["user"]);
        assert_eq!(sources(&args(true)), Vec::<OsString>::new());
    }

    #[test]
    fn only_a_leading_command_name_or_alias_is_a_command() {
        let commands = ["clear", "reset", "compact"];
        let names = |text: &str| names_command(text, commands.iter().copied());
        assert!(names("/clear"));
        assert!(names("/reset now"));
        assert!(names("/compact\nkeep the plan"));
        assert!(!names(" /clear"));
        assert!(!names("/usr/bin is weird"));
        assert!(!names("/nonexistentcmd foo"));
        assert!(!names("please /clear"));
        assert!(!names("/"));
    }
}
