//! The durable event log, its read models, command receipts, pending effects
//! and attachment files, in one PostgreSQL database, and the PostgreSQL
//! cluster botd runs to hold it.
//!
//! The log is the source of truth and is kept forever. A writer loads a
//! stream's state with [`Reader::load`], decides, and hands the state and the
//! decision to [`Store::commit`], which writes the receipt, the events, the
//! read-model rows and the pending effects in one transaction and returns the
//! state with the batch folded in. [`Store::commit_group`] commits several
//! such batches under one transaction and one flush, each still atomic on
//! its own. Read models are rows written from the
//! domain reducers' state, so [`Store::rebuild`] reproduces them exactly by
//! replaying the log.
//!
//! The activity log lives in the same database. A step that is not a domain
//! event, such as a tool call or a wait for the model, is described with
//! [`NewStep`] and handed to a [`Recorder`], which returns at once and writes
//! it a moment later; a step that belongs to a command rides in
//! [`Batch::steps`] and commits with it.
//!
//! The API is synchronous. The client blocks, and the engine owns the store on
//! one thread.

mod activity;
mod attachments;
mod backup;
mod batch;
mod cluster;
mod codec;
mod connection;
mod error;
mod import;
mod log;
mod meta;
mod origins;
mod read;
mod record;
mod redact;
mod schema;
mod store;
mod stream;
mod target;
#[cfg(feature = "testing")]
pub mod testing;
mod url;

pub use activity::{DEFAULT_INLINE_LIMIT, NewStep, Phase, PreparedStep, SpanId, StepSink};
pub use attachments::{Attachments, Copied};
pub use backup::{BackupError, EmptyDatabase, Find, Tools, ensure_empty, ensure_store};
pub use batch::{
    Batch, Committed, Decision, EffectKind, EffectPosition, NewEffect, Outcome, PendingEffect,
    Receipt,
};
pub use cluster::{Cluster, ClusterError, ClusterSpec, NewCluster};
pub use connection::Durability;
pub use error::{CommitError, ErrorKind, FormatPart, OpenError, StoreError};
pub use import::Imported;
pub use log::{LogError, LogReader, MAX_ANSWER_BYTES, Pruned, STATEMENT_TIMEOUT_MS, Viewer};
pub use origins::EventRef;
pub use read::{
    BotView, ItemView, MAX_PAGE, PlainSession, ProjectView, Reader, RequestView, ResultSummary,
    ThreadView, TurnView,
};
pub use record::{Recorder, RecorderSettings, RecorderStats};
pub use redact::{MIN_SECRET_LEN, REDACTED, Redactor};
pub use schema::{READ_MODEL_VERSION, SCHEMA_VERSION, WRITE_LOCK_TABLE};
pub use store::{
    PeerBinding, PeerCommitError, PeerSource, PeerTask, ReadHandle, RebuildReport, Store,
    StoreSettings,
};
pub use stream::Stream;
pub use target::{DatabaseInfo, Target, TargetError};
