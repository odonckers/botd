//! What a preset file says, as the domain's values.
//!
//! `botd ask` and a bot's `start_worker` both start a thread from a preset,
//! and both read it here: the same file, the same conversions from the
//! settings' words to the domain's, and the same rule for putting the
//! instructions ahead of the prompt. What each does with a key the preset
//! leaves out is its own: an ask takes the server's defaults, and a bot's
//! worker takes the defaults cut to what the bot has.

use std::collections::BTreeMap;

use botd_config::schema::PresetFile;
use botd_config::value::{
    self as cv, ModelOptions, ModelRef, OptionValue, PermissionMode as FileMode, RunIn, ToolClass,
};
use botd_domain::{GatedTool, ModelId, ModelSelection, PermissionMode, ProfileId, ToolKind, Tools};

/// What a preset, or a table of the same keys such as `[ask]`, says. A key
/// it leaves out is `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    /// The profile and model, from `model`.
    pub model: Option<(ProfileId, ModelId)>,
    pub options: Option<BTreeMap<String, String>>,
    pub permission_mode: Option<PermissionMode>,
    pub tools: Tools,
    pub instructions: String,
    /// The steps the preset holds, as the gates of the tools they name.
    pub ask_before: Vec<GatedTool>,
    /// Whether the preset asks for plan mode or a worktree, which botd cannot
    /// give a thread yet.
    pub wants_unbuilt: bool,
}

impl Said {
    /// What the preset file says.
    pub fn of(preset: &PresetFile) -> Self {
        Self {
            permission_mode: preset.permission_mode.map(domain_mode),
            ask_before: crate::tools::AgentTool::gates(&preset.ask_before),
            wants_unbuilt: preset.plan || preset.run_in == Some(RunIn::Worktree),
            ..Self::from_keys(
                preset.model.as_ref(),
                preset.model_options.as_ref(),
                &preset.tools,
                &preset.instructions,
            )
        }
    }

    /// What the keys a table shares with a preset say: `[ask]` has them, and
    /// no mode and no held steps.
    pub fn from_keys(
        model: Option<&ModelRef>,
        options: Option<&ModelOptions>,
        tools: &[ToolClass],
        instructions: &str,
    ) -> Self {
        Self {
            model: model
                .and_then(ModelRef::parts)
                .map(|(profile, model)| (ProfileId(profile.to_owned()), ModelId(model.to_owned()))),
            options: options.map(model_options),
            permission_mode: None,
            tools: tools.iter().map(|class| tool_kind(*class)).collect(),
            instructions: instructions.to_owned(),
            ask_before: Vec::new(),
            wants_unbuilt: false,
        }
    }

    /// The profile and model the thread runs on: what is said, and for each
    /// key left out, the default. `None` when no profile is said or default.
    pub fn model_or(
        &self,
        profile: Option<&ProfileId>,
        model: &ModelSelection,
    ) -> Option<(ProfileId, ModelSelection)> {
        let (profile, id) = match &self.model {
            Some((profile, id)) => (profile.clone(), id.clone()),
            None => (profile?.clone(), model.model.clone()),
        };
        let options = self
            .options
            .clone()
            .unwrap_or_else(|| model.options.clone());
        Some((profile, ModelSelection { model: id, options }))
    }
}

/// The first message of a thread: the instructions, then the text, a blank
/// line apart. No instructions leave the text as it is.
pub fn with_instructions(instructions: &str, text: &str) -> String {
    match instructions.trim() {
        "" => text.to_owned(),
        instructions => format!("{instructions}\n\n{text}"),
    }
}

/// A model option as the domain keeps it, as text.
pub fn option_text(value: &OptionValue) -> String {
    match value {
        OptionValue::Str(s) => s.clone(),
        OptionValue::Bool(b) => b.to_string(),
        OptionValue::Int(n) => n.to_string(),
        OptionValue::Float(x) => x.to_string(),
    }
}

/// Model options as the domain keeps them.
pub fn model_options(options: &ModelOptions) -> BTreeMap<String, String> {
    options
        .0
        .iter()
        .map(|(k, v)| (k.clone(), option_text(v)))
        .collect()
}

/// The permission mode a setting names.
pub const fn domain_mode(mode: FileMode) -> PermissionMode {
    match mode {
        cv::PermissionMode::ApprovalRequired => PermissionMode::ApprovalRequired,
        cv::PermissionMode::AutoAcceptEdits => PermissionMode::AutoAcceptEdits,
        cv::PermissionMode::Auto => PermissionMode::Auto,
        cv::PermissionMode::FullAccess => PermissionMode::FullAccess,
    }
}

/// The kind of tool a setting names.
pub const fn tool_kind(class: ToolClass) -> ToolKind {
    match class {
        ToolClass::Web => ToolKind::Web,
        ToolClass::Read => ToolKind::Read,
        ToolClass::Edit => ToolKind::Edit,
        ToolClass::Shell => ToolKind::Shell,
    }
}
