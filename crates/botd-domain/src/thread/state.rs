//! The thread read model and the stream state `decide` reads and `apply` folds into.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hops::Hops;
use crate::id::{
    BotId, InboxId, ItemId, NativeThreadRef, ProfileId, ProjectId, RequestId, StreamVersion,
    ThreadId, Timestamp, TurnId,
};
use crate::rejection::Rejection;

use super::{Decision, GatedTool, InboxEntry, InboxState};
use crate::vocab::{
    ItemContent, ItemOutcome, ItemResult, ItemStatus, ModelSelection, PermissionMode, Priming,
    RequestDetails, RequestResolution, ThreadOrigin, ThreadRole, ThreadSpec, Tools, TurnCheckpoint,
    TurnOutcome, Usage,
};

/// The phases of `state.engine::thread_run`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TurnPhase {
    Queued,
    Starting,
    Running,
    WaitingOnUser,
    Finishing,
    Completed,
    Interrupted,
    Failed,
    /// A client cancelled the turn while it was queued. It never started.
    Cancelled,
}

/// What a thread is doing, as one word.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    /// A turn has started and has not ended.
    Running,
    /// A turn has started and waits for the person.
    Waiting,
    /// No turn runs, and a turn or a message waits for one.
    Queued,
    Idle,
}

impl ThreadState {
    /// The word the wire writes.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Queued => "queued",
            Self::Idle => "idle",
        }
    }
}

/// How the last turn that ended, ended.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LastOutcome {
    Completed,
    Failed,
    Interrupted,
    /// A client cancelled the turn before it started.
    Cancelled,
}

impl LastOutcome {
    /// The word the wire writes.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }
}

impl TurnPhase {
    /// Started and then ended. A cancelled turn never started, so it is not settled.
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Completed | Self::Interrupted | Self::Failed)
    }

    /// How a turn that ended in this phase ended. `None` while it has not.
    pub const fn ended_as(self) -> Option<LastOutcome> {
        match self {
            Self::Completed => Some(LastOutcome::Completed),
            Self::Failed => Some(LastOutcome::Failed),
            Self::Interrupted => Some(LastOutcome::Interrupted),
            Self::Cancelled => Some(LastOutcome::Cancelled),
            Self::Queued
            | Self::Starting
            | Self::Running
            | Self::WaitingOnUser
            | Self::Finishing => None,
        }
    }

    /// Nothing more happens to the turn: it settled or was cancelled.
    pub const fn is_terminal(self) -> bool {
        self.is_settled() || matches!(self, Self::Cancelled)
    }

    /// Started and not yet settled. At most one turn of a thread is in such a phase.
    pub const fn is_in_flight(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Running | Self::WaitingOnUser | Self::Finishing
        )
    }
}

/// The settings a turn started with.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TurnSettings {
    pub profile: ProfileId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
}

/// A running turn with an open request is waiting on the user, so that phase
/// has no state of its own.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(
    into = "super::snapshot::TurnStateForm",
    from = "super::snapshot::TurnStateForm"
)]
pub(super) enum TurnState {
    Queued,
    Starting,
    Running,
    Finishing(TurnOutcome),
    Settled(TurnOutcome, TurnCheckpoint),
    Cancelled,
}

/// Read model of one turn.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Turn {
    pub(super) id: TurnId,
    pub(super) ordinal: u32,
    pub(super) prompt: ItemId,
    #[cfg_attr(feature = "schema", schemars(with = "super::snapshot::TurnStateForm"))]
    pub(super) state: TurnState,
    pub(super) settings: Option<TurnSettings>,
    pub(super) interrupt_requested: bool,
    /// The harness confirmed it started the turn.
    pub(super) ran: bool,
    /// The inbox item this turn delivers, if it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) carries: Option<InboxId>,
    /// How many steps between bots led to this turn. A person's message is
    /// none, and an item's is carried on to the turn that delivers it.
    #[serde(default, skip_serializing_if = "Hops::is_zero")]
    pub(super) hops: Hops,
    /// The harness dropped the prompt without acting on it.
    pub(super) prompt_dropped: bool,
    pub(super) usage: Option<Usage>,
    /// What the memory server offered the turn, when the turn's bot has memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) priming: Option<Priming>,
    /// Items of this turn still in progress, in the order they opened.
    #[serde(skip)]
    pub(super) open_items: Vec<ItemId>,
    /// Requests of this turn still open, in the order they opened.
    #[serde(skip)]
    pub(super) open_requests: Vec<RequestId>,
}

