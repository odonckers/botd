//! Whole numbers with a ceiling of their own.

use toml_edit::Value;

use super::{ConfigValue, Kind, expected};

/// How many bot-to-bot steps one action may cause, from 0 to 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxHops(u8);

impl MaxHops {
    /// The most `max_hops` allows.
    pub const MAX: u8 = 64;

    pub const fn get(self) -> u32 {
        self.0 as u32
    }
}

impl ConfigValue for MaxHops {
    const KIND: Kind = Kind::Integer {
        min: 0,
        max: Self::MAX as i64,
    };
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let n = value.as_integer().ok_or_else(|| expected("an integer"))?;
        u8::try_from(n).map(Self).map_err(|e| e.to_string())
    }
}

/// A whole percentage from 0 to 1000.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percent(u16);

impl Percent {
    pub fn get(self) -> u16 {
        self.0
    }
}

impl ConfigValue for Percent {
    const KIND: Kind = Kind::Integer { min: 0, max: 1000 };
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let n = value.as_integer().ok_or_else(|| expected("an integer"))?;
        u16::try_from(n).map(Self).map_err(|e| e.to_string())
    }
}

/// How many sessions a profile runs at once, from 1 to 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxSessions(std::num::NonZeroU8);

impl MaxSessions {
    pub fn get(self) -> std::num::NonZeroUsize {
        self.0.into()
    }
}

impl ConfigValue for MaxSessions {
    const KIND: Kind = Kind::Integer { min: 1, max: 64 };
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let n = value.as_integer().ok_or_else(|| expected("an integer"))?;
        std::num::NonZeroU8::try_from(u8::try_from(n).map_err(|e| e.to_string())?)
            .map(Self)
            .map_err(|e| e.to_string())
    }
}
