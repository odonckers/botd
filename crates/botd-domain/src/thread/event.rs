//! What happened to a thread.

use serde::{Deserialize, Serialize};

use super::decision::{DecisionAnswer, DecisionKind};
use crate::hops::Hops;
use crate::id::{
    DecisionId, InboxId, ItemId, NativeThreadRef, ProviderInstanceId, RequestId, TaskId, TurnId,
};
use crate::vocab::{
    InboxSource, ItemOutcome, ModelSelection, PermissionMode, Priming, ProviderContent,
    RequestDetails, RequestResolution, ThreadRole, ThreadSpec, TurnCheckpoint, TurnOutcome, Usage,
    UserMessage,
};

/// What happened to a thread. Stored forever.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadEvent {
    ThreadCreated {
        #[serde(flatten)]
        spec: ThreadSpec,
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
    /// Something for the thread to read, held in its inbox until the thread
    /// is free to. A turn that carries it delivers it.
    InboxQueued {
        item: InboxId,
        source: InboxSource,
        text: String,
        /// How many steps between bots led to the item, which the turn that
        /// delivers it carries on.
        #[serde(default, skip_serializing_if = "Hops::is_zero")]
        hops: Hops,
    },
    /// The thread gave up on an item before any turn delivered it: its
    /// turn was cancelled, or what it is about ended. It is never read.
    InboxDropped {
        item: InboxId,
    },
    /// A question for the person, or an item that needs them to act. It is
    /// open until [`ThreadEvent::DecisionAnswered`] or
    /// [`ThreadEvent::DecisionWithdrawn`].
    DecisionRaised {
        decision: DecisionId,
        #[serde(flatten)]
        kind: DecisionKind,
        /// The task the decision is about.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
        question: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
    },
    /// The person answered. The `InboxQueued` that carries the answer to the
    /// thread follows in the same batch.
    DecisionAnswered {
        decision: DecisionId,
        answer: DecisionAnswer,
    },
    /// The decision is no longer needed: its agent took it back, its task
    /// ended, or the cause of an attention item is gone.
    DecisionWithdrawn {
        decision: DecisionId,
    },
    /// A user message and the turn it queues. A turn that delivers an inbox
    /// item `carries` it, and its message is the item's text.
    TurnQueued {
        turn: TurnId,
        item: ItemId,
        message: UserMessage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carries: Option<InboxId>,
        /// How many steps between bots led to the turn: a person's message
        /// is none, and a turn that delivers an item has the item's.
        #[serde(default, skip_serializing_if = "Hops::is_zero")]
        hops: Hops,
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
    /// The memory server primed the turn, so the turn's reply can be
    /// reported back against what it was offered. Recorded while the turn
    /// starts, before the agent sees the message.
    TurnPrimed {
        turn: TurnId,
        priming: Priming,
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
