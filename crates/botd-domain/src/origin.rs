//! Who wrote an event or a step, how it came in, and whom it acts for.
//!
//! Every person and every bot has an `Address`, `name@daemon`. An
//! `Origin` names the author's address, how the fact came in (`Via`), and
//! the addresses the author acts for. Only the daemon makes one, from what it
//! authenticated: no command, frame or tool argument has a field for it, so
//! nothing a client or an agent sends can claim another author.
//!
//! The store keeps an origin beside each event and each step, as JSON in the
//! shape `Origin` serializes to.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::name::{self, tidy};

/// The most addresses an origin names as the author's chain. A longer chain
/// keeps its first address, the person or routine it starts with, and the
/// latest ones.
pub const MAX_CHAIN: usize = 16;

/// The name part of the address that stands for the daemon itself. No bot
/// and no person has it ([`crate::Identity::bot`]).
pub const DAEMON_ACCOUNT: &str = "botd";

/// The account name used when the account that runs botd has none that can be
/// an address.
const OWNER_FALLBACK: &str = "owner";

/// The device name of a front end on the server's own socket.
const LOCAL_DEVICE: &str = "local";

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
                name::check($what, name)?;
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
                name::check($what, &name)?;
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
    /// The name a text gives: lowercased, every character that cannot be in
    /// a name made `-`, and `-` trimmed from both ends. `localhost` when
    /// nothing is left. What `[server] name` and the host name both go
    /// through.
    pub fn tidied(text: &str) -> Self {
        Self(tidy(text).unwrap_or_else(|| "localhost".to_owned()))
    }

    /// The name a machine's host name gives: cut at its first `.`, then
    /// tidied.
    pub fn from_host(host: &str) -> Self {
        Self::tidied(host.split('.').next().unwrap_or_default())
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

    /// The name a text gives, tidied as a daemon's name is. `device` when
    /// nothing is left.
    pub fn tidied(text: &str) -> Self {
        Self(tidy(text).unwrap_or_else(|| "device".to_owned()))
    }

    /// Whether this is the name of a front end on the server's own socket,
    /// which no paired device may have.
    pub fn is_local(&self) -> bool {
        self.0 == LOCAL_DEVICE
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
        name::check("an address name", name)?;
        Ok(Self {
            name: name.to_owned(),
            daemon: daemon.clone(),
        })
    }

    /// The part before the `@`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The part after the `@`.
    pub const fn daemon_name(&self) -> &DaemonName {
        &self.daemon
    }

    /// Whether this is the daemon's own address, which only carries work for
    /// others and is never someone work is done for.
    pub fn is_daemon(&self) -> bool {
        self.name == DAEMON_ACCOUNT
    }

    /// The daemon itself, `botd@<daemon>`.
    pub(crate) fn daemon(daemon: &DaemonName) -> Self {
        Self {
            name: DAEMON_ACCOUNT.to_owned(),
            daemon: daemon.clone(),
        }
    }

    /// The person who runs a daemon, from the name of the account that runs
    /// it, tidied to a name. `owner` when nothing of the account name is left,
    /// and when it is `botd`.
    pub(crate) fn person(account: &str, daemon: &DaemonName) -> Self {
        let name = tidy(account)
            .filter(|name| name != DAEMON_ACCOUNT)
            .unwrap_or_else(|| OWNER_FALLBACK.to_owned());
        Self {
            name,
            daemon: daemon.clone(),
        }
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
    Harness,
    /// The daemon itself acted.
    Daemon,
    /// A way a newer daemon wrote that this one cannot name. Only read.
    #[serde(other)]
    Unknown,
}

/// Where a fact came from: who wrote it, how it came in, and whom the
/// author acts for.
///
/// Only the daemon makes one, from what it authenticated, through
/// `Identity`. The fields are private and the constructors keep them
/// consistent: the author is never in its own `on_behalf_of`, the daemon is
/// never in it, an address is in it once, and it is never longer than
/// `MAX_CHAIN`.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Origin {
    author: Address,
    via: Via,
    /// The people and bots the author acts for, a person first, in the
    /// order the work passed through them. Empty for a person typing and for
    /// the daemon's own housekeeping.
    #[serde(default)]
    on_behalf_of: Vec<Address>,
}

impl Origin {
    fn new(author: Address, via: Via, acting_for: &[Address]) -> Self {
        let mut chain: Vec<Address> = Vec::new();
        for address in acting_for {
            if address == &author {
                // The author closes a loop: what it acts for is what came
                // before it.
                break;
            }
            if !address.is_daemon() && !chain.contains(address) {
                chain.push(address.clone());
            }
        }
        // Room for the author, so what follows from this origin fits.
        let room = MAX_CHAIN - 1;
        if chain.len() > room {
            let keep_from = chain.len() - (room - 1);
            chain.drain(1..keep_from);
        }
        Self {
            author,
            via,
            on_behalf_of: chain,
        }
    }

    /// A person typing in a front end on `device`.
    pub(crate) fn on_device(person: Address, device: DeviceName) -> Self {
        Self::new(person, Via::Device { device }, &[])
    }

    /// A bot's call to the agent tool endpoint, for `acting_for`.
    pub(crate) fn tool(bot: Address, acting_for: &[Address]) -> Self {
        Self::new(bot, Via::Tool, acting_for)
    }

    /// What a thread's agent wrote or did, for `acting_for`.
    pub(crate) fn profile(author: Address, acting_for: &[Address]) -> Self {
        Self::new(author, Via::Harness, acting_for)
    }

    /// The daemon acting, for `acting_for`, which is empty for its own
    /// housekeeping.
    pub(crate) fn daemon(daemon: &DaemonName, acting_for: &[Address]) -> Self {
        Self::new(Address::daemon(daemon), Via::Daemon, acting_for)
    }

    pub const fn author(&self) -> &Address {
        &self.author
    }

    pub const fn via(&self) -> &Via {
        &self.via
    }

    /// The people and bots the author acts for.
    pub fn on_behalf_of(&self) -> &[Address] {
        &self.on_behalf_of
    }

    /// A submission carried by this daemon for actors on another daemon.
    /// This restricts local processing. It never establishes permission.
    pub fn carries_foreign_work(&self) -> bool {
        self.author().is_daemon()
            && self
                .on_behalf_of()
                .iter()
                .any(|actor| actor.daemon_name() != self.author().daemon_name())
    }

    /// Everyone work that follows from this origin acts for: whom this origin
    /// acts for, then its author, unless the author is the daemon, which only
    /// carries work for others. What a bot that answers this origin acts for.
    pub fn chain(&self) -> Vec<Address> {
        let mut chain = self.on_behalf_of.clone();
        if !self.author.is_daemon() {
            chain.push(self.author.clone());
        }
        chain
    }
}
