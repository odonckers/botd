//! The harness adapter interface: the driver and session traits every
//! adapter implements, the normalized events they emit, and shared
//! supervision of harness child processes.
//!
//! The capability types live in `botd-domain`, because clients branch on
//! them and may not depend on this crate.
//!
//! With the `fake` feature, [`fake`] is a scripted harness that runs as a
//! real child process, for tests of this interface and of the engine.

mod adapter;
mod env;
mod event;
pub mod ids;
mod process;

#[cfg(feature = "fake")]
pub mod fake;

pub use adapter::{
    BoxFuture, EnsureThread, FirstPromptIntro, ForkThread, HarnessDriver, HarnessError,
    HarnessSession, OpenSession, Probe, RollbackTarget, SESSION_EVENT_BUFFER, Session, Skill,
    SteerInput, ToolEndpoint, TurnInput, skills_text,
};
/// The domain vocabulary the interface is written in, for adapters, which
/// reach the domain only through this crate.
pub use botd_domain as domain;
pub use botd_domain::TurnObservation;
pub use env::Environment;
pub use event::{ApprovalEvidence, HarnessEvent, SessionStatus, ThreadDisposition};

pub use process::{
    AGENT_MARKER, LedgerEntry, OwnedProcess, ProcessLedger, ProgramSpec, Reaped, STDERR_KEPT,
    ServerInstanceId, StartTime, Stderr, parent_of, runs_under_agent, start_time,
};
