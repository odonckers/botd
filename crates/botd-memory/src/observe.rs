//! What a [`Client`](crate::Client) reports of each call it makes, so the
//! caller can keep a record of them without the client knowing how.

use std::fmt;
use std::sync::Arc;

use botd_domain::{BotName, MemoryAnswer, MemoryCall, Origin};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

/// Which call a client made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallKind {
    Prime,
    Remember,
    Curate,
}

impl CallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prime => "prime",
            Self::Remember => "remember",
            Self::Curate => "curate",
        }
    }
}

/// One report. Every `Started` is followed by one `Finished` with the same
/// `call`, unless the process stops first.
#[derive(Clone, PartialEq, Debug)]
pub enum Observation {
    Started {
        call: Uuid,
        kind: CallKind,
        bot: BotName,
        /// Who the client was made to act for, if it was. The memory server
        /// never sees it; the record of the call does.
        by: Option<Origin>,
        /// The request the call sent. A bulk import is its file count.
        input: Value,
    },
    Finished {
        call: Uuid,
        kind: CallKind,
        bot: BotName,
        by: Option<Origin>,
        /// What the server answered, or why there was no answer. A bulk
        /// export is its file count.
        outcome: Result<Value, String>,
    },
}

/// Receives the reports. It runs on the calling task, so it must return at
/// once and never fail the call.
pub trait Observer: Send + Sync + fmt::Debug {
    fn observe(&self, report: Observation);
}

/// Reports one call. A call whose future is dropped before it answers is
/// reported as cancelled, so a report never stays open.
pub(crate) struct Watch {
    observer: Arc<dyn Observer>,
    call: Uuid,
    kind: CallKind,
    bot: BotName,
    by: Option<Origin>,
    done: bool,
}

impl Watch {
    pub(crate) fn begin(
        observer: &Arc<dyn Observer>,
        kind: CallKind,
        bot: &BotName,
        by: Option<&Origin>,
        input: Value,
    ) -> Self {
        let call = Uuid::new_v4();
        observer.observe(Observation::Started {
            call,
            kind,
            bot: bot.clone(),
            by: by.cloned(),
            input,
        });
        Self {
            observer: observer.clone(),
            call,
            kind,
            bot: bot.clone(),
            by: by.cloned(),
            done: false,
        }
    }

    pub(crate) fn finish(mut self, outcome: Result<Value, String>) {
        self.report(outcome);
    }

    fn report(&mut self, outcome: Result<Value, String>) {
        self.done = true;
        self.observer.observe(Observation::Finished {
            call: self.call,
            kind: self.kind,
            bot: self.bot.clone(),
            by: self.by.clone(),
            outcome,
        });
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if !self.done {
            self.report(Err("cancelled before the server answered".to_owned()));
        }
    }
}

pub(crate) fn value(of: &impl Serialize) -> Value {
    serde_json::to_value(of).unwrap_or_else(|e| json!({ "unserializable": e.to_string() }))
}

/// A curation call as the record keeps it. An import is its file names, not
/// their text.
pub(crate) fn call_value(call: &MemoryCall) -> Value {
    match call {
        MemoryCall::Import { files } => json!({ "call": "import", "files": files.len() }),
        other => value(other),
    }
}

/// A curation answer as the record keeps it. An export is its file count, not
/// the mind.
pub(crate) fn answer_value(answer: &MemoryAnswer) -> Value {
    match answer {
        MemoryAnswer::Exported(export) => {
            json!({ "answer": "exported", "files": export.files.len() })
        }
        other => value(other),
    }
}
