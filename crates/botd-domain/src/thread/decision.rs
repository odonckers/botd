//! Decisions: what an agent asks of the person, or botd says needs the
//! person to act, held on the stream of the thread that raised it.
//!
//! A decision is durable. It is an event on the raising thread's stream, so
//! it stays open across restarts of the harness and of the server until it
//! is answered or withdrawn. The answer is an event on the same stream, with
//! the inbox item that carries the answer to the thread in the same batch,
//! so the answer cannot be recorded without reaching the thread.
//!
//! A harness's own approval or question is a [`Request`](super::Request)
//! and stays bound to its live session. The decision queue is both.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::hops::Hops;
use crate::id::{BotId, DecisionId, InboxId, TaskId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::text::TextField;
use crate::vocab::InboxSource;

use super::{Thread, ThreadEvent};

/// The most options a decision offers.
pub const MAX_OPTIONS: usize = 8;

/// The most decisions a thread may have open at once, so a runaway agent
/// cannot fill the queue. Attention items botd raises do not count.
pub const MAX_OPEN_DECISIONS: usize = 16;

/// Why botd raised an item that needs the person to act.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum Attention {
    /// The memory server could not be reached for a turn of a bot, which
    /// ran without its memory.
    MemoryUnreachable,
    /// The bot read a thought the person handed it and went idle without
    /// filing it.
    CaptureUnfiled { capture: InboxId },
    /// A chain of steps between bots passed `max_hops`, and `bot`, the bot
    /// whose thread this is, refused the step that would have gone on. The
    /// cause is over by itself, so the person only dismisses the item.
    HopLimit { bot: BotId },
}

impl Attention {
    /// What the person may answer, when this is an item they dismiss.
    pub const fn options(self) -> &'static [&'static str] {
        match self {
            Self::HopLimit { .. } => &["ok"],
            Self::MemoryUnreachable | Self::CaptureUnfiled { .. } => &[],
        }
    }
}

/// The tools an agent calls whose step botd can hold for the person's yes.
/// Each is the tool's name on the agent tool endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GatedTool {
    StartWorker,
    StartSession,
    ReadSession,
    MessageSession,
    StopSession,
    MessageBot,
    HandOffTask,
    Escalate,
    CreateBot,
    Configure,
    /// A step a newer botd wrote, which this one does not know. Its approval
    /// does nothing and says so.
    #[serde(other)]
    Unknown,
}

impl GatedTool {
    /// The tool's name on the agent tool endpoint.
    pub const fn name(self) -> &'static str {
        match self {
            Self::StartWorker => "start_worker",
            Self::StartSession => "start_session",
            Self::ReadSession => "read_session",
            Self::MessageSession => "message_session",
            Self::StopSession => "stop_session",
            Self::MessageBot => "message_bot",
            Self::HandOffTask => "hand_off_task",
            Self::Escalate => "escalate",
            Self::CreateBot => "create_bot",
            Self::Configure => "configure",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for GatedTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A step an agent asked for that waits for the person's yes: the tool that
/// does it and the arguments to call it with once the person says yes. What
/// the step is, shown whole, is the decision's question.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Gate {
    pub tool: GatedTool,
    pub arguments: serde_json::Value,
    /// How many steps between bots led to the turn that asked, which the
    /// step carries on when it is done.
    #[serde(default, skip_serializing_if = "Hops::is_zero")]
    pub hops: Hops,
}

/// The option that lets a gated step happen.
pub const APPROVE: &str = "approve";
/// The option that refuses it.
pub const DENY: &str = "deny";

/// What kind of item waits on the person.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionKind {
    /// An agent asked, and the person answers.
    Question,
    /// A step an agent asked for that botd holds. The person answers with
    /// [`APPROVE`] or [`DENY`], and a yes makes botd do the step.
    Approval { gate: Gate },
    /// botd says something needs an action. It leaves the queue when its
    /// cause is gone, and has an answer only when the person must say they
    /// saw it.
    Attention {
        #[serde(flatten)]
        cause: Attention,
    },
}

impl DecisionKind {
    pub const fn attention(&self) -> Option<Attention> {
        match self {
            Self::Question | Self::Approval { .. } => None,
            Self::Attention { cause } => Some(*cause),
        }
    }

    pub const fn gate(&self) -> Option<&Gate> {
        match self {
            Self::Approval { gate } => Some(gate),
            Self::Question | Self::Attention { .. } => None,
        }
    }

    /// Whether the person can answer it: a question or an approval always,
    /// and an item botd raised only when it offers an option to choose.
    pub const fn answerable(&self) -> bool {
        match self {
            Self::Question | Self::Approval { .. } => true,
            Self::Attention { cause } => !cause.options().is_empty(),
        }
    }

