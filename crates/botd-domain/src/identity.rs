//! Who this daemon is, and the only way an [`Origin`] is made.
//!
//! The daemon's name is the part after the `@` in every address it makes. The
//! person who runs it is the account that runs it. Every origin the daemon
//! writes comes from here, from what the daemon authenticated, so no command,
//! frame or tool argument can claim another author.

use crate::memory::BotName;
use crate::origin::{Address, DAEMON_ACCOUNT, DaemonName, DeviceName, Origin};

/// A daemon's name and the person who runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    daemon: DaemonName,
    owner: Address,
}

impl Identity {
    /// The daemon named `daemon`, run by the account `account`.
    pub fn new(daemon: DaemonName, account: &str) -> Self {
        let owner = Address::person(account, &daemon);
        Self { daemon, owner }
    }

    pub const fn daemon(&self) -> &DaemonName {
        &self.daemon
    }

    /// The person who runs the daemon.
    pub const fn owner(&self) -> &Address {
        &self.owner
    }

    /// The address of the bot named `name`. The daemon's own name and the
    /// owner's are never a bot's: an address is one name at one daemon, and a
    /// bot could otherwise write as either.
    pub fn bot(&self, name: &BotName) -> Result<Address, String> {
        let name = name.as_str();
        if name == DAEMON_ACCOUNT || name == self.owner.name() {
            return Err(format!(
                "`{name}` is the address of the daemon or the person who runs it, not a name a bot may have"
            ));
        }
        Address::new(name, &self.daemon)
    }

    /// Whom work that follows from a fact by `origin` acts for: the chain
    /// of that origin. A fact written before origins existed has none, and
    /// what follows from it acts for the person who runs the daemon.
    pub fn acting_for(&self, origin: Option<&Origin>) -> Vec<Address> {
        origin.map_or_else(|| vec![self.owner.clone()], Origin::chain)
    }

    /// The owner typing in a front end on the server's own socket, which is
    /// the only front end there is: the local socket's peer is the owner.
    pub fn local_origin(&self) -> Origin {
        Origin::on_device(self.owner.clone(), DeviceName::local())
    }

    /// The owner typing on `device`, a device paired over TCP. A device
    /// belongs to the person who runs the daemon, the one member there is.
    pub fn device_origin(&self, device: DeviceName) -> Origin {
        Origin::on_device(self.owner.clone(), device)
    }

    /// The daemon acting, for `acting_for`. Empty for its own housekeeping.
    pub fn daemon_origin(&self, acting_for: &[Address]) -> Origin {
        Origin::daemon(&self.daemon, acting_for)
    }

    /// A bot's call to the agent tool endpoint, for `acting_for`.
    pub fn tool_origin(&self, bot: Address, acting_for: &[Address]) -> Origin {
        Origin::tool(bot, acting_for)
    }

    /// What the agent of a bot's thread wrote or did, for `acting_for`.
    pub fn reply_origin(&self, bot: Address, acting_for: &[Address]) -> Origin {
        Origin::profile(bot, acting_for)
    }

    /// What the agent of a session with no bot wrote or did. It has no
    /// address of its own, so it writes as the daemon, by way of the
    /// harness, for `acting_for`.
    pub fn session_origin(&self, acting_for: &[Address]) -> Origin {
        Origin::profile(Address::daemon(&self.daemon), acting_for)
    }
}
