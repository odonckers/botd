//! A scripted fake provider, the test instrument for the adapter interface
//! and the engine.
//!
//! The fake is a real child process: a test binary that calls
//! [`run_child`] when [`is_child`] says it was started as the fake. It runs
//! in its own process group and is recorded in the process ledger like any
//! provider, so tests exercise the same supervision real adapters use. What
//! it does is set by a [`Script`], in a line format meant to be read in a
//! failing test.

mod child;
mod script;
mod session;
mod wire;

pub use child::{CHILD_ENV, LOG_ENV, SCRIPT_ENV, is_child, run_child};
pub use script::{Script, ScriptError, Step};
pub use session::{FakeDriver, FakeProgram, FakeSession};