    /// What the person chooses between, when the kind fixes it.
    fn implied_options(&self) -> Vec<String> {
        match self {
            Self::Question => Vec::new(),
            Self::Approval { .. } => [APPROVE, DENY].map(str::to_owned).to_vec(),
            Self::Attention { cause } => cause.options().iter().map(|o| (*o).to_owned()).collect(),
        }
    }
}

/// What a decision is as it is raised, with what that kind takes: the task
/// and options of a question, the task and step of an approval, the cause of
/// an attention item. The options of the other two are theirs to fix, so a
/// command cannot say otherwise.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Raise {
    Question {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
    },
    /// A step that waits for the person's yes. Its options are [`APPROVE`]
    /// and [`DENY`], and the question is the whole step.
    Approval {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
        gate: Gate,
    },
    Attention {
        #[serde(flatten)]
        cause: Attention,
    },
}

impl Raise {
    /// What the decision is, once raised.
    fn kind(&self) -> DecisionKind {
        match self {
            Self::Question { .. } => DecisionKind::Question,
            Self::Approval { gate, .. } => DecisionKind::Approval { gate: gate.clone() },
            Self::Attention { cause } => DecisionKind::Attention { cause: *cause },
        }
    }

    pub const fn task(&self) -> Option<TaskId> {
        match self {
            Self::Question { task, .. } | Self::Approval { task, .. } => *task,
            Self::Attention { .. } => None,
        }
    }
}

/// How a person answers a decision.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionAnswer {
    /// One of the decision's options.
    Choose { option: String },
    /// Words of the person's own, which a decision with options takes too.
    Text { text: String },
}

impl DecisionAnswer {
    /// What the person said, as the agent reads it.
    pub fn said(&self) -> &str {
        match self {
            Self::Choose { option } => option,
            Self::Text { text } => text,
        }
    }
}

/// How a decision ended.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DecisionEnd {
    Answered,
    Withdrawn,
}

impl fmt::Display for DecisionEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Answered => "answered",
            Self::Withdrawn => "withdrawn",
        })
    }
}

/// Where a decision stands.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DecisionState {
    Open,
    Answered { answer: DecisionAnswer },
    Withdrawn,
}

/// Which open decisions a withdrawal takes back.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum Withdraw {
    /// Every question and approval that names the task: it ended, so nobody
    /// needs the answer.
    Task { task: TaskId },
    /// The attention items of this cause: the cause is gone.
    Attention {
        #[serde(flatten)]
        cause: Attention,
    },
}

impl Withdraw {
    fn takes(self, decision: &Decision) -> bool {
        match self {
            Self::Task { task } => {
                decision.kind.attention().is_none() && decision.task == Some(task)
            }
            Self::Attention { cause } => decision.kind.attention() == Some(cause),
        }
    }
}

/// Read model of one decision.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Decision {
    pub(super) id: DecisionId,
    pub(super) kind: DecisionKind,
    /// The task the decision is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) task: Option<TaskId>,
    pub(super) question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) options: Vec<String>,
    pub(super) raised_at: Timestamp,
    #[serde(flatten)]
    pub(super) state: DecisionState,
}

impl Decision {
    pub const fn id(&self) -> DecisionId {
        self.id
    }

    pub const fn kind(&self) -> &DecisionKind {
        &self.kind
    }

    pub const fn task(&self) -> Option<TaskId> {
        self.task
    }

    pub fn question(&self) -> &str {
        &self.question
    }

    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// The step that waits for the person's yes, when this is an approval.
    pub const fn gate(&self) -> Option<&Gate> {
        self.kind.gate()
    }

    /// Whether the person gave this approval: it was answered, and the
    /// answer was to choose [`APPROVE`].
    pub fn approved(&self) -> bool {
        self.kind.gate().is_some()
            && matches!(&self.state, DecisionState::Answered { answer } if is_approval(answer))
    }

    pub const fn raised_at(&self) -> Timestamp {
        self.raised_at
    }

    pub const fn state(&self) -> &DecisionState {
        &self.state
    }

    pub const fn is_open(&self) -> bool {
        matches!(self.state, DecisionState::Open)
    }

    /// What raising the decision again, on another thread, would say.
    pub fn as_raised(&self) -> Raise {
        match &self.kind {
            DecisionKind::Question => Raise::Question {
                task: self.task,
                options: self.options.clone(),
            },
            DecisionKind::Approval { gate } => Raise::Approval {
                task: self.task,
                gate: gate.clone(),
            },
            DecisionKind::Attention { cause } => Raise::Attention { cause: *cause },
        }
    }
}

