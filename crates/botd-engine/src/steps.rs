//! The steps the engine puts in the activity log.
//!
//! A step that belongs to a command is derived from the events the command
//! decided and travels in the same batch, so the log never holds the event
//! without its step or the step without its event ([`for_events`],
//! [`refused`]). A step that belongs to no command, the prompt sent to a
//! harness, a wait for the model, a session opening, goes through the
//! recorder's queue and reaches the database a moment later
//! ([`Recorder::record`]).
//!
//! Recording never fails a turn and never waits for the database: the
//! recorder's queue is bounded and drops the oldest steps when it is full.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    BotId, BotName, ClosedStatus, CommandId, HarnessContent, Identity, ItemContent, ItemId,
    ItemOutcome, ItemResult, Origin, ProfileId, Rejection, RequestAnswer, RequestDetails,
    RequestResolution, StepKind, StreamId, ThreadCommand, ThreadEvent, ThreadId, ThreadRole,
    ThreadStream, TurnId, TurnOutcome,
};
use botd_harness::HarnessEvent;
use botd_memory::{CallKind, Observation, Observer};
use botd_store::{
    Attachments, DEFAULT_INLINE_LIMIT, Durability, NewStep, PreparedStep, Recorder,
    RecorderSettings, Redactor, SpanId, StepSink, StoreError, Target,
};
use serde_json::{Value, json};

use crate::bots::Registry;

/// How long a summary may be, in characters. A summary is one line a person
/// scans; the body holds the rest.
const SUMMARY_CHARS: usize = 120;

/// How long [`crate::Engine::shutdown`] waits for the queue to empty.
pub(crate) const FLUSH_AT_SHUTDOWN: Duration = Duration::from_secs(5);

/// How the engine keeps the activity log.
#[derive(Clone, Debug)]
pub struct ActivityConfig {
    /// The folder a step body too large for its row goes to, by content
    /// hash. It is made if it is missing.
    pub attachments: PathBuf,
    /// The largest step body, in bytes, that stays in its row
    /// (`store.inline_limit`).
    pub inline_limit: usize,
    /// Values to keep out of every step and out of every event a harness
    /// leads to, besides the database password, which the engine adds
    /// itself: the values of config keys marked secret, and the values the
    /// keys that name a credential lead to. A thread or device token
    /// belongs here once botd mints one; none exists yet.
    pub secrets: Vec<String>,
}

impl ActivityConfig {
    /// The default inline limit, no extra secrets.
    pub fn new(attachments: PathBuf) -> Self {
        Self {
            attachments,
            inline_limit: DEFAULT_INLINE_LIMIT,
            secrets: Vec::new(),
        }
    }
}

/// Opens the attachment folder, once, and makes the sink the store commits
/// steps through and the recorder writes them through. The folder is
/// returned with it, for whatever else reads the folder to share: opening it
/// again would remove the temporary files of a write in flight. The recorder
/// is started with [`start`] once the store holds the `steps` table.
pub(crate) fn open_sink(
    config: &ActivityConfig,
) -> Result<(StepSink, Arc<Attachments>), StoreError> {
    let attachments = Arc::new(Attachments::open(&config.attachments)?);
    let sink = StepSink::new(Arc::clone(&attachments), config.inline_limit);
    Ok((sink, attachments))
}

/// Starts the recorder, with the secrets the engine knows of already in it:
/// the configured ones and the database password.
pub(crate) fn start(
    target: &Target,
    durability: Durability,
    sink: StepSink,
    config: &ActivityConfig,
    notes_by: Origin,
) -> Result<Recorder, StoreError> {
    let redactor = Redactor::new();
    for secret in config.secrets.iter().cloned().chain(target.password()) {
        redactor.add(&secret);
    }
    Recorder::start(
        target,
        durability,
        sink,
        redactor,
        RecorderSettings::default(),
        notes_by,
    )
}

/// Whose a step is: the thread it happened on, the bot that thread belongs
/// to, if any, and who it is by. Every step of a thread carries all three, so
/// the agent of a session reads its own steps whether or not a bot owns the
/// thread, a bot's steps are found by the bot's id, which no rename changes,
/// and no step is built without saying who wrote it.
#[derive(Clone, Debug)]
pub(crate) struct Whose {
    thread: ThreadId,
    bot: Option<BotId>,
    /// Whether the thread is a worker of the bot, which does not change
    /// settings.
    worker: bool,
    origin: Origin,
}

