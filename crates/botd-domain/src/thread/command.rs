//! What clients and the engine ask of a thread.

use serde::{Deserialize, Serialize};

use super::decision::{DecisionAnswer, Raise, Withdraw};
use crate::hops::Hops;
use crate::id::{
    DecisionId, InboxId, ItemId, NativeThreadRef, ProviderInstanceId, RequestId, TurnId,
};
use crate::vocab::{
    InboxSource, ItemOutcome, ModelSelection, PermissionMode, Priming, ProviderContent,
    RequestAnswer, RequestDetails, ThreadRole, ThreadSpec, TurnCheckpoint, TurnOutcome, Usage,
    UserMessage,
};

/// What a client asks of a thread.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadCommand {
    /// Creates a session: a thread of no bot.
    Create {
        #[serde(flatten)]
        spec: ThreadSpec,
    },
    Rename {
        title: String,
    },
    SetArchived {
        archived: bool,
    },
    /// Takes effect from the next turn that starts.
    SetPermissionMode {
        mode: PermissionMode,
    },
    /// Takes effect from the next turn that starts.
    SetModel {
        model: ModelSelection,
    },
    /// Queues a new turn whose prompt is this message. The caller mints both ids.
    SendMessage {
        turn: TurnId,
        item: ItemId,
        message: UserMessage,
    },
    /// Cancels a turn that has not started. A turn that started is
    /// interrupted instead.
    CancelQueuedTurn {
        turn: TurnId,
    },
    Interrupt {
        turn: TurnId,
    },
    AnswerRequest {
        request: RequestId,
        answer: RequestAnswer,
    },
    /// Answers a decision an agent raised. The answer is queued in the
    /// thread's inbox in the same batch, so it reaches the agent whether or
    /// not the turn that asked is still running.
    AnswerDecision {
        decision: DecisionId,
        answer: DecisionAnswer,
    },
}

/// The message a worker thread starts from, and the turn it queues.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FirstTurn {
    pub turn: TurnId,
    pub item: ItemId,
    pub message: UserMessage,
    /// How many steps between bots led to the turn that started the worker.
    #[serde(default, skip_serializing_if = "Hops::is_zero")]
    pub hops: Hops,
}

/// What the engine records on a thread: provider facts, settling and recovery.
///
/// No variant answers a request. Only [`ThreadCommand::AnswerRequest`] does.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineCommand {
    /// Creates a thread that belongs to a bot. A client creates only
    /// sessions, with [`ThreadCommand::Create`].
    ///
    /// A worker is made with the message it starts from, `first`, queued in
    /// the same batch, so a worker never exists without its work.
    CreateForBot {
        #[serde(flatten)]
        spec: ThreadSpec,
        role: ThreadRole,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first: Option<FirstTurn>,
    },
    /// Adds an item to the inbox. Queueing one that is there holds.
    QueueInbox {
        item: InboxId,
        source: InboxSource,
        text: String,
        /// How many steps between bots led to the item.
        #[serde(default, skip_serializing_if = "Hops::is_zero")]
        hops: Hops,
    },
    /// Queues a turn that delivers the oldest inbox item no turn has
    /// delivered, with the item's text as its message. The caller mints both
    /// ids, and mints them from the item's attempt, so asking again queues
    /// no second turn.
    DeliverInbox {
        item: InboxId,
        turn: TurnId,
        prompt: ItemId,
    },
    /// Raises a decision on this thread: a question an agent asked, or an
    /// attention item botd raises. The caller mints `decision`, so asking
    /// again raises no second one. An attention item whose cause is already
    /// open holds.
    RaiseDecision {
        decision: DecisionId,
        question: String,
        #[serde(flatten)]
        raise: Raise,
    },
    /// The agent that raised the decision no longer needs it. Withdrawing
    /// one that is withdrawn holds.
    WithdrawDecision { decision: DecisionId },
    /// Takes back every open decision `scope` names, as when their task
    /// ended or the cause of an attention item is gone. A thread with none
    /// decides to no events.
    WithdrawDecisions { scope: Withdraw },
    /// Gives up on an inbox item no turn carries, so it is never read.
    /// Dropping one that is dropped holds.
    DropInbox { item: InboxId },
    /// Ends the thread's work, as when its task ends: each queued turn is
    /// cancelled, the turn in flight is interrupted, and each inbox item
    /// no turn carries is dropped. A thread with nothing to stop decides to
    /// no events.
    StopWork,
    /// Archives a thread the engine replaced, as a bot's standing thread
    /// that a newer one took the place of. A client archives with
    /// [`ThreadCommand::SetArchived`].
    ArchiveReplaced,
    /// Starts the oldest queued turn when no other turn is unsettled.
    StartTurn { turn: TurnId },
    /// The provider confirmed it started the turn.
    ///
    /// Any other output for a starting turn (an item, a request, usage, or a
    /// completed or interrupted end) confirms it too.
    ConfirmTurnStarted { turn: TurnId },
    /// Records a transcript item once, with its input.
    ///
    /// Record an item only once its input is final: a whole command, a tool
    /// call's complete arguments, a message's full text. Input still
    /// streaming is not stored and travels as deltas, if at all.
    ///
    /// An item still in progress has no `outcome` and ends with
    /// [`EngineCommand::CloseItem`]. An item that is already over, such as a
    /// message or a tool call whose result arrived with it, is recorded with
    /// its outcome, result included: a completed command or tool without a
    /// result is refused with [`Rejection::ResultMissing`](crate::Rejection::ResultMissing).
    RecordItem {
        turn: TurnId,
        item: ItemId,
        content: ProviderContent,
        outcome: Option<ItemOutcome>,
    },
    /// Ends an item recorded in progress, with what it produced.
    ///
    /// The result must fit the item's kind, and a completed command or tool
    /// must have one. The item's input is not repeated.
    CloseItem {
        turn: TurnId,
        item: ItemId,
        outcome: ItemOutcome,
    },
    /// The provider raised an approval or a question.
    OpenRequest {
        turn: TurnId,
        request: RequestId,
        details: RequestDetails,
    },
    /// The provider took a request back.
    WithdrawRequest { request: RequestId },
    /// The turn's usage so far, which replaces any earlier report.
    ///
    /// Report the turn's final usage before ending it: usage is accepted
    /// until the turn settles, and a report after that is rejected.
    RecordUsage { turn: TurnId, usage: Usage },
    /// The provider instance named the native conversation the thread runs
    /// in, which a new process of that instance resumes after a restart.
    BindNativeThread {
        provider: ProviderInstanceId,
        native: NativeThreadRef,
    },
    /// The memory server primed the starting turn. Recorded before the turn
    /// runs, so a restart still knows what the turn was told.
    RecordPriming { turn: TurnId, priming: Priming },
    /// The provider says it dropped the turn's prompt without acting on it,
    /// so the message never reached the agent.
    ReportPromptDropped { turn: TurnId },
    /// The provider reported the turn's terminal status, or its session died.
    ///
    /// A starting turn the provider reports completed or interrupted ran, so
    /// it passes through running. Only a failure, or recovery, finishes a
    /// turn that never ran.
    ReportTurnEnded { turn: TurnId, outcome: TurnOutcome },
    /// The turn-end checkpoint is recorded and the turn settles.
    SettleTurn {
        turn: TurnId,
        checkpoint: TurnCheckpoint,
    },
    /// After a restart: settles a turn left unsettled, with no checkpoint.
    RecoverTurn { turn: TurnId },
}
