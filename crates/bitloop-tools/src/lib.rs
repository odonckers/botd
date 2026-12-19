//! Workspace tools for Bitloop: `read`, `grep`, `find`, `ls`, `edit` and
//! `write` on a folder, `fetch` on the web, and what the model is told of a
//! command, with the guards that go with them: credential files the file
//! tools never touch, secrets stripped from what a tool brings back, and a
//! `fetch` kept off the local network.
//!
//! The tools run on a desktop or a server. Nothing here starts a process.

pub mod command;
pub mod fetch;
pub mod files;
pub mod guard;
pub mod redact;
