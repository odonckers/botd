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
//! The API is synchronous. The client blocks, and the engine owns the store on
//! one thread. That thread must not be inside a Tokio runtime, because the
//! client runs its own.

// `testing` names this crate by its own name, so that this crate's tests can
// include its source and the crates that depend on it can use it, alike.
#[cfg(feature = "testing")]
extern crate self as botd_store;

mod attachments;
mod batch;
mod cluster;
mod codec;
mod error;
mod read;
mod schema;
mod store;
mod stream;
mod target;
#[cfg(feature = "testing")]
pub mod testing;
mod url;

pub use attachments::Attachments;
pub use batch::{
    Batch, Committed, Decision, EffectKind, EffectPosition, NewEffect, Outcome, PendingEffect,
    Receipt,
};
pub use cluster::{Cluster, ClusterError, ClusterSpec};
pub use error::{CommitError, ErrorKind, FormatPart, OpenError, StoreError};
pub use read::{
    ItemView, MAX_PAGE, ProjectView, Reader, RequestView, ResultSummary, ThreadView, TurnView,
};
pub use schema::{READ_MODEL_VERSION, SCHEMA_VERSION, WRITE_LOCK};
pub use store::{Durability, ReadHandle, RebuildReport, Store, StoreSettings};
pub use stream::Stream;
pub use target::{Target, TargetError};