impl Whose {
    pub(crate) fn new(thread: ThreadId, role: ThreadRole, origin: Origin) -> Self {
        Self {
            thread,
            bot: role.bot(),
            worker: matches!(role, ThreadRole::Worker { .. }),
            origin,
        }
    }

    /// A thread whose bot the caller cannot tell, as a command refused
    /// before any actor read the thread. Its steps name the thread only.
    pub(crate) const fn of_thread(thread: ThreadId, origin: Origin) -> Self {
        Self {
            thread,
            bot: None,
            worker: false,
            origin,
        }
    }

    /// Whether the thread is a worker of its bot.
    pub(crate) const fn is_worker(&self) -> bool {
        self.worker
    }

    /// The bot the thread belongs to, when it has one.
    pub(crate) const fn bot(&self) -> Option<BotId> {
        self.bot
    }

    /// Whom the steps are by and for.
    pub(crate) const fn origin(&self) -> &Origin {
        &self.origin
    }

    fn attach(&self, step: NewStep) -> NewStep {
        let step = step.on_thread(self.thread);
        match self.bot {
            Some(bot) => step.for_bot(bot.to_string()),
            None => step,
        }
    }

    /// A step at one moment.
    pub(crate) fn point(&self, kind: StepKind, summary: impl Into<String>) -> NewStep {
        self.attach(NewStep::point(self.origin.clone(), kind, summary))
    }

    /// The first row of a span.
    pub(crate) fn start(
        &self,
        kind: StepKind,
        span: SpanId,
        summary: impl Into<String>,
    ) -> NewStep {
        self.attach(NewStep::start(self.origin.clone(), kind, span, summary))
    }

    /// The last row of a span.
    pub(crate) fn end(&self, kind: StepKind, span: SpanId, summary: impl Into<String>) -> NewStep {
        self.attach(NewStep::end(self.origin.clone(), kind, span, summary))
    }
}

/// The steps the events of one batch stand for, ready to commit with it.
/// `before` is the stream's state before the batch, which an item's close
/// needs to know what the item was.
pub(crate) fn for_events(
    recorder: &Recorder,
    whose: &Whose,
    before: &ThreadStream,
    events: &[ThreadEvent],
) -> Vec<PreparedStep> {
    let mut opened = BTreeMap::new();
    events
        .iter()
        .flat_map(|event| event_steps(whose, event, before, &mut opened))
        .map(|step| recorder.prepare(step))
        .collect()
}

/// The observer to give the memory client, so its calls are steps of the
/// bots they were made for.
pub(crate) fn memory_observer(
    scoped: bool,
    recorder: &Recorder,
    bots: Arc<Registry>,
    identity: Identity,
) -> Arc<dyn Observer> {
    Arc::new(MemorySteps {
        scoped,
        recorder: recorder.clone(),
        bots,
        identity,
    })
}

/// The steps one event stands for. `opened` holds the items this batch
/// recorded, which an event later in it may close.
fn event_steps(
    whose: &Whose,
    event: &ThreadEvent,
    before: &ThreadStream,
    opened: &mut BTreeMap<ItemId, HarnessContent>,
) -> Vec<NewStep> {
    match event {
        ThreadEvent::TurnStarting {
            turn,
            profile,
            model,
            permission_mode,
        } => vec![
            whose
                .start(
                    StepKind::Turn,
                    turn_span(*turn),
                    format!("turn started on {}", profile.0),
                )
                .in_turn(*turn)
                .with_body(json!({
                    "profile": profile,
                    "model": model,
                    "permission_mode": permission_mode,
                })),
        ],
        ThreadEvent::TurnFinishing { turn, outcome } => vec![
            whose
                .end(
                    StepKind::Turn,
                    turn_span(*turn),
                    turn_outcome_summary(outcome),
                )
                .in_turn(*turn)
                .with_body(json!({ "outcome": outcome })),
        ],
        ThreadEvent::ItemRecorded {
            turn,
            item,
            content,
            outcome,
        } => {
            opened.insert(*item, content.clone());
            let mut steps = item_recorded(whose, *turn, *item, content);
            if let Some(outcome) = outcome
                && is_call(content)
            {
                steps.push(call_end(whose, *turn, *item, outcome));
            }
            steps
        }
        ThreadEvent::ItemClosed {
            turn,
            item,
            outcome,
        } => match item_content(*item, before, opened) {
            Some(content) if is_call(&content) => vec![call_end(whose, *turn, *item, outcome)],
            _ => Vec::new(),
        },
        ThreadEvent::RequestOpened {
            turn,
            request,
            details,
        } => vec![
            whose
                .start(
                    StepKind::DecisionRaised,
                    decision_span(request.as_uuid()),
                    decision_summary(details),
                )
                .in_turn(*turn)
                .with_body(json!({ "request": request, "details": details })),
        ],
        ThreadEvent::RequestResolved {
            turn,
            request,
            resolution,
        } => {
            let (kind, summary) = match resolution {
                RequestResolution::Answered { answer } => {
                    (StepKind::DecisionAnswered, answer_summary(answer))
                }
                RequestResolution::Withdrawn => (
                    StepKind::DecisionWithdrawn,
                    "the harness withdrew the request".to_owned(),
                ),
                RequestResolution::Expired => (
                    StepKind::DecisionExpired,
                    "the turn ended with the request open".to_owned(),
                ),
            };
            vec![
                whose
                    .end(kind, decision_span(request.as_uuid()), summary)
                    .in_turn(*turn)
                    .with_body(json!({ "request": request, "resolution": resolution })),
            ]
        }
        ThreadEvent::DecisionRaised { .. }
        | ThreadEvent::DecisionAnswered { .. }
        | ThreadEvent::DecisionWithdrawn { .. } => decision_steps(whose, event),
        _ => Vec::new(),
    }
}

