//! Reading and pruning the activity log for a caller.
//!
//! The server may not read the store, so a request for the log comes here.
//! Two readers serve the requests, each behind a lock and opened by the first
//! request that needs it: the user's, and the agents'. They share no
//! connection and no lock, so an agent's slow question never holds up the
//! user's, and a question that waits for another waits for at most the
//! statement timeout. The agents take turns on theirs, and the server lets
//! each of its connections ask one question at a time.
//!
//! The agents' turns are kept in an [`AgentLine`] in front of the blocking
//! pool. A question that waited for the reader's lock on a blocking thread
//! would hold the thread while it waited, and enough slow agent connections
//! would hold every thread the runtime has, and the user's question, which
//! needs one, would wait behind them. The line makes a question wait without
//! a thread, and refuses the ones that come when it is full.

use std::sync::{Arc, Mutex, PoisonError};

use botd_domain::{ActivityAnswer, ActivityBound, ActivityQuery, ContentHash};
use botd_store::{Attachments, LogError, LogReader, MAX_ANSWER_BYTES, Pruned, Target, Viewer};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How many agent questions may be in the line at once, the one that runs
/// and the ones waiting for it. A question comes from a connection that has
/// no other in flight, and takes up to ten seconds, so a line of eight
/// holds a question for at most about eighty seconds before it runs.
const AGENT_LINE: usize = 8;

/// The line the agents' questions wait in, and the place at its head.
struct AgentLine {
    /// The places in the line, the running one included.
    places: Arc<Semaphore>,
    /// The one place that runs.
    head: Arc<Semaphore>,
}

/// A question's place in the line, held until its work ends.
struct Turn {
    _place: OwnedSemaphorePermit,
    _head: OwnedSemaphorePermit,
}

impl AgentLine {
    fn new() -> Self {
        Self {
            places: Arc::new(Semaphore::new(AGENT_LINE)),
            head: Arc::new(Semaphore::new(1)),
        }
    }

    /// Waits for the head of the line, or refuses at once when the line is
    /// full. The turn ends when the value drops, which the question's own
    /// thread does, so a caller that gives up waiting for the answer does
    /// not make room for a question while the old one still runs.
    async fn enter(&self) -> Result<Turn, LogError> {
        let place = Arc::clone(&self.places).try_acquire_owned().map_err(|_| {
            LogError::Unavailable(
                "too many questions from agents are waiting for the activity log; \
                 ask again in a moment"
                    .to_owned(),
            )
        })?;
        let head = Arc::clone(&self.head)
            .acquire_owned()
            .await
            .map_err(|_| LogError::Unavailable("the activity log is closed".to_owned()))?;
        Ok(Turn {
            _place: place,
            _head: head,
        })
    }
}

pub(crate) struct ActivityLog {
    database: Target,
    /// The folder the recorder writes step bodies to, shared with it. It is
    /// not opened again here: opening removes the temporary files of the
    /// writes in flight.
    attachments: Arc<Attachments>,
    /// The user's questions, and the prune.
    user: Lane,
    /// Every agent's questions.
    agents: Lane,
    line: AgentLine,
}

/// A reader behind a lock, opened by its first question.
#[derive(Default)]
struct Lane(Mutex<Option<LogReader>>);

impl Lane {
    /// Takes the reader out, to close it.
    fn close(&self) -> Option<LogReader> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn with<T>(
        &self,
        database: &Target,
        f: impl FnOnce(&mut LogReader) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *slot {
            Some(reader) => f(reader),
            empty => {
                let opened = LogReader::open(database).map_err(|e| {
                    LogError::Unavailable(format!("the activity log is not open: {e}"))
                })?;
                f(empty.insert(opened))
            }
        }
    }

