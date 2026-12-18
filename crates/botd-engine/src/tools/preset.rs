//! A preset a bot's thread starts from: what it says is read once, when the
//! thread starts, and the thread keeps the steps it holds for approval.

use botd_config::schema::PresetFile;
use botd_config::value::{ModelRef, OptionValue, PermissionMode as FileMode, RunIn, ToolClass};
use botd_domain::{ModelId, ModelSelection, PermissionMode, ProfileId, ToolKind, Tools};

use super::{Caller, ToolError, refuse};

/// What starting a thread from a preset changes about it.
pub(super) struct Applied {
    pub(super) profile: ProfileId,
    pub(super) model: ModelSelection,
    pub(super) permission_mode: PermissionMode,
    pub(super) tools: Tools,
    /// The preset's instructions, to go ahead of the prompt.
    pub(super) instructions: String,
    /// The steps the preset holds for approval, as the preset names them.
    pub(super) ask_before: Vec<String>,
}

impl Caller {
    /// The preset `name` as the person's files say it now, applied to this
    /// thread: its model and mode and its kinds of tool, none of them wider
    /// than the thread's own.
    pub(super) async fn preset(&self, name: &str) -> Result<Applied, ToolError> {
        let Some(folder) = self.directory.folder() else {
            return refuse("This server cannot read presets.");
        };
        let name = name.to_owned();
        let read = tokio::task::spawn_blocking(move || folder.preset(&name))
            .await
            .map_err(|_| ToolError::Unavailable)?;
        match read {
            Ok(preset) => self.applied(&preset),
            Err(why) => refuse(why),
        }
    }

    fn applied(&self, preset: &PresetFile) -> Result<Applied, ToolError> {
        // Plan mode and worktrees are not built, and a thread that ran
        // without what the preset asked for would surprise the person.
        if preset.plan || preset.run_in == Some(RunIn::Worktree) {
            return refuse(
                "This preset asks for plan mode or a worktree, which botd cannot give a thread \
                 yet, so it starts none.",
            );
        }
        let (profile, model) = match preset.model.as_ref().and_then(ModelRef::parts) {
            Some((instance, model)) => (
                ProfileId(instance.to_owned()),
                ModelSelection {
                    model: ModelId(model.to_owned()),
                    options: preset
                        .model_options
                        .as_ref()
                        .map(|o| o.0.iter().map(|(k, v)| (k.clone(), option(v))).collect())
                        .unwrap_or_default(),
                },
            ),
            None => (self.view.profile.clone(), self.view.model.clone()),
        };
        let own = self.view.permission_mode;
        let permission_mode = preset.permission_mode.map_or(own, domain_mode);
        if permission_mode > own {
            return refuse(format!(
                "This thread runs in {own} mode and cannot start a thread from a preset that runs \
                 in the wider {permission_mode} mode."
            ));
        }
        let tools: Tools = preset.tools.iter().map(|class| tool_kind(*class)).collect();
        if let Some(wider) = tools.iter().find(|kind| !self.view.tools.contains(*kind)) {
            return refuse(format!(
                "This preset gives the thread the {wider:?} kind of tool, which this thread does \
                 not have."
            ));
        }
        Ok(Applied {
            profile,
            model,
            permission_mode,
            tools,
            instructions: preset.instructions.clone(),
            ask_before: preset
                .ask_before
                .iter()
                .map(|step| step.as_str().to_owned())
                .collect(),
        })
    }
}

fn option(value: &OptionValue) -> String {
    match value {
        OptionValue::Str(s) => s.clone(),
        OptionValue::Bool(b) => b.to_string(),
        OptionValue::Int(n) => n.to_string(),
        OptionValue::Float(x) => x.to_string(),
    }
}

pub(super) const fn domain_mode(mode: FileMode) -> PermissionMode {
    match mode {
        FileMode::ApprovalRequired => PermissionMode::ApprovalRequired,
        FileMode::AutoAcceptEdits => PermissionMode::AutoAcceptEdits,
        FileMode::Auto => PermissionMode::Auto,
        FileMode::FullAccess => PermissionMode::FullAccess,
    }
}

const fn tool_kind(class: ToolClass) -> ToolKind {
    match class {
        ToolClass::Web => ToolKind::Web,
        ToolClass::Read => ToolKind::Read,
        ToolClass::Edit => ToolKind::Edit,
        ToolClass::Shell => ToolKind::Shell,
    }
}
