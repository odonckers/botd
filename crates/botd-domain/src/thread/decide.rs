//! How a thread decides events for a command.

use crate::hops::Hops;
use crate::id::{InboxId, ItemId, RequestId, TurnId};
use crate::rejection::Rejection;
use crate::text::TextField;
use crate::vocab::{
    ClosedStatus, HarnessContent, InboxSource, ItemContent, ItemOutcome, Priming, RequestAnswer,
    RequestDetails, RequestResolution, ThreadRole, ThreadSpec, TurnCheckpoint, TurnOutcome, Usage,
    UserMessage,
};

use super::decision;
use super::{
    EngineCommand, FirstTurn, InboxState, Thread, ThreadCommand, ThreadEvent, ThreadStream, Turn,
    TurnPhase,
};

impl ThreadStream {
    /// Decides the events for a client command.
    ///
    /// A command whose goal already holds decides to no events, so dispatching
    /// it again right after it was applied changes nothing.
    pub fn decide(&self, command: &ThreadCommand) -> Result<Vec<ThreadEvent>, Rejection> {
        let Some(thread) = &self.thread else {
            return match command {
                ThreadCommand::Create { spec } => Ok(created(spec, ThreadRole::Session, None)),
                _ => Err(Rejection::NotCreated),
            };
        };
        match command {
            ThreadCommand::Create { spec } => thread.recreated(spec, ThreadRole::Session, None),
            ThreadCommand::Rename { title } => Ok(unless(&thread.title == title, || {
                ThreadEvent::ThreadRenamed {
                    title: title.clone(),
                }
            })),
            ThreadCommand::SetArchived { archived } => {
                Ok(unless(thread.archived == *archived, || {
                    if *archived {
                        ThreadEvent::ThreadArchived
                    } else {
                        ThreadEvent::ThreadUnarchived
                    }
                }))
            }
            ThreadCommand::SetPermissionMode { mode } => {
                Ok(unless(thread.permission_mode == *mode, || {
                    ThreadEvent::PermissionModeSet { mode: *mode }
                }))
            }
            ThreadCommand::SetModel { model } => {
                Ok(unless(&thread.model == model, || ThreadEvent::ModelSet {
                    model: model.clone(),
                }))
            }
            ThreadCommand::SendMessage {
                turn,
                item,
                message,
            } => send_message(thread, *turn, *item, message),
            ThreadCommand::CancelQueuedTurn { turn } => match thread.known_turn(*turn)?.phase() {
                TurnPhase::Queued => Ok(cancel_queued(thread.known_turn(*turn)?)),
                TurnPhase::Cancelled => Ok(vec![]),
                _ => Err(wrong_phase(thread, *turn)),
            },
            ThreadCommand::Interrupt { turn } => interrupt(thread, *turn),
            ThreadCommand::AnswerRequest { request, answer } => {
                answer_request(thread, *request, answer)
            }
            ThreadCommand::AnswerDecision { decision, answer } => {
                decision::answer(thread, *decision, answer)
            }
        }
    }

