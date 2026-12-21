//! Harness adapter that drives the Codex app-server.

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "No Codex transport is registered yet")
)]
mod protocol;
