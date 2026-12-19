//! How an event changes a thread.

use crate::hops::Hops;
use crate::id::{InboxId, ItemId, RequestId, StreamVersion, Timestamp, TurnId};
use crate::ignored::Ignored;
use crate::vocab::{
    ClosedStatus, HarnessContent, InboxSource, ItemContent, ItemOutcome, RequestDetails,
    RequestResolution, TurnCheckpoint, TurnOutcome, UserMessage,
};

use super::decide::accepts_harness_output;
use super::decision;
use super::inbox::{InboxEntry, InboxState};
use super::state::{Indexed, Item, NativeBinding, Request, Turn, TurnSettings, TurnState};
use super::{Thread, ThreadEvent, ThreadStream, TurnPhase};

impl ThreadStream {
    /// Folds an event this build cannot read, as a client does with one
    /// of a kind a newer server added: it takes its version and changes
    /// nothing else, like an ignored event.
    pub fn skip(&mut self) {
        self.version = self.version.next();
    }

    /// Folds one event recorded at `at`.
    ///
    /// The version always advances, because the event holds its place in the
    /// log. An event that does not fit the state, such as a phase change along
    /// an edge the lifecycle does not have, changes nothing else and returns
    /// why. Every event `decide` produces fits the state it was decided against.
    pub fn apply(&mut self, event: &ThreadEvent, at: Timestamp) -> Result<(), Ignored> {
        self.version = self.version.next();
        if let ThreadEvent::ThreadCreated { spec, role } = event {
            if self.thread.is_some() {
                return Err(Ignored::AlreadyCreated);
            }
            self.thread = Some(Thread {
                id: self.id,
                project: spec.project,
                title: spec.title.clone(),
                profile: spec.profile.clone(),
                model: spec.model.clone(),
                permission_mode: spec.permission_mode,
                tools: spec.tools.clone(),
                origin: spec.origin,
                ask_before: spec.ask_before.clone(),
                opened_by: spec.opened_by,
                role: *role,
                native: None,
                archived: false,
                created_at: at,
                last_activity_at: at,
                turns: Indexed::new(),
                queue_head: 0,
                last_started: None,
                inbox: Vec::new(),
                decisions: Vec::new(),
                items: Indexed::new(),
                requests: Indexed::new(),
            });
            return Ok(());
        }
        let thread = self.thread.as_mut().ok_or(Ignored::NotCreated)?;
        apply_to_thread(thread, event, self.version, at)?;
        thread.last_activity_at = at;
        Ok(())
    }
}

