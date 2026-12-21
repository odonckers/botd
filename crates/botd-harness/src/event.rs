//! The one event vocabulary every adapter emits.

use botd_domain::{
    Delta, EngineCommand, HarnessContent, ItemId, ItemOutcome, RequestDetails, RequestId, ThreadId,
    TurnId, TurnObservation, TurnOutcome, Usage,
};

/// What a harness session reports, translated from its native frames.
///
/// Ids are botd's own: the adapter maps native item and request ids to
/// [`ItemId`] and [`RequestId`] with [`crate::ids`], and tags each event with
/// the thread and turn the engine named when it started the turn.
///
/// The session's event channel ending means its process is gone. Before it
/// ends, every turn the session had open has been reported with
/// [`TurnEnded`](Self::TurnEnded).
#[derive(Clone, PartialEq, Debug)]
pub enum HarnessEvent {
    /// Replaces this active turn's ephemeral evidence. Never committed.
    CapabilitiesObserved {
        thread: ThreadId,
        turn: TurnId,
        observation: TurnObservation,
    },
    /// The session's lifecycle, set only from protocol signals.
    Status(SessionStatus),
    /// The harness confirmed it started the turn.
    TurnStarted { thread: ThreadId, turn: TurnId },
    /// A transcript item whose input is final. One that is already over
    /// carries its outcome; one still in progress ends with
    /// [`ItemClosed`](Self::ItemClosed).
    Item {
        thread: ThreadId,
        turn: TurnId,
        item: ItemId,
        content: HarnessContent,
        outcome: Option<ItemOutcome>,
    },
    ItemClosed {
        thread: ThreadId,
        turn: TurnId,
        item: ItemId,
        outcome: ItemOutcome,
    },
    /// An approval or a question the harness waits on.
    RequestOpened {
        thread: ThreadId,
        turn: TurnId,
        request: RequestId,
        details: RequestDetails,
    },
    /// The harness took a request back.
    RequestWithdrawn {
        thread: ThreadId,
        /// The turn that opened it, which its id is derived from.
        turn: TurnId,
        request: RequestId,
    },
    /// The turn's usage so far, as a running total.
    Usage {
        thread: ThreadId,
        turn: TurnId,
        usage: Usage,
    },
    /// Streaming text or command output. Published, never stored.
    Delta(Delta),
    /// The turn's terminal status.
    TurnEnded {
        thread: ThreadId,
        turn: TurnId,
        outcome: TurnOutcome,
        /// Whether the native thread can take another turn.
        disposition: ThreadDisposition,
        /// The harness dropped the prompt without acting on it.
        prompt_dropped: bool,
    },
}

/// The lifecycle of a session, `state.harness_api::session`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionStatus {
    Starting,
    Ready,
    Running,
    Waiting,
    Stopped,
    Error,
}

/// Whether a native thread can take another turn after a turn ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThreadDisposition {
    Reusable,
    /// The next turn needs a new session, and the native thread may need
    /// replacing.
    Broken,
}

impl HarnessEvent {
    /// The thread the event belongs to. A session status belongs to none.
    pub const fn thread(&self) -> Option<ThreadId> {
        match self {
            Self::Status(_) => None,
            Self::CapabilitiesObserved { thread, .. }
            | Self::TurnStarted { thread, .. }
            | Self::Item { thread, .. }
            | Self::ItemClosed { thread, .. }
            | Self::RequestOpened { thread, .. }
            | Self::RequestWithdrawn { thread, .. }
            | Self::Usage { thread, .. }
            | Self::TurnEnded { thread, .. } => Some(*thread),
            Self::Delta(delta) => Some(delta.thread),
        }
    }

    /// The facts the event records on its thread, in order, as one batch.
    /// Status, observations and deltas record nothing.
    ///
    /// Nothing the domain keeps is lost: the disposition is the only field
    /// left out, and it is live session state, not a fact about the thread.
    pub fn engine_commands(&self) -> Vec<EngineCommand> {
        match self.clone() {
            Self::CapabilitiesObserved { .. } | Self::Status(_) | Self::Delta(_) => vec![],
            Self::TurnStarted { turn, .. } => vec![EngineCommand::ConfirmTurnStarted { turn }],
            Self::Item {
                turn,
                item,
                content,
                outcome,
                ..
            } => vec![EngineCommand::RecordItem {
                turn,
                item,
                content,
                outcome,
            }],
            Self::ItemClosed {
                turn,
                item,
                outcome,
                ..
            } => vec![EngineCommand::CloseItem {
                turn,
                item,
                outcome,
            }],
            Self::RequestOpened {
                turn,
                request,
                details,
                ..
            } => vec![EngineCommand::OpenRequest {
                turn,
                request,
                details,
            }],
            Self::RequestWithdrawn { request, .. } => {
                vec![EngineCommand::WithdrawRequest { request }]
            }
            Self::Usage { turn, usage, .. } => vec![EngineCommand::RecordUsage { turn, usage }],
            Self::TurnEnded {
                turn,
                outcome,
                prompt_dropped,
                ..
            } => {
                let mut commands = Vec::with_capacity(2);
                if prompt_dropped {
                    commands.push(EngineCommand::ReportPromptDropped { turn });
                }
                commands.push(EngineCommand::ReportTurnEnded { turn, outcome });
                commands
            }
        }
    }
}

/// A remote harness can demonstrate that it asked for permission without
/// telling us which tools it offered or what the provider accepted.
/// Sending an answer alone cannot prove how the peer enforced it.
#[derive(Default)]
pub struct ApprovalEvidence {
    active: Option<(ThreadId, TurnId)>,
    asked: std::collections::BTreeSet<botd_domain::ToolKind>,
}

impl ApprovalEvidence {
    /// Call in the adapter's event order, before forwarding each event.
    pub fn observe(&mut self, event: &HarnessEvent) -> Option<HarnessEvent> {
        use botd_domain::{ApprovalAction, ObservationGap, ToolDecision, ToolKind};

        match event {
            HarnessEvent::TurnStarted { thread, turn } => {
                self.active = Some((*thread, *turn));
                self.asked.clear();
            }
            HarnessEvent::TurnEnded { thread, turn, .. }
                if self.active == Some((*thread, *turn)) =>
            {
                *self = Self::default();
            }
            HarnessEvent::RequestOpened {
                thread,
                turn,
                details: RequestDetails::Approval { action, .. },
                ..
            } if self.active == Some((*thread, *turn)) => {
                let kind = match action {
                    ApprovalAction::FileRead => ToolKind::Read,
                    ApprovalAction::FileChange => ToolKind::Edit,
                    ApprovalAction::Command => ToolKind::Shell,
                    ApprovalAction::Tool | ApprovalAction::Other => return None,
                };
                if self.asked.insert(kind) {
                    return Some(HarnessEvent::CapabilitiesObserved {
                        thread: *thread,
                        turn: *turn,
                        observation: TurnObservation {
                            offered: Err(ObservationGap::Unobserved),
                            provider: Err(ObservationGap::Unobserved),
                            enforcement: Ok(self
                                .asked
                                .iter()
                                .map(|&k| (k, ToolDecision::Asked))
                                .collect()),
                        },
                    });
                }
            }
            _ => {}
        }
        None
    }
}
