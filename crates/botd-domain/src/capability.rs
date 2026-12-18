//! What a profile can do, as its adapter declares it.
//!
//! The engine and clients decide what to offer from these alone, never from
//! a harness's name. An adapter declares a capability only when the
//! harness really has it, and never emulates a missing one.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::vocab::PermissionMode;

/// The capabilities of one profile.
///
/// The calls every harness has (open a session, start a turn, answer a
/// request, close) need no flag. Each [`Feature`] is a call or a kind of
/// output that some harnesses lack.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HarnessCapabilities {
    /// The permission modes the harness enforces itself. A thread may only
    /// run in one of these.
    pub permission_modes: BTreeSet<PermissionMode>,
    /// Who enforces the permission mode.
    pub enforcement: Enforcement,
    /// Whether one harness process can host several threads.
    pub threads_per_session: ThreadsPerSession,
    /// How the harness takes a message while a turn runs.
    pub steering: Steering,
    /// The optional calls and outputs the harness has.
    pub features: BTreeSet<Feature>,
}

impl HarnessCapabilities {
    /// Whether a thread may run in `mode` on this harness.
    pub fn supports(&self, mode: PermissionMode) -> bool {
        self.permission_modes.contains(&mode)
    }

    pub fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }
}

/// One thing a profile may declare, as a command needs it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Capability {
    Feature { feature: Feature },
    PermissionMode { mode: PermissionMode },
}

impl HarnessCapabilities {
    /// Whether the harness declares `capability`.
    pub fn declares(&self, capability: Capability) -> bool {
        match capability {
            Capability::Feature { feature } => self.has(feature),
            Capability::PermissionMode { mode } => self.supports(mode),
        }
    }
}

/// An optional call or kind of output.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// A new process can resume a thread's native conversation, so a thread
    /// keeps its context across a server restart.
    Resume,
    /// A model or option change applies to the running process. Without it
    /// the change applies from the next session.
    LiveModelSwitch,
    /// A permission-mode change applies to the running process.
    LivePermissionModeSwitch,
    /// The harness stops a running turn on request.
    Interrupt,
    /// The conversation can be rolled back to an earlier turn.
    Rollback,
    /// The conversation can be copied into a new thread.
    Fork,
    /// The harness compacts the conversation on request.
    Compact,
    /// The harness asks before it runs a command.
    CommandApproval,
    /// The harness asks structured questions with options.
    StructuredQuestions,
    /// The harness has a plan mode that yields a proposed plan.
    ProposedPlan,
    /// The harness runs subagents and reports them.
    Subagents,
    /// The harness calls MCP tools botd configures for it.
    McpTools,
}

/// Who enforces a thread's permission mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Enforcement {
    /// The harness enforces it in its own sandbox and approval policy.
    Native,
    /// The harness asks botd before each action, as ACP agents do. botd
    /// still never answers for the user.
    ClientBoundary,
}

/// Whether one harness process can host several threads.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThreadsPerSession {
    /// One process per thread, as Claude Code runs.
    One,
    /// One process serves many threads of a profile, as the Codex
    /// app-server does.
    Many,
}

/// How a harness takes a message while a turn runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Steering {
    /// Not at all. A message sent while a turn runs waits for the next turn.
    None,
    /// Text only. A message with attachments waits for the next turn.
    TextOnly,
    /// Text and attachments. The harness may still decline one message,
    /// which then waits for the next turn.
    WithAttachments,
}