    /// Decides the events for a fact the engine records.
    ///
    /// Like [`decide`](Self::decide), a fact that already holds decides to no events.
    pub fn decide_engine(&self, command: &EngineCommand) -> Result<Vec<ThreadEvent>, Rejection> {
        let Some(thread) = self.thread.as_ref() else {
            return match command {
                EngineCommand::CreateForBot { spec, role, first } => {
                    Ok(created(spec, *role, first.as_ref()))
                }
                _ => Err(Rejection::NotCreated),
            };
        };
        match command {
            EngineCommand::CreateForBot { spec, role, first } => {
                thread.recreated(spec, *role, first.as_ref())
            }
            EngineCommand::QueueInbox {
                item,
                source,
                text,
                hops,
            } => queue_inbox(thread, *item, *source, text, *hops),
            EngineCommand::DeliverInbox { item, turn, prompt } => {
                deliver_inbox(thread, *item, *turn, *prompt)
            }
            EngineCommand::RaiseDecision {
                decision,
                question,
                raise,
            } => decision::raise(thread, *decision, question, raise),
            EngineCommand::WithdrawDecision { decision } => decision::withdraw(thread, *decision),
            EngineCommand::WithdrawDecisions { scope } => {
                Ok(decision::withdraw_where(thread, *scope))
            }
            EngineCommand::DropInbox { item } => drop_inbox(thread, *item),
            EngineCommand::StopWork => Ok(stop_work(thread)),
            EngineCommand::ArchiveReplaced => Ok(archive_replaced(thread)),
            EngineCommand::StartTurn { turn } => start_turn(thread, *turn),
            EngineCommand::RecordPriming { turn, priming } => {
                record_priming(thread, *turn, priming)
            }
            EngineCommand::ConfirmTurnStarted { turn } => match thread.known_turn(*turn)?.phase() {
                TurnPhase::Queued | TurnPhase::Cancelled => Err(wrong_phase(thread, *turn)),
                TurnPhase::Starting => Ok(vec![ThreadEvent::TurnRunning { turn: *turn }]),
                _ => Ok(vec![]),
            },
            EngineCommand::RecordItem {
                turn,
                item,
                content,
                outcome,
            } => record_item(thread, *turn, *item, content, outcome.as_ref()),
            EngineCommand::CloseItem {
                turn,
                item,
                outcome,
            } => close_item(thread, *turn, *item, outcome),
            EngineCommand::OpenRequest {
                turn,
                request,
                details,
            } => open_request(thread, *turn, *request, details),
            EngineCommand::WithdrawRequest { request } => withdraw_request(thread, *request),
            EngineCommand::RecordUsage { turn, usage } => record_usage(thread, *turn, usage),
            EngineCommand::BindNativeThread { profile, native } => {
                let bound = thread
                    .native
                    .as_ref()
                    .is_some_and(|b| &b.profile == profile && &b.native == native);
                Ok(unless(bound, || ThreadEvent::NativeThreadBound {
                    profile: profile.clone(),
                    native: native.clone(),
                }))
            }
            EngineCommand::ReportPromptDropped { turn } => {
                let found = thread.known_turn(*turn)?;
                match found.phase() {
                    _ if found.prompt_dropped => Ok(vec![]),
                    phase if phase.is_in_flight() => {
                        Ok(vec![ThreadEvent::PromptDropped { turn: *turn }])
                    }
                    _ => Err(wrong_phase(thread, *turn)),
                }
            }
            EngineCommand::ReportTurnEnded { turn, outcome } => {
                report_turn_ended(thread, *turn, outcome)
            }
            EngineCommand::SettleTurn { turn, checkpoint } => {
                match thread.known_turn(*turn)?.phase() {
                    TurnPhase::Finishing => Ok(settle(thread, *turn, checkpoint.clone())),
                    phase if phase.is_settled() => Ok(vec![]),
                    _ => Err(wrong_phase(thread, *turn)),
                }
            }
            EngineCommand::RecoverTurn { turn } => recover(thread, *turn),
        }
    }
}

/// Withdraws a request nothing answered, once.
fn withdraw_request(thread: &Thread, request: RequestId) -> Result<Vec<ThreadEvent>, Rejection> {
    let existing = thread
        .request(request)
        .ok_or(Rejection::RequestNotFound { request })?;
    Ok(unless(!existing.is_open(), || {
        ThreadEvent::RequestResolved {
            turn: existing.turn,
            request,
            resolution: RequestResolution::Withdrawn,
        }
    }))
}

/// A turn's usage, once and as it last stood.
fn record_usage(
    thread: &Thread,
    turn: TurnId,
    usage: &Usage,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread.known_turn(turn)?;
    if found.usage.as_ref() == Some(usage) {
        return Ok(vec![]);
    }
    let mut events = harness_output(thread, turn)?;
    events.push(ThreadEvent::UsageRecorded {
        turn,
        usage: *usage,
    });
    Ok(events)
}