impl Turn {
    pub const fn id(&self) -> TurnId {
        self.id
    }

    /// 1-based position of the turn in its thread.
    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// The user message that queued this turn.
    pub const fn prompt(&self) -> ItemId {
        self.prompt
    }

    pub const fn phase(&self) -> TurnPhase {
        match &self.state {
            TurnState::Queued => TurnPhase::Queued,
            TurnState::Starting => TurnPhase::Starting,
            TurnState::Running if self.open_requests.is_empty() => TurnPhase::Running,
            TurnState::Running => TurnPhase::WaitingOnUser,
            TurnState::Finishing(_) => TurnPhase::Finishing,
            TurnState::Settled(TurnOutcome::Completed, _) => TurnPhase::Completed,
            TurnState::Settled(TurnOutcome::Interrupted, _) => TurnPhase::Interrupted,
            TurnState::Settled(TurnOutcome::Failed { .. }, _) => TurnPhase::Failed,
            TurnState::Cancelled => TurnPhase::Cancelled,
        }
    }

    /// The outcome, once the turn is finishing or settled.
    pub const fn outcome(&self) -> Option<&TurnOutcome> {
        match &self.state {
            TurnState::Finishing(outcome) | TurnState::Settled(outcome, _) => Some(outcome),
            _ => None,
        }
    }

    /// The turn-end checkpoint, once the turn is settled.
    pub const fn checkpoint(&self) -> Option<&TurnCheckpoint> {
        match &self.state {
            TurnState::Settled(_, checkpoint) => Some(checkpoint),
            _ => None,
        }
    }

    /// The settings the turn started with, once it has started.
    pub const fn settings(&self) -> Option<&TurnSettings> {
        self.settings.as_ref()
    }

    /// Whether a client asked to interrupt the turn. While the turn has not
    /// finished, the engine owes the harness an interrupt.
    pub const fn interrupt_requested(&self) -> bool {
        self.interrupt_requested
    }

    /// Whether the harness confirmed it started the turn, so it received
    /// the prompt. A turn that ended before that, or that recovery settled
    /// first, may never have reached the harness.
    pub const fn reached_running(&self) -> bool {
        self.ran
    }

    /// The inbox item this turn delivers, when its message is one.
    pub const fn carries(&self) -> Option<InboxId> {
        self.carries
    }

    /// How many steps between bots led to this turn.
    pub const fn hops(&self) -> Hops {
        self.hops
    }

    /// Whether the harness said it dropped the prompt without acting on it.
    pub const fn prompt_dropped(&self) -> bool {
        self.prompt_dropped
    }

    /// The prompt reached the agent: the turn ran and the harness did not
    /// drop it.
    pub const fn prompt_delivered(&self) -> bool {
        self.ran && !self.prompt_dropped
    }

    /// The latest running total the harness reported.
    /// What the memory server offered this turn, when it was primed.
    pub const fn priming(&self) -> Option<&Priming> {
        self.priming.as_ref()
    }

    pub const fn usage(&self) -> Option<Usage> {
        self.usage
    }
}

/// Read model of one transcript item.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Item {
    pub(super) id: ItemId,
    pub(super) turn: TurnId,
    pub(super) content: ItemContent,
    /// `None` while the item is in progress.
    pub(super) outcome: Option<ItemOutcome>,
}

impl Item {
    pub const fn id(&self) -> ItemId {
        self.id
    }

    pub const fn turn(&self) -> TurnId {
        self.turn
    }

    pub const fn content(&self) -> &ItemContent {
        &self.content
    }

    pub fn status(&self) -> ItemStatus {
        self.outcome
            .as_ref()
            .map_or(ItemStatus::InProgress, |o| o.status.into())
    }

    /// How the item ended, once it has.
    pub const fn outcome(&self) -> Option<&ItemOutcome> {
        self.outcome.as_ref()
    }

    /// What the item produced, once it ended with a result.
    pub fn result(&self) -> Option<&ItemResult> {
        self.outcome.as_ref().and_then(|o| o.result.as_ref())
    }
}

/// Read model of one harness approval or question.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Request {
    pub(super) id: RequestId,
    pub(super) turn: TurnId,
    pub(super) details: RequestDetails,
    pub(super) resolution: Option<RequestResolution>,
}

impl Request {
    pub const fn id(&self) -> RequestId {
        self.id
    }