/// The steps of a decision an agent raised or botd did: the same kinds a
/// harness's request has, on the span of the decision's id.
fn decision_steps(whose: &Whose, event: &ThreadEvent) -> Vec<NewStep> {
    match event {
        ThreadEvent::DecisionRaised {
            decision,
            kind,
            task,
            question,
            options,
            ..
        } => vec![
            whose
                .start(
                    StepKind::DecisionRaised,
                    decision_span(decision.as_uuid()),
                    format!("decision wanted: {}", one_line(question)),
                )
                .with_body(json!({
                    "decision": decision,
                    "kind": kind,
                    "task": task,
                    "question": question,
                    "options": options,
                })),
        ],
        ThreadEvent::DecisionAnswered { decision, answer } => vec![
            whose
                .end(
                    StepKind::DecisionAnswered,
                    decision_span(decision.as_uuid()),
                    "answered".to_owned(),
                )
                .with_body(json!({ "decision": decision, "answer": answer })),
        ],
        ThreadEvent::DecisionWithdrawn { decision } => vec![
            whose
                .end(
                    StepKind::DecisionWithdrawn,
                    decision_span(decision.as_uuid()),
                    "the decision was withdrawn".to_owned(),
                )
                .with_body(json!({ "decision": decision })),
        ],
        _ => Vec::new(),
    }
}

/// What an item is, from this batch or from the stream before it.
fn item_content(
    item: ItemId,
    before: &ThreadStream,
    opened: &BTreeMap<ItemId, HarnessContent>,
) -> Option<HarnessContent> {
    if let Some(content) = opened.get(&item) {
        return Some(content.clone());
    }
    match before.thread()?.item(item)?.content() {
        ItemContent::Harness(content) => Some(content.clone()),
        ItemContent::UserMessage(_) => None,
    }
}