/// Applies `event`, the stream's event at version `v`.
///
/// Every arm checks that the event fits before it changes anything: an
/// edit stamps the record with `v`, and an ignored event must leave no trace.
fn apply_to_thread(
    thread: &mut Thread,
    event: &ThreadEvent,
    v: StreamVersion,
    at: Timestamp,
) -> Result<(), Ignored> {
    match event {
        ThreadEvent::ThreadCreated { .. } => return Err(Ignored::AlreadyCreated),
        ThreadEvent::ThreadRenamed { title } => thread.title.clone_from(title),
        ThreadEvent::ThreadArchived => thread.archived = true,
        ThreadEvent::ThreadUnarchived => thread.archived = false,
        ThreadEvent::PermissionModeSet { mode } => thread.permission_mode = *mode,
        ThreadEvent::ModelSet { model } => thread.model.clone_from(model),
        ThreadEvent::NativeThreadBound { profile, native } => {
            thread.native = Some(NativeBinding {
                profile: profile.clone(),
                native: native.clone(),
            });
        }
        ThreadEvent::InboxQueued { .. } | ThreadEvent::InboxDropped { .. } => {
            fold_inbox(thread, event)?;
        }
        ThreadEvent::DecisionRaised { .. }
        | ThreadEvent::DecisionAnswered { .. }
        | ThreadEvent::DecisionWithdrawn { .. } => decision::fold(thread, event, at)?,
        ThreadEvent::TurnQueued {
            turn,
            item,
            message,
            carries,
            hops,
        } => queue_turn(thread, *turn, *item, message, *carries, *hops, v)?,
        ThreadEvent::TurnCancelled { turn } => cancel_turn(thread, *turn, v)?,
        ThreadEvent::TurnStarting {
            turn,
            profile,
            model,
            permission_mode,
        } => start_turn(
            thread,
            *turn,
            TurnSettings {
                profile: profile.clone(),
                model: model.clone(),
                permission_mode: *permission_mode,
            },
            v,
        )?,
        ThreadEvent::TurnPrimed { turn, priming } => {
            let t = turn_in(&mut thread.turns, *turn, v, |p| p == TurnPhase::Starting)?;
            t.priming = Some(priming.clone());
        }
        ThreadEvent::TurnRunning { turn } => {
            let t = turn_in(&mut thread.turns, *turn, v, |p| p == TurnPhase::Starting)?;
            t.state = TurnState::Running;
            t.ran = true;
        }
        ThreadEvent::PromptDropped { turn } => {
            turn_in(&mut thread.turns, *turn, v, TurnPhase::is_in_flight)?.prompt_dropped = true;
        }
        ThreadEvent::InterruptRequested { turn } => {
            let t = turn_in(&mut thread.turns, *turn, v, |p| {
                matches!(
                    p,
                    TurnPhase::Starting | TurnPhase::Running | TurnPhase::WaitingOnUser
                )
            })?;
            t.interrupt_requested = true;
        }
        ThreadEvent::ItemRecorded {
            turn,
            item,
            content,
            outcome,
        } => record_item(thread, *turn, *item, content, outcome.as_ref(), v)?,
        ThreadEvent::ItemClosed {
            turn,
            item,
            outcome,
        } => close_item(thread, *turn, *item, outcome, v)?,
        ThreadEvent::RequestOpened {
            turn,
            request,
            details,
        } => open_request(thread, *turn, *request, details, v)?,
        ThreadEvent::RequestResolved {
            turn,
            request,
            resolution,
        } => resolve_request(thread, *turn, *request, resolution, v)?,
        ThreadEvent::UsageRecorded { turn, usage } => {
            turn_in(&mut thread.turns, *turn, v, accepts_harness_output)?.usage = Some(*usage);
        }
        ThreadEvent::TurnFinishing { turn, outcome } => {
            // Only a failure or recovery finishes a turn that never ran; a
            // completed turn must have run.
            let t = turn_in(&mut thread.turns, *turn, v, |p| match p {
                TurnPhase::Starting => !matches!(outcome, TurnOutcome::Completed),
                TurnPhase::Running | TurnPhase::WaitingOnUser => true,
                _ => false,
            })?;
            t.state = TurnState::Finishing(outcome.clone());
        }
        ThreadEvent::TurnSettled { turn, checkpoint } => settle_turn(thread, *turn, checkpoint, v)?,
    }
    Ok(())
}

/// Cancels a queued turn: the harness never saw its prompt, so it did not
/// complete.
fn cancel_turn(thread: &mut Thread, turn: TurnId, v: StreamVersion) -> Result<(), Ignored> {
    let t = turn_in(&mut thread.turns, turn, v, |p| p == TurnPhase::Queued)?;
    t.state = TurnState::Cancelled;
    let prompt = t.prompt;
    if let Some(item) = thread.items.edit(prompt, v) {
        item.outcome = Some(ItemOutcome {
            status: ClosedStatus::Interrupted,
            result: None,
        });
    }
    advance_queue(thread);
    Ok(())
}

fn settle_turn(
    thread: &mut Thread,
    turn: TurnId,
    checkpoint: &TurnCheckpoint,
    v: StreamVersion,
) -> Result<(), Ignored> {
    let t = find_turn(&thread.turns, turn)?;
    let TurnState::Finishing(outcome) = &t.state else {
        return Err(wrong_phase(t));
    };
    if !t.open_items.is_empty() || !t.open_requests.is_empty() {
        return Err(Ignored::TurnHasOpenWork(turn));
    }
    let settled = TurnState::Settled(outcome.clone(), checkpoint.clone());
    edit_turn(&mut thread.turns, turn, v)?.state = settled;
    Ok(())
}

/// Folds an event about the inbox. An event about anything else changes
/// nothing.
fn fold_inbox(thread: &mut Thread, event: &ThreadEvent) -> Result<(), Ignored> {
    match event {
        ThreadEvent::InboxQueued {
            item,
            source,
            text,
            hops,
        } => queue_inbox(thread, *item, *source, text, *hops),
        ThreadEvent::InboxDropped { item } => drop_inbox(thread, *item),
        _ => Ok(()),
    }
}