    pub const fn turn(&self) -> TurnId {
        self.turn
    }

    pub const fn details(&self) -> &RequestDetails {
        &self.details
    }

    /// `None` while the request is open.
    pub const fn resolution(&self) -> Option<&RequestResolution> {
        self.resolution.as_ref()
    }

    pub const fn is_open(&self) -> bool {
        self.resolution.is_none()
    }
}

/// Records in the order they were added, with an index from id to position
/// and the stream version of the event that last changed each record.
///
/// The only ways to change a record, [`push`](Self::push) and
/// [`edit`](Self::edit), stamp it, so [`changed_after`](Self::changed_after)
/// cannot miss a change. A reducer checks an event fits before it edits, so
/// an ignored event stamps nothing.
///
/// The index is a `BTreeMap` because a `HashMap`'s default hasher is seeded
/// from the operating system, and this crate reads no random source.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Indexed<K, V> {
    records: Vec<V>,
    changed: Vec<StreamVersion>,
    index: BTreeMap<K, usize>,
}

impl<K: Ord + Copy, V> Indexed<K, V> {
    pub(super) const fn new() -> Self {
        Self {
            records: Vec::new(),
            changed: Vec::new(),
            index: BTreeMap::new(),
        }
    }

    /// Records in order, each stamped as changed at `version`.
    pub(super) fn from_records(
        records: Vec<V>,
        id: impl Fn(&V) -> K,
        version: StreamVersion,
    ) -> Self {
        let index = records
            .iter()
            .enumerate()
            .map(|(n, r)| (id(r), n))
            .collect();
        Self {
            changed: vec![version; records.len()],
            records,
            index,
        }
    }

    pub(super) fn get(&self, id: K) -> Option<&V> {
        self.index.get(&id).map(|&n| &self.records[n])
    }

    /// The record, stamped as changed by the event at `version`.
    pub(super) fn edit(&mut self, id: K, version: StreamVersion) -> Option<&mut V> {
        let &n = self.index.get(&id)?;
        self.changed[n] = version;
        Some(&mut self.records[n])
    }

    /// The records changed by an event after `version`, with their positions.
    pub(super) fn changed_after(
        &self,
        version: StreamVersion,
    ) -> impl Iterator<Item = (usize, &V)> {
        self.changed
            .iter()
            .zip(&self.records)
            .enumerate()
            .filter(move |(_, (at, _))| **at > version)
            .map(|(n, (_, record))| (n, record))
    }

    pub(super) fn contains(&self, id: K) -> bool {
        self.index.contains_key(&id)
    }

    pub(super) fn len(&self) -> usize {
        self.records.len()
    }

    /// Appends a record whose id is not yet present, added by the event at `version`.
    pub(super) fn push(&mut self, id: K, record: V, version: StreamVersion) {
        debug_assert!(!self.contains(id));
        self.index.insert(id, self.records.len());
        self.records.push(record);
        self.changed.push(version);
    }

    pub(super) fn as_slice(&self) -> &[V] {
        &self.records
    }

    /// Panics unless the index maps each record's id to its position and nothing else.
    fn assert_indexed(&self, id: impl Fn(&V) -> K)
    where
        K: std::fmt::Debug,
    {
        assert_eq!(self.index.len(), self.records.len(), "index size");
        assert_eq!(self.changed.len(), self.records.len(), "stamps");
        for (n, record) in self.records.iter().enumerate() {
            assert_eq!(
                self.index.get(&id(record)),
                Some(&n),
                "index of {:?}",
                id(record)
            );
        }
    }
}

/// A thread's native conversation and the profile that issued
/// its reference.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NativeBinding {
    pub profile: ProfileId,
    pub native: NativeThreadRef,
}

