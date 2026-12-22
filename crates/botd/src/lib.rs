//! The botd package: the `botd` daemon and its command line, one binary.

pub mod agent_session;
pub mod ask;
pub mod backup;
pub mod bots;
pub mod bridge;
pub mod capture;
pub mod cli;
pub mod config;
pub(crate) mod configure;
pub mod decisions;
pub mod devices;
pub mod help;
pub mod log;
pub mod memory;
pub mod paths;
pub mod peer_admin;
pub mod peer_send;
pub mod project;
pub mod reload;
pub mod serve;
pub mod service;
pub mod session;
pub(crate) mod size;
pub mod soul;
pub mod status;
pub mod tasks;
pub mod time;

/// Exit codes. Usage errors share clap's code, 2.
pub mod exit {
    pub const FAILURE: u8 = 1;
    pub const USAGE: u8 = 2;
    /// A configuration file or variable does not match the schema.
    pub const INVALID_CONFIG: u8 = 3;
    /// `botd` found another server holding the profile lock.
    pub const ALREADY_RUNNING: u8 = 4;
}