fn queue_inbox(
    thread: &mut Thread,
    item: InboxId,
    source: InboxSource,
    text: &str,
    hops: Hops,
) -> Result<(), Ignored> {
    if thread.inbox_entry(item).is_some() {
        return Err(Ignored::InboxItemExists(item));
    }
    thread.inbox.push(InboxEntry {
        id: item,
        source,
        text: text.to_owned(),
        hops,
        carried_by: None,
        attempts: 0,
        dropped: false,
    });
    Ok(())
}

fn drop_inbox(thread: &mut Thread, item: InboxId) -> Result<(), Ignored> {
    let entry = thread
        .inbox_entry(item)
        .ok_or(Ignored::InboxItemNotFound(item))?;
    if thread.inbox_state(entry) != InboxState::Pending {
        return Err(Ignored::InboxItemNotPending(item));
    }
    if let Some(entry) = thread.inbox.iter_mut().rev().find(|e| e.id == item) {
        entry.dropped = true;
    }
    Ok(())
}

fn queue_turn(
    thread: &mut Thread,
    turn: TurnId,
    item: ItemId,
    message: &UserMessage,
    carries: Option<InboxId>,
    hops: Hops,
    v: StreamVersion,
) -> Result<(), Ignored> {
    if thread.turns.contains(turn) {
        return Err(Ignored::TurnExists(turn));
    }
    if thread.items.contains(item) {
        return Err(Ignored::ItemExists(item));
    }
    if let Some(id) = carries
        && thread.inbox_entry(id).is_none()
    {
        return Err(Ignored::InboxItemNotFound(id));
    }
    // From the last turn, not the count: a stream read from a snapshot
    // window holds only the latest turns.
    let ordinal = thread
        .turns()
        .last()
        .map_or(1, |t| t.ordinal.saturating_add(1));
    // With nothing queued the head is the end, so the new turn becomes the head.
    thread.turns.push(
        turn,
        Turn {
            id: turn,
            ordinal,
            prompt: item,
            state: TurnState::Queued,
            settings: None,
            interrupt_requested: false,
            ran: false,
            carries,
            hops,
            prompt_dropped: false,
            usage: None,
            priming: None,
            open_items: Vec::new(),
            open_requests: Vec::new(),
        },
        v,
    );
    if let Some(id) = carries
        && let Some(entry) = thread.inbox.iter_mut().rev().find(|e| e.id == id)
    {
        entry.carried_by = Some(turn);
        entry.attempts = entry.attempts.saturating_add(1);
    }
    thread.items.push(
        item,
        Item {
            id: item,
            turn,
            content: ItemContent::UserMessage(message.clone()),
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        },
        v,
    );
    Ok(())
}

/// Starts the next queued turn, if no other turn is in flight.
fn start_turn(
    thread: &mut Thread,
    turn: TurnId,
    settings: TurnSettings,
    v: StreamVersion,
) -> Result<(), Ignored> {
    find_turn(&thread.turns, turn)?;
    let next = thread.next_queued_turn().map(Turn::id);
    if thread.in_flight_turn().is_some() || next != Some(turn) {
        return Err(Ignored::NotNextInQueue(turn));
    }
    let t = edit_turn(&mut thread.turns, turn, v)?;
    t.state = TurnState::Starting;
    t.settings = Some(settings);
    thread.last_started = Some(thread.queue_head);
    advance_queue(thread);
    Ok(())
}

/// Moves the queue head past turns that are no longer queued.
fn advance_queue(thread: &mut Thread) {
    let turns = thread.turns.as_slice();
    while turns
        .get(thread.queue_head)
        .is_some_and(|t| t.state != TurnState::Queued)
    {
        thread.queue_head += 1;
    }
}

fn open_request(
    thread: &mut Thread,
    turn: TurnId,
    request: RequestId,
    details: &RequestDetails,
    v: StreamVersion,
) -> Result<(), Ignored> {
    if thread.requests.contains(request) {
        return Err(Ignored::RequestExists(request));
    }
    let t = turn_in(&mut thread.turns, turn, v, |p| {
        matches!(p, TurnPhase::Running | TurnPhase::WaitingOnUser)
    })?;
    t.open_requests.push(request);
    thread.requests.push(
        request,
        Request {
            id: request,
            turn,
            details: details.clone(),
            resolution: None,
        },
        v,
    );
    Ok(())
}

