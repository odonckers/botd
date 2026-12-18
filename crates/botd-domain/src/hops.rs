//! How many steps between bots led to a turn, a task or a message.
//!
//! A person's message starts a chain at [`Hops::ZERO`]. Each step one bot
//! takes towards another (a message, an escalation, a hand-off) is the next
//! count, and the turn that step wakes carries it, so a chain of bots that
//! answer each other ends at the server's limit, whatever the chain passes
//! through on the way.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A count of steps between bots.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Hops(u32);

impl Hops {
    /// A person's message, or anything no bot's step led to.
    pub const ZERO: Self = Self(0);

    pub const fn new(count: u32) -> Self {
        Self(count)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    /// The count of the step that follows one at this count.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Whether this is [`Hops::ZERO`], which a stored record leaves out.
    pub const fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Hops {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
