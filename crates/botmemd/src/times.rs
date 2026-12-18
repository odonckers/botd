//! Times as the protocol writes them, and as the index keeps them.

use time::OffsetDateTime;

pub use botd_memory_server::times::{format, now, parse};

/// Nanoseconds since the Unix epoch, as a time.
pub fn from_nanos(nanos: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(nanos))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}
