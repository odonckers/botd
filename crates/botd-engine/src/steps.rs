//! The steps the engine puts in the activity log.
//!
//! A step that belongs to a command is derived from the events the command
//! decided and travels in the same batch, so the log never holds the event
//! without its step or the step without its event ([`Steps::for_events`],
//! [`Steps::refusal`]). A step that belongs to no command, the prompt sent to
//! a provider, a wait for the model, a session opening, goes through the
//! recorder's queue and reaches the database a moment later
//! ([`Steps::record`]).
//!
//! Recording never fails a turn and never waits for the database: the
//! recorder's queue is bounded and drops the oldest steps when it is full.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    ItemContent, ItemId, ItemOutcome, ItemResult, ProviderContent, ProviderInstanceId, Rejection,
    RequestAnswer, RequestDetails, RequestResolution, ThreadEvent, ThreadId, ThreadStream, TurnId,
    TurnOutcome,
};
use botd_memory::{CallKind, Observation, Observer};
use botd_provider::ProviderEvent;
use botd_store::{
    Attachments, DEFAULT_INLINE_LIMIT, Durability, NewStep, PreparedStep, Recorder,
    RecorderSettings, Redactor, SpanId, StepSink, StoreError, Target, Via,
};
use serde_json::{Value, json};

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
    /// Values to keep out of every step, besides the database password,
    /// which the engine adds itself: the values of config keys marked
    /// secret. A thread or device token is added with
    /// [`Engine::keep_out_of_the_record`](crate::Engine::keep_out_of_the_record)
    /// once it exists.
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

/// The engine's way to record steps. Cloning shares the recorder.
#[derive(Clone)]
pub(crate) struct Steps {
    recorder: Recorder,
}

impl Steps {
    /// Opens the attachment folder and makes the sink the store commits
    /// steps through and the recorder writes them through. The recorder is
    /// started with [`Steps::start`] once the store holds the `steps` table.
    pub(crate) fn sink(config: &ActivityConfig) -> Result<StepSink, StoreError> {
        let attachments = Attachments::open(&config.attachments)?;
        Ok(StepSink::new(attachments, config.inline_limit))
    }

    pub(crate) fn start(
        target: &Target,
        durability: Durability,
        sink: StepSink,
        config: &ActivityConfig,
    ) -> Result<Self, StoreError> {
        let redactor = Redactor::new();
        for secret in config.secrets.iter().cloned().chain(target.password()) {
            redactor.add(&secret);
        }
        let recorder = Recorder::start(
            target,
            durability,
            sink,
            redactor,
            RecorderSettings::default(),
        )?;
        Ok(Self { recorder })
    }

    pub(crate) fn record(&self, step: NewStep) {
        self.recorder.record(step);
    }

    pub(crate) fn redactor(&self) -> &Redactor {
        self.recorder.redactor()
    }

    pub(crate) fn set_inline_limit(&self, bytes: usize) {
        self.recorder.sink().set_inline_limit(bytes);
    }

    /// Waits until what is queued is written, for at most `limit`.
    pub(crate) fn flush(&self, limit: Duration) -> bool {
        self.recorder.flush(limit)
    }

    /// The observer to give the memory client, so its calls are steps.
    pub(crate) fn memory_observer(&self) -> Arc<dyn Observer> {
        Arc::new(MemorySteps(self.clone()))
    }

    /// The steps the events of one batch stand for, ready to commit with
    /// it. `before` is the stream's state before the batch, which an item's
    /// close needs to know what the item was.
    pub(crate) fn for_events(
        &self,
        thread: ThreadId,
        before: &ThreadStream,
        events: &[ThreadEvent],
    ) -> Vec<PreparedStep> {
        let mut opened = BTreeMap::new();
        events
            .iter()
            .flat_map(|event| event_steps(event, before, &mut opened))
            .map(|step| self.recorder.prepare(step.on_thread(thread)))
            .collect()
    }

    /// The step a command the domain refused leaves. `command` is what the
    /// client sent, when a client sent it.
    pub(crate) fn refusal(
        &self,
        thread: ThreadId,
        id: botd_domain::CommandId,
        command: Option<&Value>,
        rejection: &Rejection,
    ) -> PreparedStep {
        self.recorder
            .prepare(refused_step(thread, id, command, rejection))
    }
}

