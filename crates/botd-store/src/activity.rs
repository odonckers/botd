//! Steps: the finer record of what botd did, beside the event log.
//!
//! A step is a row of the `steps` table: a prompt sent, a tool call, a wait
//! for the model. A caller describes one with [`NewStep`]. A
//! [`Recorder`](crate::Recorder) turns it into a [`PreparedStep`], with its
//! secrets redacted and its body written as JSON text, and either queues it
//! for the writer or hands it to [`Batch`](crate::Batch) to commit with a
//! command. Nothing else can make a [`PreparedStep`], so no step reaches the
//! database unredacted.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use botd_domain::{StepKind, ThreadId, TurnId};
use postgres::GenericClient;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::attachments::Attachments;
use crate::codec::{nul_free, params};
use crate::error::StoreError;
use crate::redact::Redactor;

/// The default of `store.inline_limit`: the largest body kept in a row.
pub const DEFAULT_INLINE_LIMIT: usize = 64 * 1024;

/// Whether a step happens at a moment or bounds a span.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// One row.
    Point,
    /// The first row of a span.
    Start,
    /// The last row of a span, sharing the start's [`SpanId`].
    End,
}

impl Phase {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

/// The id a span's `start` and `end` rows share.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SpanId(Uuid);

/// Where [`SpanId::derived`] ids live: the ASCII of `botd steps`.
const SPAN_NAMESPACE: Uuid = Uuid::from_u128(0x626f_7464_2073_7465_7073_0000_0000_0001);

impl SpanId {
    /// A new span, for one whose start and end are seen by the same caller.
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    /// The same span for the same `purpose` and `source`, so the start and
    /// the end of a span can be written by different commands, even by
    /// different runs of botd, and still meet.
    #[must_use]
    pub fn derived(purpose: &str, source: Uuid) -> Self {
        let mut name = purpose.as_bytes().to_vec();
        name.push(0);
        name.extend_from_slice(source.as_bytes());
        Self(Uuid::new_v5(&SPAN_NAMESPACE, &name))
    }

    /// A span a caller names itself, such as a memory call's id.
    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for SpanId {
    fn default() -> Self {
        Self::new()
    }
}

/// How a step came about, as far as botd knows today. A later change defines
/// origins fully; the column is one `jsonb` so that change adds no table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    /// botd did it on its own: a boot, a timeout, a session it opened.
    Daemon,
    /// A person did it through a client.
    User,
    /// A provider's agent did it.
    Provider,
}

impl Via {
    fn origin(self) -> Value {
        json!({
            "via": match self {
                Self::Daemon => "daemon",
                Self::User => "user",
                Self::Provider => "provider",
            }
        })
    }
}

/// A step as its caller describes it.
#[derive(Clone, Debug)]
pub struct NewStep {
    id: Uuid,
    at: SystemTime,
    kind: StepKind,
    phase: Phase,
    span: Option<SpanId>,
    summary: String,
    bot: Option<String>,
    thread: Option<ThreadId>,
    turn: Option<TurnId>,
    task: Option<String>,
    via: Via,
    body: Option<Value>,
}

impl NewStep {
    fn new(kind: StepKind, phase: Phase, span: Option<SpanId>, summary: impl Into<String>) -> Self {
        Self {
            id: Uuid::now_v7(),
            at: SystemTime::now(),
            kind,
            phase,
            span,
            summary: summary.into(),
            bot: None,
            thread: None,
            turn: None,
            task: None,
            via: Via::Daemon,
            body: None,
        }
    }

    /// A step that happens at one moment. `summary` is one line.
    pub fn point(kind: StepKind, summary: impl Into<String>) -> Self {
        Self::new(kind, Phase::Point, None, summary)
    }

    /// The first row of a span.
    pub fn start(kind: StepKind, span: SpanId, summary: impl Into<String>) -> Self {
        Self::new(kind, Phase::Start, Some(span), summary)
    }

    /// The last row of a span. Its kind is usually the start's.
    pub fn end(kind: StepKind, span: SpanId, summary: impl Into<String>) -> Self {
        Self::new(kind, Phase::End, Some(span), summary)
    }

    /// The thread the step belongs to. A step on a thread of no bot is on a
    /// session, so its session is the thread too.
    #[must_use]
    pub const fn on_thread(mut self, thread: ThreadId) -> Self {
        self.thread = Some(thread);
        self
    }

    #[must_use]
    pub const fn in_turn(mut self, turn: TurnId) -> Self {
        self.turn = Some(turn);
        self
    }