/// Why a command was refused.
pub(crate) enum Refusal<'a> {
    /// The domain decided it cannot be done now.
    Rejection(&'a Rejection),
    /// The command id was already used on another stream.
    CommandIdTaken { stream: &'a StreamId },
    /// The command id is in the engine's own space.
    ReservedId,
}

/// The step of a refused command. `command` is what a client sent, when a
/// client sent it; it is serialized here, so a command that is accepted
/// costs nothing.
pub(crate) fn refused(
    whose: &Whose,
    id: CommandId,
    command: Option<&ThreadCommand>,
    refusal: &Refusal<'_>,
) -> NewStep {
    let sent = command.and_then(|c| serde_json::to_value(c).ok());
    let (summary, why) = match refusal {
        Refusal::Rejection(rejection) => (
            format!("refused: {rejection}"),
            json!({ "rejection": rejection }),
        ),
        Refusal::CommandIdTaken { stream } => (
            format!("refused: command id {id} was already used on {stream}"),
            json!({ "reason": "command_id_taken", "stream": stream }),
        ),
        Refusal::ReservedId => (
            format!("refused: command id {id} is reserved for the engine"),
            json!({ "reason": "reserved_command_id" }),
        ),
    };
    let mut body = json!({ "command_id": id, "command": sent });
    if let (Value::Object(body), Value::Object(why)) = (&mut body, why) {
        body.extend(why);
    }
    whose
        .point(StepKind::CommandRefused, summary)
        .with_body(body)
}

/// The span of a turn, which its start and its end both derive.
fn turn_span(turn: TurnId) -> SpanId {
    SpanId::derived("turn", turn.as_uuid())
}

fn item_span(item: ItemId) -> SpanId {
    SpanId::derived("tool", item.as_uuid())
}

fn decision_span(request: uuid::Uuid) -> SpanId {
    SpanId::derived("decision", request)
}

/// Whether an item is a call that takes time and has an end.
const fn is_call(content: &HarnessContent) -> bool {
    matches!(
        content,
        HarnessContent::Command { .. }
            | HarnessContent::Tool { .. }
            | HarnessContent::FileChange { .. }
    )
}

fn item_recorded(
    whose: &Whose,
    turn: TurnId,
    item: ItemId,
    content: &HarnessContent,
) -> Vec<NewStep> {
    let step = match content {
        HarnessContent::AssistantMessage { text } => whose
            .point(StepKind::ReplyReceived, one_line(text))
            .with_body(json!({ "item": item, "text": text })),
        HarnessContent::Command { command } => whose
            .start(
                StepKind::ToolCall,
                item_span(item),
                format!("command: {}", one_line(command)),
            )
            .with_body(json!({ "item": item, "input": content })),
        HarnessContent::Tool { name, .. } => whose
            .start(StepKind::ToolCall, item_span(item), format!("tool {name}"))
            .with_body(json!({ "item": item, "input": content })),
        HarnessContent::FileChange { files } => whose
            .start(
                StepKind::ToolCall,
                item_span(item),
                format!("file change: {}", plural(files.len(), "file")),
            )
            .with_body(json!({ "item": item, "input": content })),
        HarnessContent::Reasoning { .. } | HarnessContent::Plan { .. } => return Vec::new(),
    };
    vec![step.in_turn(turn)]
}

fn call_end(whose: &Whose, turn: TurnId, item: ItemId, outcome: &ItemOutcome) -> NewStep {
    let status = match outcome.status {
        ClosedStatus::Completed => "completed",
        ClosedStatus::Failed => "failed",
        ClosedStatus::Interrupted => "interrupted",
    };
    let summary = match &outcome.result {
        Some(ItemResult::Command {
            exit_code: Some(code),
            ..
        }) => format!("{status}, exit {code}"),
        Some(ItemResult::Tool { is_error: true, .. }) => {
            format!("{status}, the tool reported an error")
        }
        _ => status.to_owned(),
    };
    whose
        .end(StepKind::ToolCall, item_span(item), summary)
        .in_turn(turn)
        .with_body(json!({ "item": item, "output": outcome }))
}

fn turn_outcome_summary(outcome: &TurnOutcome) -> String {
    match outcome {
        TurnOutcome::Completed => "turn completed".to_owned(),
        TurnOutcome::Interrupted => "turn interrupted".to_owned(),
        TurnOutcome::Failed { message } => format!("turn failed: {}", one_line(message)),
    }
}

fn decision_summary(details: &RequestDetails) -> String {
    match details {
        RequestDetails::Approval { summary, .. } => {
            format!("approval wanted: {}", one_line(summary))
        }
        RequestDetails::Question { questions } => match questions.first() {
            Some(first) => format!(
                "{} asked: {}",
                plural(questions.len(), "question"),
                one_line(&first.prompt)
            ),
            None => "a question with no text".to_owned(),
        },
    }
}

fn answer_summary(answer: &RequestAnswer) -> String {
    match answer {
        RequestAnswer::Choose { .. } => "answered: choose".to_owned(),
        RequestAnswer::Answers { .. } => "answered: answers".to_owned(),
    }
}

/// The first line of `text`, cut to [`SUMMARY_CHARS`] characters.
pub(crate) fn one_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("");
    let mut chars = line.chars();
    let head: String = chars.by_ref().take(SUMMARY_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// What a wait for the model starts after.
#[derive(Clone, Copy)]
enum WaitStart {
    Prompt,
    Answer,
    ToolResult,
    Withdrawn,
}

impl WaitStart {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Answer => "answer",
            Self::ToolResult => "tool_result",
            Self::Withdrawn => "withdrawn",
        }
    }
}