impl DecisionId {
    /// The inbox item that carries this decision's answer to its thread.
    /// There is one answer to a decision, so the item has the decision's id.
    pub const fn answer_item(self) -> InboxId {
        InboxId::from_uuid(self.as_uuid())
    }
}

impl Thread {
    /// Every decision the thread raised, oldest first. A snapshot's window
    /// leaves out the ones that ended.
    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    pub fn decision(&self, id: DecisionId) -> Option<&Decision> {
        self.decisions.iter().rev().find(|d| d.id == id)
    }

    /// The decisions still waiting on the person, oldest first.
    pub fn open_decisions(&self) -> impl Iterator<Item = &Decision> {
        self.decisions.iter().filter(|d| d.is_open())
    }

    fn open_attention(&self, cause: Attention) -> Option<&Decision> {
        self.open_decisions()
            .find(|d| d.kind.attention() == Some(cause))
    }
}

/// What a question's options and the thread's open questions must hold.
fn check_open(thread: &Thread, options: &[String]) -> Result<(), Rejection> {
    if options.len() > MAX_OPTIONS {
        return Err(Rejection::TooManyOptions { limit: MAX_OPTIONS });
    }
    for option in options {
        TextField::Option.require(option)?;
    }
    let open = thread
        .open_decisions()
        .filter(|d| d.kind.attention().is_none())
        .count();
    if open >= MAX_OPEN_DECISIONS {
        return Err(Rejection::TooManyDecisions {
            limit: MAX_OPEN_DECISIONS,
        });
    }
    Ok(())
}

/// Raises a decision, once. An attention item whose cause is already open
/// holds, so the queue lists a cause once.
pub(super) fn raise(
    thread: &Thread,
    decision: DecisionId,
    question: &str,
    raise: &Raise,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let kind = raise.kind();
    let options = match raise {
        Raise::Question { options, .. } => options.clone(),
        Raise::Approval { .. } | Raise::Attention { .. } => kind.implied_options(),
    };
    if let Some(existing) = thread.decision(decision) {
        let same = existing.kind == kind
            && existing.task == raise.task()
            && existing.question == question
            && existing.options == options;
        return if same {
            Ok(vec![])
        } else {
            Err(Rejection::AlreadyExists)
        };
    }
    let field = match raise {
        Raise::Approval { .. } => TextField::Approval,
        Raise::Question { .. } | Raise::Attention { .. } => TextField::Question,
    };
    field.require(question)?;
    match raise {
        Raise::Attention { cause } if thread.open_attention(*cause).is_some() => {
            return Ok(vec![]);
        }
        Raise::Attention { .. } => {}
        Raise::Question { options, .. } => check_open(thread, options)?,
        Raise::Approval { .. } => check_open(thread, &[])?,
    }
    Ok(vec![ThreadEvent::DecisionRaised {
        decision,
        kind,
        task: raise.task(),
        question: question.to_owned(),
        // The options of an approval or an item botd raised are the kind's.
        options: match raise {
            Raise::Question { options, .. } => options.clone(),
            Raise::Approval { .. } | Raise::Attention { .. } => Vec::new(),
        },
    }])
}

/// Whether the person said yes: chose [`APPROVE`], and did not only say it.
fn is_approval(answer: &DecisionAnswer) -> bool {
    matches!(answer, DecisionAnswer::Choose { option } if option == APPROVE)
}

/// What the answer says to the thread that asked.
fn answer_text(decision: &Decision, answer: &DecisionAnswer) -> String {
    if decision.kind.gate().is_some() {
        return format!(
            "The person did not approve your step (decision {}, \"{}\"): {}. Nothing was done.",
            decision.id,
            decision.question.lines().next().unwrap_or(""),
            answer.said()
        );
    }
    format!(
        "The person answered your decision {} (\"{}\"): {}",
        decision.id,
        decision.question.lines().next().unwrap_or(""),
        answer.said()
    )
}

