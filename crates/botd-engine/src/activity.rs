//! Reading and pruning the activity log for a caller.
//!
//! The server may not read the store, so a request for the log comes here.
//! Two readers serve the requests, each behind a lock and opened by the first
//! request that needs it: the user's, and the agents'. They share no
//! connection and no lock, so an agent's slow question never holds up the
//! user's, and a question that waits for another waits for at most the
//! statement timeout. The agents take turns on theirs: the server lets each
//! of its connections ask one question at a time.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use botd_domain::ContentHash;
use botd_store::{
    Answer, Attachments, LogError, LogReader, MAX_ANSWER_BYTES, Pruned, Query, Target, Viewer,
};
use serde_json::Value;

pub(crate) struct ActivityLog {
    database: Target,
    attachments: PathBuf,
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
    pub(crate) fn new(database: Target, attachments: PathBuf) -> Self {
        Self {
            database,
            attachments,
            user: Lane::default(),
            agents: Lane::default(),
        }
    }

    /// Answers `query` as `viewer`. A row or a span shown in full gets the
    /// body it keeps in an attachment file.
    pub(crate) fn read(&self, viewer: &Viewer, query: &Query) -> Result<Answer, LogError> {
        let lane = match viewer {
            Viewer::Admin => &self.user,
            Viewer::Bot { .. } | Viewer::Session { .. } => &self.agents,
        };
        let answer = lane.with(&self.database, |reader| reader.query(viewer, query))?;
        Ok(match answer {
            Answer::Row(mut row) => {
                self.inline(&mut row, "body_attachment", "body");
                Answer::Row(row)
            }
            Answer::Span(mut span) => {
                self.inline(&mut span, "start_attachment", "start_body");
                self.inline(&mut span, "end_attachment", "end_body");
                Answer::Span(span)
            }
            other => other,
        })
    }

    /// Closes the connections now. A connection closes by blocking on a
    /// runtime of its own, which panics on a thread that drives async
    /// tasks, so this runs on a blocking thread.
    pub(crate) fn close(&self) {
        drop(self.user.close());
        drop(self.agents.close());
    }

    pub(crate) fn prune(&self, before: &str) -> Result<Pruned, LogError> {
        let files = Attachments::open(&self.attachments)
            .map_err(|e| LogError::Unavailable(format!("the attachment folder: {e}")))?;
        self.user
            .with(&self.database, |reader| reader.prune(before, &files))
    }

    /// Puts what the attachment named in `from` holds into `into`, when the
    /// row has an attachment. A file that cannot be read leaves `into` null
    /// and says why in `<into>_unreadable`.
    fn inline(&self, row: &mut Value, from: &str, into: &str) {
        let Some(hash) = row.get(from).and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        match self.read_attachment(&hash) {
            Ok(body) => row[into] = body,
            Err(why) => row[format!("{into}_unreadable")] = Value::String(why),
        }
    }

    fn read_attachment(&self, hash: &str) -> Result<Value, String> {
        use std::io::Read as _;
        let hash: ContentHash = hash.parse().map_err(|e| format!("{hash}: {e}"))?;
        let files = Attachments::open(&self.attachments).map_err(|e| e.to_string())?;
        let file = files.open_file(&hash).map_err(|e| format!("{hash}: {e}"))?;
        let mut text = String::new();
        file.take(u64::try_from(MAX_ANSWER_BYTES).unwrap_or(u64::MAX))
            .read_to_string(&mut text)
            .map_err(|e| format!("{hash}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("{hash}: {e}"))
    }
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
