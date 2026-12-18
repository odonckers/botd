//! The values of a bot's `[access]` table that name other bots.

use super::{Name, Scalar, StrRule};

/// A set of bots that `talk_to` and `delegate_to` name, worked out from the
/// bot files at each request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// The bot this one reports to.
    Manager,
    /// The bots that report to this one.
    Reports,
    /// Every bot below this one.
    Team,
    /// The bots with the same manager.
    Peers,
    /// Every bot.
    All,
}

impl Group {
    pub const EVERY: [Self; 5] = [
        Self::Manager,
        Self::Reports,
        Self::Team,
        Self::Peers,
        Self::All,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manager => "manager",
            Self::Reports => "reports",
            Self::Team => "team",
            Self::Peers => "peers",
            Self::All => "all",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::EVERY.into_iter().find(|g| g.as_str() == name)
    }

    /// Whether no bot may be called `name`: it is a group, or a word the `configure` key reads: `self`, the bot itself,
    /// `settings`, the settings files, and `routines` and `scripts`, which it
    /// will read when botd has them.
    pub fn reserves(name: &str) -> bool {
        [SELF, SETTINGS, "routines", "scripts"].contains(&name) || Self::parse(name).is_some()
    }
}

const SELF: &str = "self";
const SETTINGS: &str = "settings";

/// One entry of `talk_to` or `delegate_to`: a group of bots, or one bot by
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Group(Group),
    Bot(Name),
}

impl Target {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Group(group) => group.as_str(),
            Self::Bot(name) => name.as_str(),
        }
    }
}

impl Scalar for Target {
    const RULE: StrRule = StrRule::Name;
    fn parse_str(s: &str) -> Result<Self, String> {
        if let Some(group) = Group::parse(s) {
            return Ok(Self::Group(group));
        }
        if s == SELF {
            return Err(
                "`self` is the bot itself, which `talk_to` and `delegate_to` never include"
                    .to_owned(),
            );
        }
        Name::new(s).map(Self::Bot)
    }
}

/// Whom a bot reports to: you, or another bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportsTo {
    Person,
    Bot(Name),
}

impl ReportsTo {
    /// The name of the bot above, or `None` when the bot reports to you.
    pub const fn bot(&self) -> Option<&Name> {
        match self {
            Self::Person => None,
            Self::Bot(name) => Some(name),
        }
    }

    /// As the file writes it: the bot's name, or empty for you.
    pub fn as_str(&self) -> &str {
        self.bot().map_or("", Name::as_str)
    }
}

impl Scalar for ReportsTo {
    const RULE: StrRule = StrRule::NameOrEmpty;
    fn parse_str(s: &str) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(Self::Person);
        }
        Name::new(s).map(Self::Bot)
    }
}

/// One entry of `configure`: what a bot may change through `bot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigureTarget {
    /// The bot's own file and soul.
    Own,
    /// `config.toml` and the profile files.
    Settings,
    /// The files of a group of bots, worked out from the bot files at each
    /// request.
    Group(Group),
    /// The files of one bot.
    Bot(Name),
}

impl ConfigureTarget {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Own => SELF,
            Self::Settings => SETTINGS,
            Self::Group(group) => group.as_str(),
            Self::Bot(name) => name.as_str(),
        }
    }
}

impl Scalar for ConfigureTarget {
    const RULE: StrRule = StrRule::Name;
    fn parse_str(s: &str) -> Result<Self, String> {
        match s {
            SELF => Ok(Self::Own),
            SETTINGS => Ok(Self::Settings),
            "routines" | "scripts" => Err(format!(
                "`{s}` is not available yet: botd has no {s} to change"
            )),
            _ => match Group::parse(s) {
                Some(group) => Ok(Self::Group(group)),
                None => Name::new(s).map(Self::Bot),
            },
        }
    }
}
