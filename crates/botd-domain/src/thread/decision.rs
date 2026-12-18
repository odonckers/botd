//! Decisions: what an agent asks of the person, or botd says needs the
//! person to act, held on the stream of the thread that raised it.
//!
//! A decision is durable. It is an event on the raising thread's stream, so
//! it stays open across restarts of the provider and of the server until it
//! is answered or withdrawn. The answer is an event on the same stream, with
//! the inbox item that carries the answer to the thread in the same batch,
//! so the answer cannot be recorded without reaching the thread.
//!
//! A provider's own approval or question is a [`Request`](super::Request)
//! and stays bound to its live session. The decision queue is both.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::{DecisionId, InboxId, TaskId, Timestamp};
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
}

/// What kind of item waits on the person.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionKind {
    /// An agent asked, and the person answers.
    Question,
    /// botd says something needs an action. It has no answer, and leaves
    /// the queue when its cause is gone.
    Attention {
        #[serde(flatten)]
        cause: Attention,
    },
}

impl DecisionKind {
    pub const fn attention(self) -> Option<Attention> {
        match self {
            Self::Question => None,
            Self::Attention { cause } => Some(cause),
        }
    }
}

/// What a decision is as it is raised, with what that kind takes: the task
/// and options of a question, the cause of an attention item. An attention
/// item has neither, so a command cannot say it has.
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
    Attention {
        #[serde(flatten)]
        cause: Attention,
    },
}

impl Raise {
    /// What the decision is, once raised.
    const fn kind(&self) -> DecisionKind {
        match self {
            Self::Question { .. } => DecisionKind::Question,
            Self::Attention { cause } => DecisionKind::Attention { cause: *cause },
        }
    }

    fn task(&self) -> Option<TaskId> {
        match self {
            Self::Question { task, .. } => *task,
            Self::Attention { .. } => None,
        }
    }

    fn options(&self) -> &[String] {
        match self {
            Self::Question { options, .. } => options,
            Self::Attention { .. } => &[],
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
    /// Every question that names the task: it ended, so nobody needs the
    /// answer.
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
                decision.kind == DecisionKind::Question && decision.task == Some(task)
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

    pub const fn kind(&self) -> DecisionKind {
        self.kind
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
        match self.kind {
            DecisionKind::Question => Raise::Question {
                task: self.task,
                options: self.options.clone(),
            },
            DecisionKind::Attention { cause } => Raise::Attention { cause },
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
fn check_question(thread: &Thread, options: &[String]) -> Result<(), Rejection> {
    if options.len() > MAX_OPTIONS {
        return Err(Rejection::TooManyOptions { limit: MAX_OPTIONS });
    }
    for option in options {
        TextField::Option.require(option)?;
    }
    let open = thread
        .open_decisions()
        .filter(|d| d.kind == DecisionKind::Question)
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
    if let Some(existing) = thread.decision(decision) {
        let same = existing.kind == raise.kind()
            && existing.task == raise.task()
            && existing.question == question
            && existing.options == raise.options();
        return if same {
            Ok(vec![])
        } else {
            Err(Rejection::AlreadyExists)
        };
    }
    TextField::Question.require(question)?;
    match raise {
        Raise::Attention { cause } if thread.open_attention(*cause).is_some() => {
            return Ok(vec![]);
        }
        Raise::Attention { .. } => {}
        Raise::Question { options, .. } => check_question(thread, options)?,
    }
    Ok(vec![ThreadEvent::DecisionRaised {
        decision,
        kind: raise.kind(),
        task: raise.task(),
        question: question.to_owned(),
        options: raise.options().to_vec(),
    }])
}

/// What the answer says to the thread that asked.
fn answer_text(decision: &Decision, answer: &DecisionAnswer) -> String {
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
    if found.kind != DecisionKind::Question {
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
    Ok(vec![
        ThreadEvent::DecisionAnswered {
            decision,
            answer: answer.clone(),
        },
        ThreadEvent::InboxQueued {
            item: decision.answer_item(),
            source: InboxSource::Answer { decision },
            text: answer_text(found, answer),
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
        DecisionState::Open if found.kind != DecisionKind::Question => {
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
                kind: *kind,
                task: *task,
                question: question.clone(),
                options: options.clone(),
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