fn resolve_request(
    thread: &mut Thread,
    turn: TurnId,
    request: RequestId,
    resolution: &RequestResolution,
    v: StreamVersion,
) -> Result<(), Ignored> {
    let found = thread
        .requests
        .get(request)
        .filter(|r| r.turn == turn)
        .ok_or(Ignored::RequestNotFound(request))?;
    if !found.is_open() {
        return Err(Ignored::RequestNotOpen(request));
    }
    find_turn(&thread.turns, turn)?;
    if let Some(found) = thread.requests.edit(request, v) {
        found.resolution = Some(resolution.clone());
    }
    edit_turn(&mut thread.turns, turn, v)?
        .open_requests
        .retain(|&r| r != request);
    Ok(())
}

fn find_turn(turns: &Indexed<TurnId, Turn>, turn: TurnId) -> Result<&Turn, Ignored> {
    turns.get(turn).ok_or(Ignored::TurnNotFound(turn))
}

/// Edits a turn the caller has checked, stamping it with `v`.
fn edit_turn(
    turns: &mut Indexed<TurnId, Turn>,
    turn: TurnId,
    v: StreamVersion,
) -> Result<&mut Turn, Ignored> {
    turns.edit(turn, v).ok_or(Ignored::TurnNotFound(turn))
}

/// Edits the turn, if it is in a phase `allowed` accepts.
fn turn_in(
    turns: &mut Indexed<TurnId, Turn>,
    turn: TurnId,
    v: StreamVersion,
    allowed: impl FnOnce(TurnPhase) -> bool,
) -> Result<&mut Turn, Ignored> {
    check_phase(turns, turn, allowed)?;
    edit_turn(turns, turn, v)
}

/// Checks the turn exists and is in a phase `allowed` accepts.
fn check_phase(
    turns: &Indexed<TurnId, Turn>,
    turn: TurnId,
    allowed: impl FnOnce(TurnPhase) -> bool,
) -> Result<(), Ignored> {
    let t = find_turn(turns, turn)?;
    if allowed(t.phase()) {
        Ok(())
    } else {
        Err(wrong_phase(t))
    }
}

const fn wrong_phase(turn: &Turn) -> Ignored {
    Ignored::WrongPhase {
        turn: turn.id,
        phase: turn.phase(),
    }
}

fn record_item(
    thread: &mut Thread,
    turn: TurnId,
    item: ItemId,
    content: &HarnessContent,
    outcome: Option<&ItemOutcome>,
    v: StreamVersion,
) -> Result<(), Ignored> {
    check_phase(&thread.turns, turn, accepts_harness_output)?;
    if thread.items.contains(item) {
        return Err(Ignored::ItemExists(item));
    }
    match outcome {
        None => edit_turn(&mut thread.turns, turn, v)?.open_items.push(item),
        Some(outcome) if !outcome.fits(content) => return Err(Ignored::ItemConflict(item)),
        Some(_) => {}
    }
    thread.items.push(
        item,
        Item {
            id: item,
            turn,
            content: ItemContent::Harness(content.clone()),
            outcome: outcome.cloned(),
        },
        v,
    );
    Ok(())
}

fn close_item(
    thread: &mut Thread,
    turn: TurnId,
    item: ItemId,
    outcome: &ItemOutcome,
    v: StreamVersion,
) -> Result<(), Ignored> {
    check_phase(&thread.turns, turn, accepts_harness_output)?;
    let existing = thread.items.get(item).ok_or(Ignored::ItemNotFound(item))?;
    let ItemContent::Harness(content) = &existing.content else {
        return Err(Ignored::ItemConflict(item));
    };
    if existing.turn != turn || !existing.status().is_open() || !outcome.fits(content) {
        return Err(Ignored::ItemConflict(item));
    }
    if let Some(existing) = thread.items.edit(item, v) {
        existing.outcome = Some(outcome.clone());
    }
    edit_turn(&mut thread.turns, turn, v)?
        .open_items
        .retain(|&i| i != item);
    Ok(())
}