/// What ended a wait for the model, or why none will end.
#[derive(Clone, Copy)]
pub(crate) enum WaitEnd {
    /// A new prompt came while one was open.
    Superseded,
    Output,
    Item,
    Request,
    TurnEnded,
    /// The harness could not be started.
    StartFailed,
    /// The harness would not take a client's answer.
    AnswerRefused,
    /// The session closed under the wait.
    SessionClosed,
}

impl WaitEnd {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Superseded => "superseded",
            Self::Output => "output",
            Self::Item => "item",
            Self::Request => "request",
            Self::TurnEnded => "turn_ended",
            Self::StartFailed => "start_failed",
            Self::AnswerRefused => "answer_refused",
            Self::SessionClosed => "session_closed",
        }
    }
}

/// Tells when a harness is working out its next move, and the engine
/// records the wait as a span.
///
/// A wait opens when the prompt has been handed to the harness, when a
/// tool call ends with none left running, and when an answer to a request
/// reached the harness. It ends with the next sign of life: output, an
/// item, a request, or the turn's end.
pub(crate) struct ModelWait {
    steps: Recorder,
    whose: Whose,
    turn: Option<TurnId>,
    span: Option<SpanId>,
    /// Items recorded in progress and not yet closed.
    running: BTreeSet<ItemId>,
    /// Requests open for a client's answer.
    asking: usize,
}

impl ModelWait {
    pub(crate) fn new(steps: Recorder, whose: Whose) -> Self {
        Self {
            steps,
            whose,
            turn: None,
            span: None,
            running: BTreeSet::new(),
            asking: 0,
        }
    }

    /// The prompt of `turn` reached the harness.
    pub(crate) fn prompted(&mut self, turn: TurnId) {
        self.end(WaitEnd::Superseded);
        self.turn = Some(turn);
        self.running.clear();
        self.asking = 0;
        self.begin(WaitStart::Prompt);
    }

    /// The harness took a client's answer to a request.
    pub(crate) fn answered(&mut self) {
        self.asking = self.asking.saturating_sub(1);
        self.begin_when_idle(WaitStart::Answer);
    }

    /// Whatever the harness was to answer never comes, for `why`.
    pub(crate) fn stop(&mut self, why: WaitEnd) {
        self.end(why);
        self.turn = None;
    }

    pub(crate) fn on_event(&mut self, event: &HarnessEvent) {
        let Some(turn) = self.turn else { return };
        let ours = |other: TurnId| other == turn;
        match event {
            HarnessEvent::Delta(delta) if ours(delta.turn) => self.end(WaitEnd::Output),
            HarnessEvent::Item {
                turn: of,
                item,
                outcome,
                ..
            } if ours(*of) => {
                self.end(WaitEnd::Item);
                if outcome.is_none() {
                    self.running.insert(*item);
                }
            }
            HarnessEvent::ItemClosed { turn: of, item, .. } if ours(*of) => {
                self.running.remove(item);
                self.begin_when_idle(WaitStart::ToolResult);
            }
            HarnessEvent::RequestOpened { turn: of, .. } if ours(*of) => {
                self.end(WaitEnd::Request);
                self.asking += 1;
            }
            HarnessEvent::RequestWithdrawn { turn: of, .. } if ours(*of) => {
                self.asking = self.asking.saturating_sub(1);
                self.begin_when_idle(WaitStart::Withdrawn);
            }
            HarnessEvent::TurnEnded { turn: of, .. } if ours(*of) => {
                self.end(WaitEnd::TurnEnded);
                self.turn = None;
            }
            _ => {}
        }
    }

    fn begin_when_idle(&mut self, after: WaitStart) {
        if self.running.is_empty() && self.asking == 0 {
            self.begin(after);
        }
    }

    fn begin(&mut self, after: WaitStart) {
        let (Some(turn), None) = (self.turn, self.span) else {
            return;
        };
        let span = SpanId::new();
        self.span = Some(span);
        self.steps.record(
            self.whose
                .start(StepKind::ModelWait, span, "waiting for the model")
                .in_turn(turn)
                .with_body(json!({ "after": after.as_str() })),
        );
    }

