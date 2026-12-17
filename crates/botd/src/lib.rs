//! The botd package: the `botd` daemon and the `bot` command, which
//! share the code here.

pub mod config;
pub mod serve;
pub mod session;

/// Exit codes. Usage errors share clap's code, 2.
pub mod exit {
    pub const FAILURE: u8 = 1;
    pub const USAGE: u8 = 2;
    /// A configuration file or variable does not match the schema.
    pub const INVALID_CONFIG: u8 = 3;
    /// `botd` found another server holding the instance lock.
    pub const ALREADY_RUNNING: u8 = 4;
}