/// Answers an open question once, and queues the answer for the thread in
/// the same batch. The same answer again holds, and another is refused.
pub(super) fn answer(
    thread: &Thread,
    decision: DecisionId,
    answer: &DecisionAnswer,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread
        .decision(decision)
        .ok_or(Rejection::NoSuchDecision { decision })?;
    match &found.state {
        DecisionState::Answered { answer: given } if given == answer => return Ok(vec![]),
        DecisionState::Answered { .. } => {
            return Err(Rejection::DecisionNotOpen {
                decision,
                ended: DecisionEnd::Answered,
            });
        }
        DecisionState::Withdrawn => {
            return Err(Rejection::DecisionNotOpen {
                decision,
                ended: DecisionEnd::Withdrawn,
            });
        }
        DecisionState::Open => {}
    }
    if !found.kind.answerable() {
        return Err(Rejection::DecisionNotAnswerable { decision });
    }
    match answer {
        DecisionAnswer::Choose { option } => {
            if !found.options.contains(option) {
                return Err(Rejection::OptionNotOffered {
                    decision,
                    option: option.clone(),
                });
            }
        }
        DecisionAnswer::Text { text } => TextField::Answer.require(text)?,
    }
    let answered = ThreadEvent::DecisionAnswered {
        decision,
        answer: answer.clone(),
    };
    // An item botd raised is dismissed, and nobody is told. An approval is
    // given by a step botd does and then tells the thread of, so its yes
    // queues nothing here.
    let told = match found.kind {
        DecisionKind::Attention { .. } => false,
        DecisionKind::Approval { .. } => !is_approval(answer),
        DecisionKind::Question => true,
    };
    if !told {
        return Ok(vec![answered]);
    }
    Ok(vec![
        answered,
        ThreadEvent::InboxQueued {
            item: decision.answer_item(),
            source: InboxSource::Answer { decision },
            text: answer_text(found, answer),
            hops: Hops::ZERO,
        },
    ])
}

/// Takes one question back, once. One that was answered cannot be, and an
/// attention item is botd's to clear, not the agent's.
pub(super) fn withdraw(
    thread: &Thread,
    decision: DecisionId,
) -> Result<Vec<ThreadEvent>, Rejection> {
    let found = thread
        .decision(decision)
        .ok_or(Rejection::NoSuchDecision { decision })?;
    match found.state {
        DecisionState::Open if found.kind.attention().is_some() => {
            Err(Rejection::DecisionNotAnswerable { decision })
        }
        DecisionState::Open => Ok(vec![ThreadEvent::DecisionWithdrawn { decision }]),
        DecisionState::Withdrawn => Ok(vec![]),
        DecisionState::Answered { .. } => Err(Rejection::DecisionNotOpen {
            decision,
            ended: DecisionEnd::Answered,
        }),
    }
}

/// Takes back every open decision `scope` names. A thread with none open
/// decides to no events.
pub(super) fn withdraw_where(thread: &Thread, scope: Withdraw) -> Vec<ThreadEvent> {
    withdraw_matching(thread, |d| scope.takes(d))
}

/// Takes back every open decision `taken` says yes to.
pub(super) fn withdraw_matching(
    thread: &Thread,
    taken: impl Fn(&Decision) -> bool,
) -> Vec<ThreadEvent> {
    thread
        .open_decisions()
        .filter(|d| taken(d))
        .map(|d| ThreadEvent::DecisionWithdrawn { decision: d.id })
        .collect()
}

// ---- Folding ----------------------------------------------------------------

/// Folds a decision event recorded at `at`. An event about anything else
/// changes nothing.
pub(super) fn fold(thread: &mut Thread, event: &ThreadEvent, at: Timestamp) -> Result<(), Ignored> {
    match event {
        ThreadEvent::DecisionRaised {
            decision,
            kind,
            task,
            question,
            options,
        } => {
            if thread.decision(*decision).is_some() {
                return Err(Ignored::DecisionExists(*decision));
            }
            thread.decisions.push(Decision {
                id: *decision,
                kind: kind.clone(),
                task: *task,
                question: question.clone(),
                // What an approval or an item botd raised offers is its
                // kind's, which an event of an older server says or leaves out.
                options: if options.is_empty() {
                    kind.implied_options()
                } else {
                    options.clone()
                },
                raised_at: at,
                state: DecisionState::Open,
            });
            Ok(())
        }
        ThreadEvent::DecisionAnswered { decision, answer } => ended(
            thread,
            *decision,
            DecisionState::Answered {
                answer: answer.clone(),
            },
        ),
        ThreadEvent::DecisionWithdrawn { decision } => {
            ended(thread, *decision, DecisionState::Withdrawn)
        }
        _ => Ok(()),
    }
}

/// The open decision takes `state`.
fn ended(thread: &mut Thread, decision: DecisionId, state: DecisionState) -> Result<(), Ignored> {
    let found = thread
        .decisions
        .iter_mut()
        .rev()
        .find(|d| d.id == decision)
        .ok_or(Ignored::DecisionNotFound(decision))?;
    if !found.is_open() {
        return Err(Ignored::DecisionNotOpen(decision));
    }
    found.state = state;
    Ok(())
}
