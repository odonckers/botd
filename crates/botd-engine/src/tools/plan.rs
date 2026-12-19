//! What a thread that a tool call starts will run as.
//!
//! A worker started from a preset and a session a bot opens are planned in
//! one place: the preset, if there is one, as the person's file says now, over
//! the caller's own thread, never wider than it. A thread started with no
//! preset runs as the caller does. The plan is what the person reads in an
//! approval, so a step released later is done only if it plans the same.

use std::fmt::Write as _;

use botd_config::value::Name;
use botd_domain::{
    BotId, GatedTool, ModelSelection, PermissionMode, ProfileId, ProjectId, ThreadOrigin,
    ThreadSpec, Tools,
};

use super::{Caller, ToolError, refuse};
use crate::presets::Said;

/// What the thread runs as.
pub(super) struct ThreadPlan {
    /// The preset it started from, by name.
    pub(super) preset: Option<String>,
    pub(super) profile: ProfileId,
    pub(super) model: ModelSelection,
    pub(super) permission_mode: PermissionMode,
    pub(super) tools: Tools,
    /// The steps it holds for the person's yes on top of its bot's: the
    /// preset's, and every step the thread that starts it holds.
    pub(super) ask_before: Vec<GatedTool>,
    /// What the preset tells the agent ahead of the prompt.
    pub(super) instructions: String,
}

impl Caller {
    /// The plan for a thread started from `preset`, if one is named, with
    /// `mode` for the permission mode if one is asked for. What the preset
    /// leaves out is the default of `[threads]`, and the mode is cut to
    /// the caller's. Without a preset the thread runs as the caller does.
    /// Nothing is wider than the caller has: a mode that is asked for or
    /// named and is wider, and a kind of tool the caller lacks, refuse.
    pub(super) async fn plan(
        &self,
        preset: Option<&str>,
        mode: Option<PermissionMode>,
    ) -> Result<ThreadPlan, ToolError> {
        let own = &self.view;
        let said = match preset {
            Some(name) => Some(self.preset(name).await?),
            None => None,
        };
        let (profile, model) = match &said {
            None => (own.profile.clone(), own.model.clone()),
            Some(said) => {
                let (profile, model) = self
                    .directory
                    .default_model()
                    .map_or((&own.profile, &own.model), |(profile, model)| {
                        (profile, model)
                    });
                said.model_or(Some(profile), model)
                    .unwrap_or_else(|| (own.profile.clone(), own.model.clone()))
            }
        };
        let named = mode.or(said.as_ref().and_then(|s| s.permission_mode));
        let permission_mode = match (named, &said) {
            (Some(named), _) => narrowed(own.permission_mode, named)?,
            (None, Some(_)) => self
                .directory
                .default_permission_mode()
                .min(own.permission_mode),
            (None, None) => own.permission_mode,
        };
        let tools = match &said {
            Some(said) => {
                if let Some(wider) = said.tools.iter().find(|kind| !own.tools.contains(*kind)) {
                    return refuse(format!(
                        "This preset gives the thread the {wider:?} kind of tool, which this \
                         thread does not have."
                    ));
                }
                said.tools.clone()
            }
            None => own.tools.clone(),
        };
        let mut ask_before = self.held_here();
        for gate in said.iter().flat_map(|said| &said.ask_before) {
            if !ask_before.contains(gate) {
                ask_before.push(*gate);
            }
        }
        Ok(ThreadPlan {
            preset: preset.map(str::to_owned),
            profile,
            model,
            permission_mode,
            tools,
            ask_before,
            instructions: said.map_or_else(String::new, |said| said.instructions),
        })
    }

    /// The preset `name` as the person's file says now.
    async fn preset(&self, name: &str) -> Result<Said, ToolError> {
        let Some(dir) = self.directory.config_dir() else {
            return refuse("This server cannot read presets.");
        };
        let name = Name::new(name).map_err(ToolError::Invalid)?;
        let path = botd_config::preset_file_in(dir, &name);
        let read =
            tokio::task::spawn_blocking(move || botd_config::schema::PresetFile::read(&path))
                .await
                .map_err(|_| ToolError::Unavailable)?;
        let file = read.map_err(ToolError::Invalid)?;
        let said = Said::of(&file);
        if said.wants_unbuilt {
            return refuse(
                "This preset asks for plan mode or a worktree, which botd cannot give a thread \
                 yet, so it starts none.",
            );
        }
        Ok(said)
    }
}

/// `asked` when it is no wider than `own`, the one check every mode a call
/// names goes through.
fn narrowed(own: PermissionMode, asked: PermissionMode) -> Result<PermissionMode, ToolError> {
    if asked > own {
        return refuse(format!(
            "This thread runs in {own} mode and cannot start a thread in the wider {asked} mode."
        ));
    }
    Ok(asked)
}

/// The kinds of tool `tools` holds, as the person reads them.
pub(super) fn tools_line(tools: &Tools) -> String {
    let kinds: Vec<String> = tools
        .iter()
        .map(|kind| format!("{kind:?}").to_lowercase())
        .collect();
    kinds.join(", ")
}

impl ThreadPlan {
    /// What the person reads of the plan in an approval: the preset, the
    /// profile and model, the mode, the tools, the steps held and the
    /// instructions, so that what is approved is what runs.
    pub(super) fn shown(&self) -> String {
        let mut text = String::new();
        if let Some(preset) = &self.preset {
            let _ = writeln!(text, "Preset: `{preset}`");
        }
        let options: Vec<String> = self
            .model
            .options
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let _ = write!(text, "Runs on: {}/{}", self.profile.0, self.model.model.0);
        if !options.is_empty() {
            let _ = write!(text, " ({})", options.join(", "));
        }
        let _ = writeln!(text, "\nPermission mode: {}", self.permission_mode);
        let _ = writeln!(text, "Tools: {}", tools_line(&self.tools));
        let held: Vec<&str> = self.ask_before.iter().map(|gate| gate.name()).collect();
        let _ = writeln!(
            text,
            "Steps it holds for your yes: {}",
            if held.is_empty() {
                "none".to_owned()
            } else {
                held.join(", ")
            }
        );
        if !self.instructions.trim().is_empty() {
            let _ = write!(text, "Instructions:\n{}\n", self.instructions.trim());
        }
        text
    }

    /// Why the thread runs on another profile or model than `caller`'s, which
    /// the person reads before it does, or `None`.
    pub(super) fn elsewhere(&self, caller: &Caller) -> Option<String> {
        (self.profile != caller.view.profile || self.model != caller.view.model).then(|| {
            format!(
                "it runs on {}/{}, which is not your profile and model",
                self.profile.0, self.model.model.0
            )
        })
    }

    /// The thread's spec in `project`.
    pub(super) fn spec(
        self,
        project: ProjectId,
        title: String,
        opened_by: Option<BotId>,
    ) -> ThreadSpec {
        ThreadSpec {
            project,
            title,
            profile: self.profile,
            model: self.model,
            permission_mode: self.permission_mode,
            tools: self.tools,
            origin: ThreadOrigin::Session,
            ask_before: self.ask_before,
            opened_by,
        }
    }
}
