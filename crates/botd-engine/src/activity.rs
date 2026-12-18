//! Reading and pruning the activity log for a caller.
//!
//! The server may not read the store, so a request for the log comes here.
//! One [`LogReader`] serves them all, behind a lock, opened by the first
//! request: a question that waits for another waits for at most the
//! statement timeout.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use botd_domain::ContentHash;
use botd_store::{
    Answer, Attachments, LogError, LogReader, MAX_ANSWER_BYTES, Query, Target, Viewer,
};
use serde_json::Value;

pub(crate) struct ActivityLog {
    database: Target,
    attachments: PathBuf,
    reader: Mutex<Option<LogReader>>,
}

impl ActivityLog {
    pub(crate) fn new(database: Target, attachments: PathBuf) -> Self {
        Self {
            database,
            attachments,
            reader: Mutex::new(None),
        }
    }

    /// Answers `query` as `viewer`. A row or a span shown in full gets the
    /// body it keeps in an attachment file.
    pub(crate) fn read(&self, viewer: &Viewer, query: &Query) -> Result<Answer, LogError> {
        let answer = self.with(|reader| reader.query(viewer, query))?;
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

    pub(crate) fn prune(&self, before: &str) -> Result<u64, LogError> {
        self.with(|reader| reader.prune(before))
    }

    fn with<T>(
        &self,
        f: impl FnOnce(&mut LogReader) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let mut guard = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_none() {
            let reader = LogReader::open(&self.database)
                .map_err(|e| LogError::Unavailable(format!("the activity log is not open: {e}")))?;
            *guard = Some(reader);
        }
        let reader = guard
            .as_mut()
            .ok_or_else(|| LogError::Unavailable("the activity log is not open".to_owned()))?;
        f(reader)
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
