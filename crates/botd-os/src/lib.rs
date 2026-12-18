//! What botd does differently on each operating system.
//!
//! - [`console`]: reading a line without echo, and leaving the terminal or
//!   console a background server was started from.
//! - [`endpoint`]: the local endpoint servers listen on and clients reach.
//!   A Unix domain socket on macOS and Linux. On Windows, a named pipe
//!   named for the socket's path, whose access list grants only the user
//!   who made it and which refuses remote clients.
//! - [`private`]: folders and files only their owner can read. POSIX modes
//!   on Unix. On Windows, the access list a file inherits from the user's
//!   profile, which botd's folders sit under.
//! - [`process`] (Windows only): job objects, the Windows counterpart of a
//!   process group a server owns, whose processes end when the server's
//!   last handle to the job closes, however the server exits; suspended
//!   starts; process start times; and the environment of a new logon.
//!
//! It knows nothing of botd's types or protocol. It is the one crate the
//! workspace lets use `unsafe`, and only its Windows modules do.

pub mod console;
pub mod endpoint;
pub mod private;

#[cfg(windows)]
pub mod process;
#[cfg(windows)]
mod win;