    fn end(&mut self, by: WaitEnd) {
        let (Some(turn), Some(span)) = (self.turn, self.span.take()) else {
            return;
        };
        self.steps.record(
            self.whose
                .end(
                    StepKind::ModelWait,
                    span,
                    format!("the wait ended: {}", by.as_str().replace('_', " ")),
                )
                .in_turn(turn)
                .with_body(json!({ "ended_by": by.as_str() })),
        );
    }
}

/// Memory calls as steps. The call names its bot, and the registry says
/// which bot that is now: a call for a name no bot declares is a step of no
/// bot. The call names who it is by when its client was made to act for
/// someone; one that was not is the daemon's own housekeeping.
struct MemorySteps {
    scoped: bool,
    recorder: Recorder,
    bots: Arc<Registry>,
    identity: Identity,
}

impl MemorySteps {
    /// The origin a call's step is by.
    fn by(&self, by: Option<Origin>) -> Origin {
        by.unwrap_or_else(|| self.identity.daemon_origin(&[]))
    }

    fn of(&self, bot: &BotName, step: NewStep) -> NewStep {
        // A scoped agent is constructed only by the engine. Resolving its
        // name against a later roster could attribute a completed call to
        // another bot, including one named like the storage key.
        let id = if self.scoped {
            bot.as_str()
                .strip_prefix("bot-")
                .and_then(|raw| raw.parse::<BotId>().ok())
        } else {
            self.bots.id_of(bot)
        };
        match id {
            Some(id) => step.for_bot(id.to_string()),
            None => step,
        }
    }
}

impl std::fmt::Debug for MemorySteps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemorySteps")
    }
}

impl Observer for MemorySteps {
    fn observe(&self, report: Observation) {
        let step = match report {
            Observation::Started {
                call,
                kind,
                bot,
                by,
                input,
            } => self.of(
                &bot,
                NewStep::start(
                    self.by(by),
                    memory_kind(kind),
                    SpanId::from_uuid(call),
                    format!("{} for {bot}", kind.as_str()),
                )
                .with_body(json!({ "input": input })),
            ),
            Observation::Finished {
                call,
                kind,
                bot,
                by,
                outcome,
            } => {
                let (summary, body) = match outcome {
                    Ok(output) => ("answered".to_owned(), json!({ "output": output })),
                    Err(why) => (
                        format!("failed: {}", one_line(&why)),
                        json!({ "error": why }),
                    ),
                };
                self.of(
                    &bot,
                    NewStep::end(
                        self.by(by),
                        memory_kind(kind),
                        SpanId::from_uuid(call),
                        summary,
                    )
                    .with_body(body),
                )
            }
        };
        self.recorder.record(step);
    }
}

fn memory_kind(kind: CallKind) -> StepKind {
    match kind {
        CallKind::Prime => StepKind::MemoryPrime,
        CallKind::Remember => StepKind::MemoryRemember,
        CallKind::Curate => StepKind::MemoryCurate,
    }
}

/// The prompt of a turn, as the person wrote it: what a bot's turn adds to it
/// is the bot's own and is not part of the step.
pub(crate) fn prompt_sent(whose: &Whose, input: &botd_harness::TurnInput) -> NewStep {
    whose
        .point(StepKind::PromptSent, one_line(&input.message.text))
        .in_turn(input.turn)
        .with_body(json!({
            "message": input.message,
            "model": input.model,
            "permission_mode": input.permission_mode,
        }))
}

/// What a profile's session opened on, for the session's steps.
pub(crate) fn session_opened(whose: &Whose, profile: &ProfileId, cwd: &std::path::Path) -> NewStep {
    whose
        .point(
            StepKind::SessionStarted,
            format!("session opened on {}", profile.0),
        )
        .with_body(json!({ "profile": profile, "cwd": cwd }))
}

pub(crate) fn session_closed(
    whose: &Whose,
    profile: &ProfileId,
    left_open: Option<TurnId>,
    cleanly: bool,
) -> NewStep {
    let summary = match (left_open, cleanly) {
        (Some(_), _) => format!("session on {} ended with a turn open", profile.0),
        (None, true) => format!("session on {} closed", profile.0),
        (None, false) => format!(
            "session on {} dropped after it did not close in time",
            profile.0
        ),
    };
    let step = whose
        .point(StepKind::SessionStopped, summary)
        .with_body(json!({
            "profile": profile,
            "left_open": left_open,
            "closed_cleanly": cleanly,
        }));
    match left_open {
        Some(turn) => step.in_turn(turn),
        None => step,
    }
}
