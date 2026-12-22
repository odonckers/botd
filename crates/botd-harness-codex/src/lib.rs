//! Harness adapter that drives the Codex app-server.

#[cfg(all(any(test, feature = "offline-codex"), target_os = "macos"))]
mod isolation;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "No Codex transport is registered yet")
)]
mod protocol;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "No Codex driver is registered yet")
)]
mod transport;

#[cfg_attr(
    not(any(test, all(feature = "offline-codex", target_os = "macos"))),
    expect(dead_code, reason = "No Codex driver is registered yet")
)]
mod account;

#[cfg(all(feature = "offline-codex", target_os = "macos"))]
pub use protocol::driver::offline::Fixture;
