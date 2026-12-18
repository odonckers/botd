//! What happened to a thread.

use serde::{Deserialize, Serialize};

use crate::id::{ItemId, NativeThreadRef, ProjectId, ProviderInstanceId, RequestId, TurnId};
use crate::vocab::{
    ItemOutcome, ModelSelection, PermissionMode, ProviderContent, RequestDetails,
    RequestResolution, ThreadOrigin, ThreadRole, Tools, TurnCheckpoint, TurnOutcome, Usage,
    UserMessage,
};

/// What happened to a thread. Stored forever.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadEvent {
    ThreadCreated {
        project: ProjectId,
        title: String,
        provider: ProviderInstanceId,
        model: ModelSelection,
        permission_mode: PermissionMode,
        /// Absent in events recorded before tool kinds existed, which
        /// allowed every kind.
        #[serde(default)]
        tools: Tools,
        #[serde(default)]
        origin: ThreadOrigin,
        /// Absent in events recorded before bots existed, whose threads
        /// were all sessions.
        #[serde(default, skip_serializing_if = "ThreadRole::is_session")]
        role: ThreadRole,
    },
    ThreadRenamed {
        title: String,
    },
    ThreadArchived,
    ThreadUnarchived,
    PermissionModeSet {
        mode: PermissionMode,
    },
    ModelSet {
        model: ModelSelection,
    },
    /// The provider's name for the thread's conversation, and the provider
    /// instance that issued it. A later one replaces it, as when a broken
    /// native thread is replaced by a new one. A reference is meaningful
    /// only to the instance that issued it.
    NativeThreadBound {
        provider: ProviderInstanceId,
        native: NativeThreadRef,
    },
    /// A user message and the turn it queues.
    TurnQueued {
        turn: TurnId,
        item: ItemId,
        message: UserMessage,
    },
    /// A client cancelled a queued turn. It never starts, and the turns
    /// queued after it move up.
    TurnCancelled {
        turn: TurnId,
    },
    /// The turn left the queue, with the settings it runs with.
    TurnStarting {
        turn: TurnId,
        provider: ProviderInstanceId,
        model: ModelSelection,
        permission_mode: PermissionMode,
    },
    TurnRunning {
        turn: TurnId,
    },
    /// A client asked to interrupt the turn. Until the turn finishes, the
    /// engine owes the provider an interrupt.
    InterruptRequested {
        turn: TurnId,
    },
    /// A provider item, recorded once with its input. An item already over
    /// when it is recorded carries its outcome here, result included. One
    /// with no outcome is in progress and later closes with
    /// [`ThreadEvent::ItemClosed`].
    ItemRecorded {
        turn: TurnId,
        item: ItemId,
        content: ProviderContent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<ItemOutcome>,
    },
    /// An item recorded in progress ended.
    ItemClosed {
        turn: TurnId,
        item: ItemId,
        outcome: ItemOutcome,
    },
    RequestOpened {
        turn: TurnId,
        request: RequestId,
        details: RequestDetails,
    },
    RequestResolved {
        turn: TurnId,
        request: RequestId,
        resolution: RequestResolution,
    },
    /// The turn's usage so far. Replaces the previous report.
    UsageRecorded {
        turn: TurnId,
        usage: Usage,
    },
    /// The provider dropped the turn's prompt without acting on it.
    PromptDropped {
        turn: TurnId,
    },
    TurnFinishing {
        turn: TurnId,
        outcome: TurnOutcome,
    },
    TurnSettled {
        turn: TurnId,
        checkpoint: TurnCheckpoint,
    },
}