    #[must_use]
    pub fn for_bot(mut self, bot: impl Into<String>) -> Self {
        self.bot = Some(bot.into());
        self
    }

    #[must_use]
    pub const fn via(mut self, via: Via) -> Self {
        self.via = via;
        self
    }

    #[must_use]
    pub fn with_body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// When the step happened, if not when it was described.
    #[must_use]
    pub const fn at(mut self, at: SystemTime) -> Self {
        self.at = at;
        self
    }

    pub const fn id(&self) -> Uuid {
        self.id
    }

    /// The thread the step was put on.
    pub const fn thread(&self) -> Option<ThreadId> {
        self.thread
    }

    /// Whether the step already names a bot.
    pub const fn has_bot(&self) -> bool {
        self.bot.is_some()
    }

    /// Redacts and encodes the step. Called by [`Recorder::prepare`](crate::Recorder::prepare).
    pub(crate) fn prepare(self, redactor: &Redactor) -> PreparedStep {
        let text = |s: &str| redactor.redact(&nul_free(s)).into_owned();
        let body = self.body.map(|mut body| {
            redactor.scrub_value(&mut body);
            body.to_string()
        });
        // A thread of a bot is no plain session.
        let session = self
            .thread
            .filter(|_| self.bot.is_none())
            .map(|t| t.to_string());
        PreparedStep {
            id: self.id,
            at: self.at,
            bot: self.bot.map(|b| text(&b)),
            session,
            thread: self.thread.map(|t| t.to_string()),
            task: self.task.map(|t| text(&t)),
            turn: self.turn.map(|t| t.to_string()),
            kind: self.kind,
            phase: self.phase,
            span: self.span.map(SpanId::as_uuid),
            origin: self.via.origin().to_string(),
            summary: text(&self.summary),
            body,
        }
    }
}

/// A step ready to write: its secrets redacted and its body encoded. Only a
/// [`Recorder`](crate::Recorder) makes one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PreparedStep {
    id: Uuid,
    at: SystemTime,
    bot: Option<String>,
    session: Option<String>,
    thread: Option<String>,
    task: Option<String>,
    turn: Option<String>,
    kind: StepKind,
    phase: Phase,
    span: Option<Uuid>,
    origin: String,
    summary: String,
    body: Option<String>,
}

impl PreparedStep {
    pub const fn id(&self) -> Uuid {
        self.id
    }

    pub const fn kind(&self) -> StepKind {
        self.kind
    }

    /// What the step costs to hold in the queue.
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.kind.as_str().len()
            + self.summary.len()
            + self.origin.len()
            + self.body.as_ref().map_or(0, String::len)
    }

    pub(crate) const fn at(&self) -> SystemTime {
        self.at
    }

    /// The step the writer records when it dropped some, in place of them.
    pub(crate) fn dropped(count: u64, first: SystemTime, last: SystemTime, reason: &str) -> Self {
        let secs = |t: SystemTime| {
            t.duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64())
        };
        Self {
            id: Uuid::now_v7(),
            at: SystemTime::now(),
            bot: None,
            session: None,
            thread: None,
            task: None,
            turn: None,
            kind: StepKind::LogDropped,
            phase: Phase::Point,
            span: None,
            origin: Via::Daemon.origin().to_string(),
            summary: format!("dropped {count} steps: {reason}"),
            body: Some(
                json!({
                    "count": count,
                    "reason": reason,
                    "first_at": secs(first),
                    "last_at": secs(last),
                })
                .to_string(),
            ),
        }
    }
}

/// What a row holds in place of a body that could not be kept.
fn lost_body(bytes: usize, why: &std::io::Error) -> String {
    json!({
        "body_lost": {
            "bytes": bytes,
            "why": format!("the attachment could not be written: {why}"),
        }
    })
    .to_string()
}

/// Where a step's large body goes, and how large is large.
///
/// The writer and the store's commit path share one, so a limit set while
/// botd runs applies to both.
#[derive(Clone)]
pub struct StepSink {
    attachments: Option<Arc<Attachments>>,
    inline_limit: Arc<AtomicUsize>,
}

impl StepSink {
    /// A sink that keeps a body over `inline_limit` bytes in `attachments`.
    ///
    /// The folder is shared, and opened once: [`Attachments::open`] removes
    /// the temporary files it finds, which are those of a crash and also
    /// those of a write in flight, so whatever else reads or prunes the
    /// folder holds this one and does not open it again.
    #[must_use]
    pub fn new(attachments: Arc<Attachments>, inline_limit: usize) -> Self {
        Self {
            attachments: Some(attachments),
            inline_limit: Arc::new(AtomicUsize::new(inline_limit)),
        }
    }