/// The steps one event stands for. `opened` holds the items this batch
/// recorded, which an event later in it may close.
fn event_steps(
    event: &ThreadEvent,
    before: &ThreadStream,
    opened: &mut BTreeMap<ItemId, ProviderContent>,
) -> Vec<NewStep> {
    match event {
        ThreadEvent::TurnStarting {
            turn,
            provider,
            model,
            permission_mode,
        } => vec![
            NewStep::start(
                "turn",
                turn_span(*turn),
                format!("turn started on {}", provider.0),
            )
            .in_turn(*turn)
            .with_body(json!({
                "provider": provider,
                "model": model,
                "permission_mode": permission_mode,
            })),
        ],
        ThreadEvent::TurnFinishing { turn, outcome } => vec![
            NewStep::end("turn", turn_span(*turn), turn_outcome_summary(outcome))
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
            let mut steps = item_recorded(*turn, *item, content);
            if let Some(outcome) = outcome
                && is_call(content)
            {
                steps.push(call_end(*turn, *item, outcome));
            }
            steps
        }
        ThreadEvent::ItemClosed {
            turn,
            item,
            outcome,
        } => match item_content(*item, before, opened) {
            Some(content) if is_call(&content) => vec![call_end(*turn, *item, outcome)],
            _ => Vec::new(),
        },
        ThreadEvent::RequestOpened {
            turn,
            request,
            details,
        } => vec![
            NewStep::start(
                "decision.raised",
                decision_span(request.as_uuid()),
                decision_summary(details),
            )
            .in_turn(*turn)
            .via(Via::Provider)
            .with_body(json!({ "request": request, "details": details })),
        ],
        ThreadEvent::RequestResolved {
            turn,
            request,
            resolution,
        } => {
            let (kind, via, summary) = match resolution {
                RequestResolution::Answered { answer } => {
                    ("decision.answered", Via::User, answer_summary(answer))
                }
                RequestResolution::Withdrawn => (
                    "decision.withdrawn",
                    Via::Provider,
                    "the provider withdrew the request".to_owned(),
                ),
                RequestResolution::Expired => (
                    "decision.expired",
                    Via::Daemon,
                    "the turn ended with the request open".to_owned(),
                ),
            };
            vec![
                NewStep::end(kind, decision_span(request.as_uuid()), summary)
                    .in_turn(*turn)
                    .via(via)
                    .with_body(json!({ "request": request, "resolution": resolution })),
            ]
        }
        _ => Vec::new(),
    }
}

/// What an item is, from this batch or from the stream before it.
fn item_content(
    item: ItemId,
    before: &ThreadStream,
    opened: &BTreeMap<ItemId, ProviderContent>,
) -> Option<ProviderContent> {
    if let Some(content) = opened.get(&item) {
        return Some(content.clone());
    }
    match before.thread()?.item(item)?.content() {
        ItemContent::Provider(content) => Some(content.clone()),
        ItemContent::UserMessage(_) => None,
    }
}