    /// Takes the reader out, to close it, while no one else holds the lane.
    fn take(&mut self) -> Option<LogReader> {
        self.0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl ActivityLog {
    pub(crate) fn new(database: Target, attachments: Arc<Attachments>) -> Self {
        Self {
            database,
            attachments,
            user: Lane::default(),
            agents: Lane::default(),
            line: AgentLine::new(),
        }
    }

    /// Answers `query` as `viewer` on a blocking thread. The user's question
    /// goes at once. An agent's waits its turn first, without a thread, or is
    /// refused when too many wait: see [`AgentLine`].
    pub(crate) async fn ask(
        self: Arc<Self>,
        viewer: Viewer,
        query: ActivityQuery,
    ) -> Result<ActivityAnswer, LogError> {
        let turn = match viewer {
            Viewer::Admin => None,
            Viewer::Bot { .. } | Viewer::Session(_) => Some(self.line.enter().await?),
        };
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            self.read(&viewer, &query)
        })
        .await
        .map_err(|e| LogError::Unavailable(format!("the read did not finish: {e}")))?
    }

    /// Answers `query` as `viewer`. A row or a span shown in full gets the
    /// body it keeps in an attachment file.
    fn read(&self, viewer: &Viewer, query: &ActivityQuery) -> Result<ActivityAnswer, LogError> {
        let lane = match viewer {
            Viewer::Admin => &self.user,
            Viewer::Bot { .. } | Viewer::Session(_) => &self.agents,
        };
        let mut answer = lane.with(&self.database, |reader| reader.query(viewer, query))?;
        match &mut answer {
            ActivityAnswer::Row { row } => self.fill(&mut Slot {
                body: &mut row.body,
                attachment: row.body_attachment,
                unreadable: &mut row.body_unreadable,
            }),
            ActivityAnswer::Span { span } => {
                self.fill(&mut Slot {
                    body: &mut span.start_body,
                    attachment: span.start_attachment,
                    unreadable: &mut span.start_body_unreadable,
                });
                self.fill(&mut Slot {
                    body: &mut span.end_body,
                    attachment: span.end_attachment,
                    unreadable: &mut span.end_body_unreadable,
                });
            }
            ActivityAnswer::Rows { .. }
            | ActivityAnswer::Spans { .. }
            | ActivityAnswer::Sql { .. } => {}
        }
        Ok(answer)
    }

    /// Closes the connections now. A connection closes by blocking on a
    /// runtime of its own, which panics on a thread that drives async
    /// tasks, so this runs on a blocking thread.
    pub(crate) fn close(&self) {
        drop(self.user.close());
        drop(self.agents.close());
    }

    pub(crate) fn prune(&self, before: &ActivityBound) -> Result<Pruned, LogError> {
        self.user.with(&self.database, |reader| {
            reader.prune(before, &self.attachments)
        })
    }

    /// Reads the body a row or a span keeps in an attachment file into the
    /// slot. A file that cannot be read leaves the body empty and says why.
    fn fill(&self, slot: &mut Slot<'_>) {
        let Some(hash) = slot.attachment else {
            return;
        };
        match self.read_attachment(&hash) {
            Ok(body) => *slot.body = Some(body),
            Err(why) => *slot.unreadable = Some(why),
        }
    }

    fn read_attachment(&self, hash: &ContentHash) -> Result<Value, String> {
        use std::io::Read as _;
        let file = self
            .attachments
            .open_file(hash)
            .map_err(|e| format!("{hash}: {e}"))?;
        let mut text = String::new();
        file.take(u64::try_from(MAX_ANSWER_BYTES).unwrap_or(u64::MAX))
            .read_to_string(&mut text)
            .map_err(|e| format!("{hash}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("{hash}: {e}"))
    }
}

/// The three fields of a row or one end of a span that describe one body:
/// the body, the file it was moved to, and why that file could not be read.
struct Slot<'a> {
    body: &'a mut Option<Value>,
    attachment: Option<ContentHash>,
    unreadable: &'a mut Option<String>,
}

/// The engine closes the log on a blocking thread when it shuts down. A log
/// dropped any other way, on whichever thread drops the last handle to the
/// engine, closes its connections on a thread of its own, because that
/// thread may be one that drives async tasks.
impl Drop for ActivityLog {
    fn drop(&mut self) {
        let readers = (self.user.take(), self.agents.take());
        if readers.0.is_some() || readers.1.is_some() {
            let _ = std::thread::Builder::new()
                .name("botd-log-close".to_owned())
                .spawn(move || drop(readers));
        }
    }
}