    /// A sink with no attachment folder: every body stays in its row.
    #[must_use]
    pub fn inline_only() -> Self {
        Self {
            attachments: None,
            inline_limit: Arc::new(AtomicUsize::new(usize::MAX)),
        }
    }

    /// Changes `store.inline_limit`. A step already written is not moved.
    pub fn set_inline_limit(&self, bytes: usize) {
        self.inline_limit.store(bytes, Ordering::Relaxed);
    }

    pub fn inline_limit(&self) -> usize {
        self.inline_limit.load(Ordering::Relaxed)
    }
}

impl std::fmt::Debug for StepSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepSink")
            .field("inline_limit", &self.inline_limit())
            .finish_non_exhaustive()
    }
}

/// Writes `steps` in one statement and returns how many rows are new. A step
/// whose id is already there is skipped, so writing a step again changes
/// nothing. A body over the sink's limit goes to the attachment folder first
/// and the row links its hash.
///
/// A body whose attachment cannot be written is lost, not the command's
/// problem: the row keeps its summary and its body says it was lost
/// ([`lost_body`]). The record never fails the work it records.
pub(crate) fn insert(
    db: &mut impl GenericClient,
    sink: &StepSink,
    steps: &[PreparedStep],
) -> Result<u64, StoreError> {
    if steps.is_empty() {
        return Ok(0);
    }
    let limit = sink.inline_limit();
    let mut bodies: Vec<Option<Cow<'_, str>>> = Vec::with_capacity(steps.len());
    let mut linked: Vec<Option<String>> = Vec::with_capacity(steps.len());
    for step in steps {
        let attached = match (&step.body, &sink.attachments) {
            (Some(body), Some(attachments)) if body.len() > limit => {
                Some((body, attachments.put(body.as_bytes())))
            }
            _ => None,
        };
        match attached {
            Some((_, Ok(hash))) => {
                bodies.push(None);
                linked.push(Some(hash.to_string()));
            }
            Some((body, Err(e))) => {
                bodies.push(Some(Cow::Owned(lost_body(body.len(), &e))));
                linked.push(None);
            }
            None => {
                bodies.push(step.body.as_deref().map(Cow::Borrowed));
                linked.push(None);
            }
        }
    }
    let bodies: Vec<Option<&str>> = bodies.iter().map(Option::as_deref).collect();
    let ids: Vec<String> = steps.iter().map(|s| s.id.to_string()).collect();
    let at: Vec<SystemTime> = steps.iter().map(|s| s.at).collect();
    let column = |f: fn(&PreparedStep) -> Option<&str>| -> Vec<Option<&str>> {
        steps.iter().map(f).collect()
    };
    let bot = column(|s| s.bot.as_deref());
    let session = column(|s| s.session.as_deref());
    let thread = column(|s| s.thread.as_deref());
    let task = column(|s| s.task.as_deref());
    let turn = column(|s| s.turn.as_deref());
    let kind: Vec<&str> = steps.iter().map(|s| s.kind.as_str()).collect();
    let phase: Vec<&str> = steps.iter().map(|s| s.phase.as_str()).collect();
    let span: Vec<Option<String>> = steps
        .iter()
        .map(|s| s.span.map(|u| u.to_string()))
        .collect();
    let origin: Vec<&str> = steps.iter().map(|s| s.origin.as_str()).collect();
    let summary: Vec<&str> = steps.iter().map(|s| s.summary.as_str()).collect();
    let inserted = db.execute(
        "INSERT INTO steps (id, at, bot, session, thread, task, turn, kind, phase, span,
             origin, summary, body, body_attachment)
         SELECT t.id::uuid, t.at, t.bot, t.session, t.thread, t.task, t.turn, t.kind, t.phase,
             t.span::uuid, t.origin::jsonb, t.summary, t.body::jsonb, t.body_attachment
         FROM unnest($1::text[], $2::timestamptz[], $3::text[], $4::text[], $5::text[],
             $6::text[], $7::text[], $8::text[], $9::text[], $10::text[], $11::text[],
             $12::text[], $13::text[], $14::text[])
             AS t(id, at, bot, session, thread, task, turn, kind, phase, span, origin, summary,
                 body, body_attachment)
         ON CONFLICT (id) DO NOTHING",
        params![
            ids, at, bot, session, thread, task, turn, kind, phase, span, origin, summary, bodies,
            linked
        ],
    )?;
    Ok(inserted)
}