/// Read model of one thread.
///
/// Its serialized form holds the records and leaves out what they imply,
/// which deserializing rebuilds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(into = "super::snapshot::ThreadForm")]
pub struct Thread {
    pub(super) id: ThreadId,
    pub(super) project: ProjectId,
    pub(super) title: String,
    pub(super) profile: ProfileId,
    pub(super) model: ModelSelection,
    pub(super) permission_mode: PermissionMode,
    pub(super) tools: Tools,
    pub(super) origin: ThreadOrigin,
    pub(super) ask_before: Vec<GatedTool>,
    pub(super) opened_by: Option<BotId>,
    pub(super) role: ThreadRole,
    pub(super) native: Option<NativeBinding>,
    pub(super) archived: bool,
    pub(super) created_at: Timestamp,
    pub(super) last_activity_at: Timestamp,
    pub(super) turns: Indexed<TurnId, Turn>,
    /// The position of the oldest queued turn, or the number of turns when
    /// none is queued. Every turn before it has started or was cancelled.
    pub(super) queue_head: usize,
    /// The position of the turn that started last. Turns start in queue
    /// order, so it is the only one that can be in flight.
    pub(super) last_started: Option<usize>,
    /// What the thread has been given to read, oldest first.
    pub(super) inbox: Vec<InboxEntry>,
    /// What the thread asked the person, oldest first.
    pub(super) decisions: Vec<Decision>,
    pub(super) items: Indexed<ItemId, Item>,
    pub(super) requests: Indexed<RequestId, Request>,
}

impl Thread {
    pub const fn id(&self) -> ThreadId {
        self.id
    }

    pub const fn project(&self) -> ProjectId {
        self.project
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub const fn profile(&self) -> &ProfileId {
        &self.profile
    }

    /// The model the next turn starts with.
    pub const fn model(&self) -> &ModelSelection {
        &self.model
    }

    /// The permission mode the next turn starts with.
    pub const fn permission_mode(&self) -> PermissionMode {
        self.permission_mode
    }

    /// The kinds of tool the agent may use.
    pub const fn tools(&self) -> &Tools {
        &self.tools
    }

    pub const fn origin(&self) -> ThreadOrigin {
        self.origin
    }

    /// The steps held for the person's yes in this thread on top of its
    /// bot's.
    pub fn ask_before(&self) -> &[GatedTool] {
        &self.ask_before
    }

    /// The bot that opened the thread, for a session a bot's agent opened.
    pub const fn opened_by(&self) -> Option<BotId> {
        self.opened_by
    }

    /// What the thread is for: a session, or part of a bot.
    pub const fn role(&self) -> ThreadRole {
        self.role
    }

    /// What the thread was made of, as it stands: the title, the model and
    /// the permission mode are the ones it has now.
    pub fn spec(&self) -> ThreadSpec {
        ThreadSpec {
            project: self.project,
            title: self.title.clone(),
            profile: self.profile.clone(),
            model: self.model.clone(),
            permission_mode: self.permission_mode,
            tools: self.tools.clone(),
            origin: self.origin,
            ask_before: self.ask_before.clone(),
            opened_by: self.opened_by,
        }
    }

    /// The harness's name for the thread's conversation, once a harness
    /// named one, with the profile that named it.
    pub const fn native_thread(&self) -> Option<&NativeBinding> {
        self.native.as_ref()
    }

    /// The conversation a new process of `harness` resumes: the bound
    /// reference if that profile issued it. Another profile's reference
    /// means nothing to this one and is never offered to it.
    pub fn resumable_by(&self, profile: &ProfileId) -> Option<&NativeThreadRef> {
        self.native
            .as_ref()
            .filter(|b| &b.profile == profile)
            .map(|b| &b.native)
    }

    pub const fn is_archived(&self) -> bool {
        self.archived
    }

    /// When the thread was created.
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// When the last event that changed the thread was recorded.
    pub const fn last_activity_at(&self) -> Timestamp {
        self.last_activity_at
    }

    /// Turns in order, oldest first.
    pub fn turns(&self) -> &[Turn] {
        self.turns.as_slice()
    }

    /// Transcript items in the order they were first recorded.
    pub fn items(&self) -> &[Item] {
        self.items.as_slice()
    }

    /// Requests in the order they were opened.
    pub fn requests(&self) -> &[Request] {
        self.requests.as_slice()
    }

    /// The turns an event after stream version `version` changed, oldest first.
    ///
    /// With the version a batch was decided against, these are the turns the
    /// batch changed. A store writes their rows and no others.
    pub fn turns_changed_after(&self, version: StreamVersion) -> impl Iterator<Item = &Turn> {
        self.turns.changed_after(version).map(|(_, turn)| turn)
    }

    /// The items an event after `version` changed, with their transcript positions.
    pub fn items_changed_after(
        &self,
        version: StreamVersion,
    ) -> impl Iterator<Item = (usize, &Item)> {
        self.items.changed_after(version)
    }

    /// The requests an event after `version` changed, with their positions.
    pub fn requests_changed_after(
        &self,
        version: StreamVersion,
    ) -> impl Iterator<Item = (usize, &Request)> {
        self.requests.changed_after(version)
    }

    pub fn turn(&self, id: TurnId) -> Option<&Turn> {
        self.turns.get(id)
    }

    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items.get(id)
    }