/// The step for a command refused before the domain decided anything, or a
/// fact the engine decided that the domain refused.
pub(crate) fn refused_step(
    thread: ThreadId,
    id: botd_domain::CommandId,
    command: Option<&Value>,
    rejection: &Rejection,
) -> NewStep {
    NewStep::point("command.refused", format!("refused: {rejection}"))
        .on_thread(thread)
        .via(if command.is_some() {
            Via::User
        } else {
            Via::Daemon
        })
        .with_body(json!({
            "command_id": id,
            "rejection": rejection,
            "command": command,
        }))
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
const fn is_call(content: &ProviderContent) -> bool {
    matches!(
        content,
        ProviderContent::Command { .. }
            | ProviderContent::Tool { .. }
            | ProviderContent::FileChange { .. }
    )
}

fn item_recorded(turn: TurnId, item: ItemId, content: &ProviderContent) -> Vec<NewStep> {
    let step = match content {
        ProviderContent::AssistantMessage { text } => {
            NewStep::point("reply.received", one_line(text))
                .with_body(json!({ "item": item, "text": text }))
        }
        ProviderContent::Command { command } => NewStep::start(
            "tool.call",
            item_span(item),
            format!("command: {}", one_line(command)),
        )
        .with_body(json!({ "item": item, "input": content })),
        ProviderContent::Tool { name, .. } => {
            NewStep::start("tool.call", item_span(item), format!("tool {name}"))
                .with_body(json!({ "item": item, "input": content }))
        }
        ProviderContent::FileChange { files } => NewStep::start(
            "tool.call",
            item_span(item),
            format!("file change: {}", plural(files.len(), "file")),
        )
        .with_body(json!({ "item": item, "input": content })),
        ProviderContent::Reasoning { .. } | ProviderContent::Plan { .. } => return Vec::new(),
    };
    vec![step.in_turn(turn).via(Via::Provider)]
}

fn call_end(turn: TurnId, item: ItemId, outcome: &ItemOutcome) -> NewStep {
    let status = serde_json::to_value(outcome.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let summary = match &outcome.result {
        Some(ItemResult::Command {
            exit_code: Some(code),
            ..
        }) => format!("{status}, exit {code}"),
        Some(ItemResult::Tool { is_error: true, .. }) => {
            format!("{status}, the tool reported an error")
        }
        _ => status,
    };
    NewStep::end("tool.call", item_span(item), summary)
        .in_turn(turn)
        .via(Via::Provider)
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
    match serde_json::to_value(answer) {
        Ok(Value::Object(map)) => match map.get("kind").and_then(Value::as_str) {
            Some(kind) => format!("answered: {}", kind.replace('_', " ")),
            None => "answered".to_owned(),
        },
        _ => "answered".to_owned(),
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

/// Tells when a provider is working out its next move, and the engine
/// records the wait as a span.
///
/// A wait opens when the prompt has been handed to the provider, when a
/// tool call ends with none left running, and when an answer to a request
/// reached the provider. It ends with the next sign of life: output, an
/// item, a request, or the turn's end.
pub(crate) struct ModelWait {
    steps: Steps,
    thread: ThreadId,
    turn: Option<TurnId>,
    span: Option<SpanId>,
    /// Items recorded in progress and not yet closed.
    running: BTreeSet<ItemId>,
    /// Requests open for a client's answer.
    asking: usize,
}

impl ModelWait {
    pub(crate) fn new(steps: Steps, thread: ThreadId) -> Self {
        Self {
            steps,
            thread,
            turn: None,
            span: None,
            running: BTreeSet::new(),
            asking: 0,
        }
    }

    /// The prompt of `turn` reached the provider.
    pub(crate) fn prompted(&mut self, turn: TurnId) {
        self.end("superseded");
        self.turn = Some(turn);
        self.running.clear();
        self.asking = 0;
        self.begin("prompt");
    }

    /// The provider took a client's answer to a request.
    pub(crate) fn answered(&mut self) {
        self.asking = self.asking.saturating_sub(1);
        self.begin_when_idle("answer");
    }

    /// Whatever the provider was to answer never comes, for `why`.
    pub(crate) fn stop(&mut self, why: &str) {
        self.end(why);
        self.turn = None;
    }

    pub(crate) fn on_event(&mut self, event: &ProviderEvent) {
        let Some(turn) = self.turn else { return };
        let ours = |other: TurnId| other == turn;
        match event {
            ProviderEvent::Delta(delta) if ours(delta.turn) => self.end("output"),
            ProviderEvent::Item {
                turn: of,
                item,
                outcome,
                ..
            } if ours(*of) => {
                self.end("item");
                if outcome.is_none() {
                    self.running.insert(*item);
                }
            }
            ProviderEvent::ItemClosed { turn: of, item, .. } if ours(*of) => {
                self.running.remove(item);
                self.begin_when_idle("tool_result");
            }
            ProviderEvent::RequestOpened { turn: of, .. } if ours(*of) => {
                self.end("request");
                self.asking += 1;
            }
            ProviderEvent::RequestWithdrawn { turn: of, .. } if ours(*of) => {
                self.asking = self.asking.saturating_sub(1);
                self.begin_when_idle("withdrawn");
            }
            ProviderEvent::TurnEnded { turn: of, .. } if ours(*of) => {
                self.end("turn_ended");
                self.turn = None;
            }
            _ => {}
        }
    }

    fn begin_when_idle(&mut self, after: &str) {
        if self.running.is_empty() && self.asking == 0 {
            self.begin(after);
        }
    }

    fn begin(&mut self, after: &str) {
        let (Some(turn), None) = (self.turn, self.span) else {
            return;
        };
        let span = SpanId::new();
        self.span = Some(span);
        self.steps.record(
            NewStep::start("model.wait", span, "waiting for the model")
                .on_thread(self.thread)
                .in_turn(turn)
                .with_body(json!({ "after": after })),
        );
    }

    fn end(&mut self, by: &str) {
        let (Some(turn), Some(span)) = (self.turn, self.span.take()) else {
            return;
        };
        self.steps.record(
            NewStep::end(
                "model.wait",
                span,
                format!("the wait ended: {}", by.replace('_', " ")),
            )
            .on_thread(self.thread)
            .in_turn(turn)
            .via(Via::Provider)
            .with_body(json!({ "ended_by": by })),
        );
    }
}

/// Memory calls as steps.
#[derive(Debug)]
struct MemorySteps(Steps);

impl std::fmt::Debug for Steps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Steps")
    }
}

impl Observer for MemorySteps {
    fn observe(&self, report: Observation) {
        let step = match report {
            Observation::Started {
                call,
                kind,
                bot,
                input,
            } => NewStep::start(
                memory_kind(kind),
                SpanId::from_uuid(call),
                format!("{} for {bot}", kind.as_str()),
            )
            .for_bot(bot.as_str())
            .with_body(json!({ "input": input })),
            Observation::Finished {
                call,
                kind,
                bot,
                outcome,
            } => {
                let (summary, body) = match outcome {
                    Ok(output) => ("answered".to_owned(), json!({ "output": output })),
                    Err(why) => (
                        format!("failed: {}", one_line(&why)),
                        json!({ "error": why }),
                    ),
                };
                NewStep::end(memory_kind(kind), SpanId::from_uuid(call), summary)
                    .for_bot(bot.as_str())
                    .with_body(body)
            }
        };
        self.0.record(step);
    }
}

fn memory_kind(kind: CallKind) -> &'static str {
    match kind {
        CallKind::Prime => "memory.prime",
        CallKind::Remember => "memory.remember",
        CallKind::Curate => "memory.curate",
    }
}

/// The prompt of a turn, as it was handed to the provider.
pub(crate) fn prompt_sent(thread: ThreadId, input: &botd_provider::TurnInput) -> NewStep {
    NewStep::point("prompt.sent", one_line(&input.message.text))
        .on_thread(thread)
        .in_turn(input.turn)
        .with_body(json!({
            "message": input.message,
            "model": input.model,
            "permission_mode": input.permission_mode,
        }))
}

/// What a provider instance's session opened on, for the session's steps.
pub(crate) fn session_opened(
    thread: ThreadId,
    provider: &ProviderInstanceId,
    cwd: &std::path::Path,
) -> NewStep {
    NewStep::point(
        "session.started",
        format!("session opened on {}", provider.0),
    )
    .on_thread(thread)
    .with_body(json!({ "provider": provider, "cwd": cwd }))
}

pub(crate) fn session_closed(
    thread: ThreadId,
    provider: &ProviderInstanceId,
    left_open: Option<TurnId>,
    cleanly: bool,
) -> NewStep {
    let summary = match (left_open, cleanly) {
        (Some(_), _) => format!("session on {} ended with a turn open", provider.0),
        (None, true) => format!("session on {} closed", provider.0),
        (None, false) => format!(
            "session on {} dropped after it did not close in time",
            provider.0
        ),
    };
    let step = NewStep::point("session.stopped", summary)
        .on_thread(thread)
        .with_body(json!({
            "provider": provider,
            "left_open": left_open,
            "closed_cleanly": cleanly,
        }));
    match left_open {
        Some(turn) => step.in_turn(turn),
        None => step,
    }
}
