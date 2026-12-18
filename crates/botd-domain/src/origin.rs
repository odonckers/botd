//! Who wrote an event or a step, how it came in, and whom it acts for.
//!
//! Every person and every bot has an [`Address`], `name@daemon`. An
//! [`Origin`] names the author's address, how the fact came in ([`Via`]), and
//! the addresses the author acts for. Only the daemon makes one, from what it
//! authenticated: no command, frame or tool argument has a field for it, so
//! nothing a client or an agent sends can claim another author.
//!
//! The store keeps an origin beside each event and each step, as JSON in the
//! shape [`Origin`] serializes to.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The longest a daemon's name, a device's name, or the name part of an
/// address may be.
const NAME_MAX: usize = 64;

/// The most addresses an origin names as the author's chain. A longer chain
/// keeps its first address, the person or routine it starts with, and the
/// latest ones.
pub const MAX_CHAIN: usize = 16;

/// The name part of the address that stands for the daemon itself. A bot
/// cannot have it.
pub const DAEMON_ACCOUNT: &str = "botd";

/// The account name used when the account that runs botd has none that can be
/// an address.
const OWNER_FALLBACK: &str = "owner";

/// The device name of a front end on the server's own socket.
const LOCAL_DEVICE: &str = "local";

/// A name of 1 to 64 lowercase letters, digits and `-`.
fn check_name(what: &str, name: &str) -> Result<(), String> {
    let shaped = (1..=NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if shaped {
        Ok(())
    } else {
        Err(format!(
            "`{name}` is not {what}: 1 to {NAME_MAX} lowercase letters, digits and `-`"
        ))
    }
}

/// Lowercases `text`, makes every character that cannot be in a name `-`,
/// and trims `-` from both ends, at most 64 characters. `None` when nothing
/// is left.
fn tidy(text: &str) -> Option<String> {
    let mut name: String = text
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect();
    name.truncate(NAME_MAX);
    let name = name.trim_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}

macro_rules! name_type {
    ($(#[$meta:meta])* $name:ident, $what:literal) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[cfg_attr(feature = "schema", schemars(extend("pattern" = "^[a-z0-9-]{1,64}$")))]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(name: &str) -> Result<Self, String> {
                check_name($what, name)?;
                Ok(Self(name.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                Self::new(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;
            fn try_from(name: String) -> Result<Self, String> {
                check_name($what, &name)?;
                Ok(Self(name))
            }
        }

        impl From<$name> for String {
            fn from(name: $name) -> Self {
                name.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

name_type! {
    /// A daemon's name, the part of an address after the `@`.
    DaemonName, "a daemon name"
}

impl DaemonName {
    /// The name a machine's host name gives: lowercased, cut at its first `.`,
    /// and with every character that cannot be in a name made `-`.
    /// `localhost` when nothing is left.
    pub fn from_host(host: &str) -> Self {
        let first = host.split('.').next().unwrap_or_default();
        Self(tidy(first).unwrap_or_else(|| "localhost".to_owned()))
    }
}

name_type! {
    /// Where a front end runs, as an origin names it.
    DeviceName, "a device name"
}

impl DeviceName {
    /// A front end on the server's own socket.
    pub fn local() -> Self {
        Self(LOCAL_DEVICE.to_owned())
    }
}

/// The name of a person or a bot at a daemon, `name@daemon`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(extend("pattern" = "^[a-z0-9-]{1,64}@[a-z0-9-]{1,64}$"))
)]
#[serde(try_from = "String", into = "String")]
pub struct Address {
    name: String,
    daemon: DaemonName,
}

impl Address {
    pub fn new(name: &str, daemon: &DaemonName) -> Result<Self, String> {
        check_name("an address name", name)?;
        Ok(Self {
            name: name.to_owned(),
            daemon: daemon.clone(),
        })
    }

    /// The address of a bot, from its name. `botd` is the daemon's own and
    /// is never a bot's.
    pub fn bot(name: &str, daemon: &DaemonName) -> Result<Self, String> {
        Self::check_bot_name(name)?;
        Self::new(name, daemon)
    }

    /// Whether `name` may be a bot's: it may not be the daemon's own, so a
    /// bot can never write as the daemon.
    pub fn check_bot_name(name: &str) -> Result<(), String> {
        if name == DAEMON_ACCOUNT {
            return Err(format!(
                "`{DAEMON_ACCOUNT}` is the daemon's own address, not a name a bot may have"
            ));
        }
        Ok(())
    }

    /// The daemon itself, `botd@<daemon>`.
    pub fn daemon(daemon: &DaemonName) -> Self {
        Self {
            name: DAEMON_ACCOUNT.to_owned(),
            daemon: daemon.clone(),
        }
    }

    /// The person who runs a daemon, from the name of the account that runs
    /// it, tidied to a name. `owner` when nothing of the account name is left,
    /// and when it is `botd`.
    pub fn person(account: &str, daemon: &DaemonName) -> Self {
        let name = tidy(account)
            .filter(|name| name != DAEMON_ACCOUNT)
            .unwrap_or_else(|| OWNER_FALLBACK.to_owned());
        Self {
            name,
            daemon: daemon.clone(),
        }
    }

    /// The part before the `@`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The part after the `@`.
    pub const fn daemon_name(&self) -> &DaemonName {
        &self.daemon
    }
}

impl FromStr for Address {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (name, daemon) = s
            .split_once('@')
            .ok_or_else(|| format!("`{s}` is not an address: write it as `name@daemon`"))?;
        Self::new(name, &DaemonName::new(daemon)?)
    }
}

impl TryFrom<String> for Address {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Address> for String {
    fn from(address: Address) -> Self {
        address.to_string()
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.daemon)
    }
}

/// How a fact came in.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Via {
    /// Typed in a front end, on a device.
    Device { device: DeviceName },
    /// An agent's call to the agent tool endpoint.
    Tool,
    /// What a thread's agent wrote or did in its own turn.
    Provider,
    /// The daemon itself acted.
    Daemon,
    /// A way a newer daemon wrote that this one cannot name. Only read.
    #[serde(other)]
    Unknown,
}

/// Where a fact came from. See the [module](self) for who fills it in.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Origin {
    pub author: Address,
    pub via: Via,
    /// The people and bots the author acts for, a person first, in the
    /// order the work passed through them. Empty for a person typing and for
    /// the daemon's own housekeeping.
    #[serde(default)]
    pub on_behalf_of: Vec<Address>,
}

impl Origin {
    /// A person typing in a front end on `device`.
    pub fn on_device(person: Address, device: DeviceName) -> Self {
        Self {
            author: person,
            via: Via::Device { device },
            on_behalf_of: Vec::new(),
        }
    }

    /// A bot's call to the agent tool endpoint, for `acting_for`.
    pub fn tool(bot: Address, acting_for: Vec<Address>) -> Self {
        Self {
            author: bot,
            via: Via::Tool,
            on_behalf_of: acting_for,
        }
    }

    /// What a thread's agent wrote or did, for `acting_for`.
    pub fn provider(author: Address, acting_for: Vec<Address>) -> Self {
        Self {
            author,
            via: Via::Provider,
            on_behalf_of: acting_for,
        }
    }

    /// The daemon acting, for `acting_for`, which is empty for its own
    /// housekeeping.
    pub fn daemon(daemon: &DaemonName, acting_for: Vec<Address>) -> Self {
        Self {
            author: Address::daemon(daemon),
            via: Via::Daemon,
            on_behalf_of: acting_for,
        }
    }

    /// Everyone work that starts here acts for: whom this origin acts for,
    /// then its author, unless the author is the daemon (whatever way it writes,
    /// as the agent of a session with no bot does), which only carries work
    /// for others and is never one it is done for. An address is in a chain
    /// once: an author already in it closes a loop, and the chain goes back
    /// to where that address stood. What a bot that answers this origin acts
    /// for.
    pub fn chain(&self) -> Vec<Address> {
        let mut chain = self.on_behalf_of.clone();
        if self.author.name() != DAEMON_ACCOUNT {
            match chain.iter().position(|a| a == &self.author) {
                Some(seen) => chain.truncate(seen + 1),
                None => chain.push(self.author.clone()),
            }
        }
        if chain.len() > MAX_CHAIN {
            let keep_from = chain.len() - (MAX_CHAIN - 1);
            chain.drain(1..keep_from);
        }
        chain
    }

    /// Whether the author may be taken to have asked for what followed, as a
    /// person typing or a bot's call does, and the daemon's own work and a
    /// provider's output do not.
    pub const fn is_request(&self) -> bool {
        matches!(self.via, Via::Device { .. } | Via::Tool)
    }
}