/// A turn's priming, once and while it starts. Recording the one it has
/// holds; another one is refused, as the turn's prompt was written with the
/// first.
fn record_priming(
    thread: &Thread,
    turn: TurnId,
    priming: &Priming,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread.known_turn(turn)?;
    match found.phase() {
        _ if found.priming.as_ref() == Some(priming) => Ok(vec![]),
        TurnPhase::Starting if found.priming.is_none() => Ok(vec![ThreadEvent::TurnPrimed {
            turn,
            priming: priming.clone(),
        }]),
        _ => Err(wrong_phase(thread, turn)),
    }
}

/// The events that create a thread, and queue the message it starts from.
fn created(spec: &ThreadSpec, role: ThreadRole, first: Option<&FirstTurn>) -> Vec<ThreadEvent> {
    let mut events = vec![ThreadEvent::ThreadCreated {
        spec: spec.clone(),
        role,
    }];
    events.extend(first.map(|first| ThreadEvent::TurnQueued {
        turn: first.turn,
        item: first.item,
        message: first.message.clone(),
        carries: None,
        hops: first.hops,
    }));
    events
}

/// Adds an item to the inbox. An item that is there with the same source
/// and text holds; one with another is refused.
fn queue_inbox(
    thread: &Thread,
    item: InboxId,
    source: InboxSource,
    text: &str,
    hops: Hops,
) -> Result<Vec<ThreadEvent>, Rejection> {
    TextField::Message.require(text)?;
    match thread.inbox_entry(item) {
        None => Ok(vec![ThreadEvent::InboxQueued {
            item,
            source,
            text: text.to_owned(),
            hops,
        }]),
        Some(e) if e.source == source && e.text == text && e.hops == hops => Ok(vec![]),
        Some(_) => Err(Rejection::AlreadyExists),
    }
}

/// Gives up on an item no turn carries. An item dropped already holds.
fn drop_inbox(thread: &Thread, item: InboxId) -> Result<Vec<ThreadEvent>, Rejection> {
    let entry = thread
        .inbox_entry(item)
        .ok_or(Rejection::InboxItemNotFound { item })?;
    match thread.inbox_state(entry) {
        InboxState::Dropped => Ok(vec![]),
        InboxState::Pending => Ok(vec![ThreadEvent::InboxDropped { item }]),
        InboxState::InTurn | InboxState::Delivered => Err(Rejection::InboxItemNotPending { item }),
    }
}

/// The events that cancel a queued turn. The turn's inbox item, if it
/// carries one, goes with it: whoever cancels the turn means not to read it.
fn cancel_queued(turn: &Turn) -> Vec<ThreadEvent> {
    let mut events = vec![ThreadEvent::TurnCancelled { turn: turn.id() }];
    events.extend(
        turn.carries()
            .map(|item| ThreadEvent::InboxDropped { item }),
    );
    events
}

/// The events that end a thread's work: each queued turn is cancelled, the
/// turn in flight is interrupted, each item waiting in the inbox is dropped
/// and each decision it raised is withdrawn. A thread with nothing left to
/// stop decides to none.
fn stop_work(thread: &Thread) -> Vec<ThreadEvent> {
    let mut events: Vec<ThreadEvent> = thread
        .turns()
        .iter()
        .filter(|t| t.phase() == TurnPhase::Queued)
        .flat_map(cancel_queued)
        .collect();
    if let Some(turn) = thread.in_flight_turn() {
        events.extend(interrupt(thread, turn.id()).unwrap_or_default());
    }
    events.extend(
        thread
            .inbox()
            .iter()
            .filter(|e| thread.inbox_state(e) == InboxState::Pending)
            .map(|e| ThreadEvent::InboxDropped { item: e.id() }),
    );
    // Nobody needs an answer from a thread that stopped.
    events.extend(decision::withdraw_matching(thread, |_| true));
    events
}

/// The events that archive a thread a newer one replaced. What it asked the
/// person is withdrawn: its answer would go to a thread that reads nothing.
fn archive_replaced(thread: &Thread) -> Vec<ThreadEvent> {
    let mut events = unless(thread.archived, || ThreadEvent::ThreadArchived);
    events.extend(decision::withdraw_matching(thread, |_| true));
    events
}

