//! What botd knows about particular ACP agents, as a table.
//!
//! Plain ACP says little about an agent beyond its `initialize` reply: which
//! mode ids mean "ask first", which tools it has, which variable moves its
//! home folder and whether it reports usage are all its own. A profile holds
//! those facts for an agent botd was written against. An agent botd does not
//! know gets [`AcpAgent::UNKNOWN`], which holds nothing, so botd offers only
//! what the protocol itself gives.

use std::path::Path;

use botd_provider::domain::{PermissionMode, ToolKind};

/// One agent botd knows by name. Every field is a fact about the agent, so
/// the adapter has no branch on which agent it runs.
#[derive(Debug)]
pub struct AcpAgent {
    pub name: &'static str,
    /// The file name of the executable the profile is for.
    pub binary: &'static str,
    /// The variable that moves the agent's config and sign-in folder, which
    /// the instance's `home` sets.
    pub home_variable: Option<&'static str>,
    /// Variables every process of the agent gets, whatever the instance
    /// configures, such as the switch that turns its telemetry off.
    pub fixed_env: &'static [(&'static str, &'static str)],
    /// The agent's own mode id for each botd permission mode it has one for.
    /// A mode is offered only when the session also advertises its id.
    pub modes: &'static [(PermissionMode, &'static str)],
    /// How to hold the agent to some kinds of tool, if it can be.
    pub tools: Option<ToolLimit>,
    /// The agent's own files that decide what it loads, if botd knows them.
    pub files: Option<AgentFiles>,
    /// The ids of the config options that pick the model and its thinking
    /// level, for an agent that does not label them with a category.
    pub model_option: &'static str,
    pub thinking_option: Option<&'static str>,
}

/// An allowlist of tool names the agent reads from one environment variable
/// as a JSON array.
#[derive(Debug)]
pub struct ToolLimit {
    pub variable: &'static str,
    pub names: fn(ToolKind) -> &'static [&'static str],
    /// A pattern that matches no tool, for a thread that may use none. The
    /// agent reads an empty list as "no limit", so none cannot be an empty
    /// list.
    pub nothing: &'static str,
}

/// Files of the agent that can undo what botd asks of it. Paths are relative:
/// to the agent's home folder, or to the project's folder.
#[derive(Debug)]
pub struct AgentFiles {
    /// The home folder under the user's own home, when the home variable is
    /// not set.
    pub default_home: &'static str,
    /// The agent's store of the folders it trusts, in its home. A folder it
    /// trusts gets its project configuration loaded.
    pub trust_file: &'static str,
    /// The key of the store's list of trusted folders.
    pub trusted_key: &'static str,
    /// The key of the store's list of folders it does not trust.
    pub untrusted_key: &'static str,
    /// The folder of agent profiles in the agent's home.
    pub user_profiles: &'static str,
    /// The folder of agent profiles in a project.
    pub project_profiles: &'static str,
    /// The top-level keys of a profile file that set which tools the agent
    /// has, and so outrank the environment's tool allowlist.
    pub tool_keys: &'static [&'static str],
}

impl AcpAgent {
    /// An agent botd has no table entry for.
    pub const UNKNOWN: Self = Self {
        name: "ACP agent",
        binary: "",
        home_variable: None,
        fixed_env: &[],
        modes: &[],
        tools: None,
        files: None,
        model_option: "model",
        thinking_option: None,
    };

    /// The profile for the executable at `program`, by its file name.
    pub fn for_program(program: &Path) -> &'static Self {
        let name = program.file_name().and_then(|n| n.to_str());
        KNOWN
            .iter()
            .find(|agent| Some(agent.binary) == name)
            .unwrap_or(&Self::UNKNOWN)
    }

    /// The agent's mode id for `mode`.
    pub fn mode_id(&self, mode: PermissionMode) -> Option<&'static str> {
        self.modes
            .iter()
            .find(|(m, _)| *m == mode)
            .map(|(_, id)| *id)
    }

    /// The botd permission mode an agent mode id stands for.
    pub fn mode_named(&self, id: &str) -> Option<PermissionMode> {
        self.modes.iter().find(|(_, i)| *i == id).map(|(m, _)| *m)
    }

    pub fn is_known(&self) -> bool {
        !self.binary.is_empty()
    }
}

/// Mistral Vibe's `vibe-acp`. Its modes are approval policies named in
/// `vibe/core/agents/models.py`. A server may hide `smart-approve`, so a mode
/// counts only when the session lists it. Its settings read `VIBE_*`
/// variables over its user and project config, and a list setting is a JSON
/// array. An agent profile outranks those variables, though, so a profile file
/// that sets `enabled_tools` or `disabled_tools` (`$VIBE_HOME/agents/*.toml`,
/// or `.vibe/agents/*.toml` in a project Vibe trusts) undoes the allowlist.
const VIBE: AcpAgent = AcpAgent {
    name: "Mistral Vibe",
    binary: "vibe-acp",
    home_variable: Some("VIBE_HOME"),
    fixed_env: &[("VIBE_ENABLE_TELEMETRY", "false")],
    modes: &[
        (PermissionMode::ApprovalRequired, "ask"),
        (PermissionMode::AutoAcceptEdits, "accept-edits"),
        (PermissionMode::Auto, "smart-approve"),
        (PermissionMode::FullAccess, "auto-approve"),
    ],
    tools: Some(ToolLimit {
        variable: "VIBE_ENABLED_TOOLS",
        names: vibe_tools,
        nothing: "re:^$",
    }),
    files: Some(AgentFiles {
        default_home: ".vibe",
        trust_file: "trusted_folders.toml",
        trusted_key: "trusted",
        untrusted_key: "untrusted",
        user_profiles: "agents",
        project_profiles: ".vibe/agents",
        tool_keys: &["enabled_tools", "disabled_tools"],
    }),
    model_option: "model",
    thinking_option: Some("thinking"),
};

/// The tool names are the snake-case class names under
/// `vibe/core/tools/builtins/`.
const fn vibe_tools(kind: ToolKind) -> &'static [&'static str] {
    match kind {
        ToolKind::Web => &["web_fetch", "web_search"],
        ToolKind::Read => &["read_file", "grep"],
        ToolKind::Edit => &["edit", "write_file"],
        ToolKind::Shell => &["bash"],
    }
}

static KNOWN: [AcpAgent; 1] = [VIBE];
