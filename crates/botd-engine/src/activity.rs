//! Reading and pruning the activity log for a caller.
//!
//! The server may not read the store, so a request for the log comes here.
//! Two readers serve the requests, each behind a lock and opened by the first
//! request that needs it: the user's, and the agents'. They share no
//! connection and no lock, so an agent's slow question never holds up the
//! user's, and a question that waits for another waits for at most the
//! statement timeout. The agents take turns on theirs: the server lets each
//! of its connections ask one question at a time.

use std::sync::{Arc, Mutex, PoisonError};

use botd_domain::{ActivityAnswer, ActivityBound, ActivityQuery, ContentHash};
use botd_store::{Attachments, LogError, LogReader, MAX_ANSWER_BYTES, Pruned, Target, Viewer};
use serde_json::Value;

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
        }
    }

    /// Answers `query` as `viewer`. A row or a span shown in full gets the
    /// body it keeps in an attachment file.
    pub(crate) fn read(
        &self,
        viewer: &Viewer,
        query: &ActivityQuery,
    ) -> Result<ActivityAnswer, LogError> {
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