/// Queues the turn that delivers the oldest undelivered inbox item. The
/// turn that already carries the item, under these ids, holds.
fn deliver_inbox(
    thread: &Thread,
    item: InboxId,
    turn: TurnId,
    prompt: ItemId,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let entry = thread
        .inbox_entry(item)
        .ok_or(Rejection::InboxItemNotFound { item })?;
    if thread.turn(turn).is_some_and(|t| t.carries == Some(item)) {
        return Ok(vec![]);
    }
    if thread.inbox_state(entry) != InboxState::Pending {
        return Err(Rejection::InboxItemNotPending { item });
    }
    if thread.next_inbox().map(super::InboxEntry::id) != Some(item) {
        return Err(Rejection::NotNextInInbox { item });
    }
    if thread.item(prompt).is_some() {
        return Err(Rejection::ItemConflict { item: prompt });
    }
    Ok(vec![ThreadEvent::TurnQueued {
        turn,
        item: prompt,
        message: UserMessage {
            text: entry.text.clone(),
            attachments: Vec::new(),
        },
        carries: Some(item),
        hops: entry.hops,
    }])
}

impl Thread {
    /// Whether a stop would change anything: a turn runs or waits, a message
    /// waits for a turn, or a decision is open. It is the rule that stops.
    pub fn has_work(&self) -> bool {
        !stop_work(self).is_empty()
    }

    /// Creating a thread that exists holds when it was made as asked, and
    /// is refused when the id belongs to another thread.
    fn recreated(
        &self,
        spec: &ThreadSpec,
        role: ThreadRole,
        first: Option<&FirstTurn>,
    ) -> Result<Vec<ThreadEvent>, Rejection> {
        let first_holds = first.is_none_or(|first| {
            self.turn(first.turn)
                .is_some_and(|t| t.prompt == first.item)
        });
        if self.role == role && &self.spec() == spec && first_holds {
            Ok(vec![])
        } else {
            Err(Rejection::AlreadyExists)
        }
    }
}

fn unless(holds: bool, event: impl FnOnce() -> ThreadEvent) -> Vec<ThreadEvent> {
    if holds { vec![] } else { vec![event()] }
}

fn wrong_phase(thread: &Thread, turn: TurnId) -> Rejection {
    match thread.turn(turn) {
        Some(t) => Rejection::WrongPhase {
            turn,
            phase: t.phase(),
        },
        None => Rejection::TurnNotFound { turn },
    }
}

/// Whether a harness may still report items and usage for a turn in this phase.
pub(super) const fn accepts_harness_output(phase: TurnPhase) -> bool {
    matches!(
        phase,
        TurnPhase::Running | TurnPhase::WaitingOnUser | TurnPhase::Finishing
    )
}

/// The events that must precede harness output for `turn`.
///
/// Output for a starting turn shows the harness started it, so the turn
/// moves to running first. Output for a queued or settled turn is refused.
fn harness_output(thread: &Thread, turn: TurnId) -> Result<Vec<ThreadEvent>, Rejection> {
    match thread.known_turn(turn)?.phase() {
        TurnPhase::Starting => Ok(vec![ThreadEvent::TurnRunning { turn }]),
        phase if accepts_harness_output(phase) => Ok(vec![]),
        _ => Err(wrong_phase(thread, turn)),
    }
}

fn send_message(
    thread: &Thread,
    turn: TurnId,
    item: ItemId,
    message: &UserMessage,
) -> Result<Vec<ThreadEvent>, Rejection> {
    if message.text.trim().is_empty() && message.attachments.is_empty() {
        return Err(Rejection::EmptyMessage);
    }
    if let Some(existing) = thread.turn(turn) {
        let same = existing.prompt == item
            && thread
                .item(item)
                .is_some_and(|i| matches!(&i.content, ItemContent::UserMessage(m) if m == message));
        return match existing.phase() {
            _ if !same => Err(Rejection::AlreadyExists),
            // The message was queued and then cancelled. Sending it again
            // would not queue it, so saying it was sent would be false.
            TurnPhase::Cancelled => Err(wrong_phase(thread, turn)),
            _ => Ok(vec![]),
        };
    }
    if thread.item(item).is_some() {
        return Err(Rejection::ItemConflict { item });
    }
    Ok(vec![ThreadEvent::TurnQueued {
        turn,
        item,
        message: message.clone(),
        carries: None,
        hops: Hops::ZERO,
    }])
}