    pub fn request(&self, id: RequestId) -> Option<&Request> {
        self.requests.get(id)
    }

    /// The turn that has started and not settled, if any.
    pub fn in_flight_turn(&self) -> Option<&Turn> {
        let last_started = self.last_started?;
        Some(&self.turns()[last_started]).filter(|t| t.phase().is_in_flight())
    }

    /// What the thread is doing: a turn runs or waits for the person, a
    /// turn or a message waits for a turn to run, or nothing does.
    pub fn state(&self) -> ThreadState {
        if let Some(turn) = self.in_flight_turn() {
            return if turn.phase() == TurnPhase::WaitingOnUser {
                ThreadState::Waiting
            } else {
                ThreadState::Running
            };
        }
        let queued = self
            .next_queued_turn()
            .is_some_and(|t| t.phase() == TurnPhase::Queued);
        let pending = self
            .inbox()
            .iter()
            .any(|e| self.inbox_state(e) == InboxState::Pending);
        if queued || pending {
            ThreadState::Queued
        } else {
            ThreadState::Idle
        }
    }

    /// How the last turn that ended, ended.
    pub fn last_outcome(&self) -> Option<LastOutcome> {
        self.turns().iter().rev().find_map(|t| t.phase().ended_as())
    }

    /// The oldest queued turn, which is the next to start. A cancelled turn
    /// is never next.
    pub fn next_queued_turn(&self) -> Option<&Turn> {
        self.turns().get(self.queue_head)
    }

    pub(super) fn known_turn(&self, id: TurnId) -> Result<&Turn, Rejection> {
        self.turn(id).ok_or(Rejection::TurnNotFound { turn: id })
    }
}

/// The state of one thread stream: what `decide` reads and `apply` folds into.
///
/// Its serialized form is what a thread snapshot carries; reading it back
/// rebuilds the indexes, each record stamped as changed at the stream's
/// version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(from = "super::snapshot::ThreadStreamForm")]
pub struct ThreadStream {
    pub(super) id: ThreadId,
    /// The version of the last event folded in.
    pub(super) version: StreamVersion,
    /// `None` until the thread is created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) thread: Option<Thread>,
}

impl ThreadStream {
    pub const fn new(id: ThreadId) -> Self {
        Self {
            id,
            version: StreamVersion(0),
            thread: None,
        }
    }

    pub const fn id(&self) -> ThreadId {
        self.id
    }

    /// The version `decide` ran against, which the store checks at commit.
    pub const fn version(&self) -> StreamVersion {
        self.version
    }

    pub const fn thread(&self) -> Option<&Thread> {
        self.thread.as_ref()
    }

    /// Panics unless the indexes and per-turn open lists agree with the
    /// records they summarize. For tests: `apply` keeps this after every
    /// event, applied or ignored.
    #[doc(hidden)]
    pub fn assert_consistent(&self) {
        let Some(thread) = &self.thread else { return };
        thread.turns.assert_indexed(|t| t.id);
        thread.items.assert_indexed(|i| i.id);
        thread.requests.assert_indexed(|r| r.id);
        for turn in thread.turns() {
            let open_items: Vec<ItemId> = thread
                .items()
                .iter()
                .filter(|i| i.turn == turn.id && i.status().is_open())
                .map(Item::id)
                .collect();
            assert_eq!(turn.open_items, open_items, "open items of {}", turn.id);
            let open_requests: Vec<RequestId> = thread
                .requests()
                .iter()
                .filter(|r| r.turn == turn.id && r.is_open())
                .map(Request::id)
                .collect();
            assert_eq!(
                turn.open_requests, open_requests,
                "open requests of {}",
                turn.id
            );
        }
        let queued = |t: &Turn| t.state == TurnState::Queued;
        let started = |t: &Turn| !queued(t) && t.state != TurnState::Cancelled;
        let head = thread
            .turns()
            .iter()
            .position(queued)
            .unwrap_or(thread.turns.len());
        assert_eq!(thread.queue_head, head, "queue head");
        assert_eq!(
            thread.last_started,
            thread.turns().iter().rposition(started),
            "last started turn"
        );
        assert!(
            !thread.turns()[head..].iter().any(started),
            "turns start in queue order"
        );
    }
}