fn interrupt(thread: &Thread, turn: TurnId) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread.known_turn(turn)?;
    let request = unless(found.interrupt_requested, || {
        ThreadEvent::InterruptRequested { turn }
    });
    match found.phase() {
        TurnPhase::Queued => Err(wrong_phase(thread, turn)),
        TurnPhase::Starting | TurnPhase::Running => Ok(request),
        // Nothing runs until the user answers, so the turn finishes now. The
        // harness still has to be told, which the recorded request says.
        TurnPhase::WaitingOnUser => {
            let mut events = request;
            events.extend(finish(found, TurnOutcome::Interrupted));
            Ok(events)
        }
        _ => Ok(vec![]),
    }
}

fn answer_request(
    thread: &Thread,
    request: RequestId,
    answer: &RequestAnswer,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let existing = thread
        .request(request)
        .ok_or(Rejection::RequestNotFound { request })?;
    match &existing.resolution {
        None if existing.details.accepts(answer) => Ok(vec![ThreadEvent::RequestResolved {
            turn: existing.turn,
            request,
            resolution: RequestResolution::Answered {
                answer: answer.clone(),
            },
        }]),
        None => Err(Rejection::AnswerDoesNotFit { request }),
        Some(RequestResolution::Answered { answer: given }) if given == answer => Ok(vec![]),
        Some(_) => Err(Rejection::RequestNotOpen { request }),
    }
}

fn start_turn(thread: &Thread, turn: TurnId) -> Result<Vec<ThreadEvent>, Rejection> {
    match thread.known_turn(turn)?.phase() {
        TurnPhase::Queued => {}
        TurnPhase::Cancelled => return Err(wrong_phase(thread, turn)),
        _ => return Ok(vec![]),
    }
    if let Some(other) = thread.in_flight_turn() {
        return Err(Rejection::AnotherTurnUnsettled { turn: other.id });
    }
    if thread.next_queued_turn().map(Turn::id) != Some(turn) {
        return Err(Rejection::NotNextInQueue { turn });
    }
    Ok(vec![ThreadEvent::TurnStarting {
        turn,
        profile: thread.profile.clone(),
        model: thread.model.clone(),
        permission_mode: thread.permission_mode,
    }])
}

/// Refuses an outcome that cannot end an item with this content.
fn check_outcome(
    item: ItemId,
    content: &HarnessContent,
    outcome: &ItemOutcome,
) -> Result<(), Rejection> {
    match &outcome.result {
        Some(result) if !result.fits(content) => Err(Rejection::ItemConflict { item }),
        None if !outcome.fits(content) => Err(Rejection::ResultMissing { item }),
        _ => Ok(()),
    }
}

fn record_item(
    thread: &Thread,
    turn: TurnId,
    item: ItemId,
    content: &HarnessContent,
    outcome: Option<&ItemOutcome>,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let mut events = harness_output(thread, turn)?;
    let conflict = Rejection::ItemConflict { item };
    let Some(existing) = thread.item(item) else {
        if let Some(outcome) = outcome {
            check_outcome(item, content, outcome)?;
        }
        events.push(ThreadEvent::ItemRecorded {
            turn,
            item,
            content: content.clone(),
            outcome: outcome.cloned(),
        });
        return Ok(events);
    };
    let ItemContent::Harness(recorded) = &existing.content else {
        return Err(conflict);
    };
    if existing.turn != turn || !recorded.same_kind(content) {
        return Err(conflict);
    }
    if recorded == content && existing.outcome.as_ref() == outcome {
        return Ok(vec![]);
    }
    if existing.status().is_open() && recorded != content {
        return Err(Rejection::ProgressNotStored { item });
    }
    // Recorded already, and closing goes through `CloseItem`.
    Err(conflict)
}

fn close_item(
    thread: &Thread,
    turn: TurnId,
    item: ItemId,
    outcome: &ItemOutcome,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let mut events = harness_output(thread, turn)?;
    let conflict = Rejection::ItemConflict { item };
    let existing = thread.item(item).ok_or(Rejection::ItemNotFound { item })?;
    let ItemContent::Harness(recorded) = &existing.content else {
        return Err(conflict);
    };
    if existing.turn != turn {
        return Err(conflict);
    }
    check_outcome(item, recorded, outcome)?;
    if existing.outcome.as_ref() == Some(outcome) {
        return Ok(vec![]);
    }
    if !existing.status().is_open() {
        return Err(conflict);
    }
    events.push(ThreadEvent::ItemClosed {
        turn,
        item,
        outcome: outcome.clone(),
    });
    Ok(events)
}

fn open_request(
    thread: &Thread,
    turn: TurnId,
    request: RequestId,
    details: &RequestDetails,
) -> Result<Vec<ThreadEvent>, Rejection> {
    if let Some(existing) = thread.request(request) {
        return if existing.turn == turn && &existing.details == details {
            Ok(vec![])
        } else {
            Err(Rejection::AlreadyExists)
        };
    }
    if thread.known_turn(turn)?.phase() == TurnPhase::Finishing {
        return Err(wrong_phase(thread, turn));
    }
    let mut events = harness_output(thread, turn)?;
    events.push(ThreadEvent::RequestOpened {
        turn,
        request,
        details: details.clone(),
    });
    Ok(events)
}

fn report_turn_ended(
    thread: &Thread,
    turn: TurnId,
    outcome: &TurnOutcome,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread.known_turn(turn)?;
    match found.phase() {
        TurnPhase::Queued | TurnPhase::Cancelled => Err(wrong_phase(thread, turn)),
        // A turn that never ran can only have failed to start.
        TurnPhase::Starting if !matches!(outcome, TurnOutcome::Failed { .. }) => {
            let mut events = vec![ThreadEvent::TurnRunning { turn }];
            events.extend(finish(found, outcome.clone()));
            Ok(events)
        }
        TurnPhase::Starting | TurnPhase::Running | TurnPhase::WaitingOnUser => {
            Ok(finish(found, outcome.clone()))
        }
        _ => Ok(vec![]),
    }
}

/// Moves an in-flight turn to finishing and expires its open requests.
fn finish(turn: &Turn, outcome: TurnOutcome) -> Vec<ThreadEvent> {
    let mut events = vec![ThreadEvent::TurnFinishing {
        turn: turn.id,
        outcome,
    }];
    events.extend(
        turn.open_requests
            .iter()
            .map(|&request| ThreadEvent::RequestResolved {
                turn: turn.id,
                request,
                resolution: RequestResolution::Expired,
            }),
    );
    events
}

/// Closes a turn's open items and settles it.
fn settle(thread: &Thread, turn: TurnId, checkpoint: TurnCheckpoint) -> Vec<ThreadEvent> {
    let open_items = thread.turn(turn).map_or(&[][..], |t| &t.open_items);
    let mut events: Vec<ThreadEvent> = open_items
        .iter()
        .map(|&item| ThreadEvent::ItemClosed {
            turn,
            item,
            outcome: ItemOutcome {
                status: ClosedStatus::Interrupted,
                result: None,
            },
        })
        .collect();
    events.push(ThreadEvent::TurnSettled { turn, checkpoint });
    events
}

fn recover(thread: &Thread, turn: TurnId) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread.known_turn(turn)?;
    match found.phase() {
        TurnPhase::Starting | TurnPhase::Running | TurnPhase::WaitingOnUser => {
            // Finishing changes no item, so the open items are the same after it.
            let mut events = finish(found, TurnOutcome::Interrupted);
            events.extend(settle(thread, turn, TurnCheckpoint::NotCaptured));
            Ok(events)
        }
        TurnPhase::Finishing => Ok(settle(thread, turn, TurnCheckpoint::NotCaptured)),
        _ => Ok(vec![]),
    }
}
