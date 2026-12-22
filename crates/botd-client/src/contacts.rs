//! Contacts are a projection of the authenticated directory. They never contain
//! device credentials or choose an endpoint from an advertised name.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use botd_domain::{Address, BotId, DaemonName, ThreadId};
use botd_protocol::{
    ContactEntry, ErrorCode, RequestBody, ResponseBody, Role, pairing::Fingerprint,
};

use crate::{Client, Route, Status, Subscription, ThreadMirror};

/// The durable key for a bot on one paired daemon. Both parts must match.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContactKey {
    pub fingerprint: Fingerprint,
    pub bot: BotId,
}

/// Display the address. Save the key when the user chooses the contact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contact {
    pub key: ContactKey,
    pub address: Address,
    pub avatar: Option<botd_protocol::ContactAvatar>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactError {
    Unsupported,
    Unbound,
    WrongDaemon,
    Forbidden,
    Unavailable,
    InvalidInventory,
}

impl fmt::Display for ContactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "this daemon does not support the contact directory",
            Self::Unbound => "contacts require paired TCP routes with one certificate pin",
            Self::WrongDaemon => "the contact belongs to a different paired daemon",
            Self::Forbidden => "this connection cannot perform that contact operation",
            Self::Unavailable => "no live inventory or matching contact target is available",
            Self::InvalidInventory => "the daemon returned invalid or ambiguous contacts",
        })
    }
}

impl std::error::Error for ContactError {}

/// Reconnection may use any configured route. A bridge or socket cannot
/// attest to the TLS identity of another route in the same list.
pub(super) fn binding(routes: &[Route]) -> Option<Fingerprint> {
    let Route::Tcp(first) = routes.first()? else {
        return None;
    };
    let pin = first.fingerprint;
    routes
        .iter()
        .all(|r| matches!(r, Route::Tcp(t) if t.fingerprint == pin))
        .then_some(pin)
}

impl Client {
    /// Whether every route uses the operator's management socket.
    /// An inventory from this shell is for administration only.
    pub fn management_shell(&self) -> bool {
        self.local_routes_only && self.role() == Role::Operator
    }

    /// Refresh the public directory. Never substitute a shell for an older daemon.
    pub async fn contacts(&self) -> Result<Vec<Contact>, ContactError> {
        Ok(self
            .lookup(None, false)
            .await?
            .into_iter()
            .map(|(contact, _)| contact)
            .collect())
    }

    /// Resolve a user-supplied exact address. Does not pair or persist anything.
    pub async fn add_contact(&self, address: Address) -> Result<Contact, ContactError> {
        self.lookup(Some(&address), false)
            .await?
            .pop()
            .map(|(c, _)| c)
            .ok_or(ContactError::Unavailable)
    }

    /// Open an existing conversation on the selected client, including as an observer.
    pub async fn subscribe_contact(
        &self,
        contact: &Contact,
    ) -> Result<Subscription<ThreadMirror>, ContactError> {
        Ok(self.subscribe_thread(self.resolve_contact(contact, false).await?))
    }

    /// Recheck the saved identity immediately before sending on this client.
    pub async fn contact_thread(&self, contact: &Contact) -> Result<ThreadId, ContactError> {
        self.resolve_contact(contact, true).await
    }

    async fn resolve_contact(
        &self,
        contact: &Contact,
        sending: bool,
    ) -> Result<ThreadId, ContactError> {
        if self.role() == Role::Guest {
            return Err(ContactError::Forbidden);
        }
        if self.contact_pin.ok_or(ContactError::Unbound)? != contact.key.fingerprint {
            return Err(ContactError::WrongDaemon);
        }
        self.lookup(Some(&contact.address), sending)
            .await?
            .pop()
            .filter(|(found, _)| found.key == contact.key && found.address == contact.address)
            .and_then(|(_, thread)| thread)
            .ok_or(ContactError::Unavailable)
    }

    async fn lookup(
        &self,
        address: Option<&Address>,
        sending: bool,
    ) -> Result<Vec<(Contact, Option<ThreadId>)>, ContactError> {
        let pin = self.contact_pin.ok_or(ContactError::Unbound)?;
        let (server, entries) = self.directory(address, sending).await?;
        inventory(pin, &server, address, &entries)
    }

    /// Request transient rows without asserting a durable TLS binding.
    /// Use only on the current connection and discard on disconnect.
    pub async fn session_contacts(
        &self,
        exact: Option<&Address>,
    ) -> Result<Vec<ContactEntry>, ContactError> {
        let (server, entries) = self.directory(exact, false).await?;
        validate(&server, exact, &entries)?;
        Ok(entries)
    }

    async fn directory(
        &self,
        address: Option<&Address>,
        sending: bool,
    ) -> Result<(String, Vec<ContactEntry>), ContactError> {
        let mut connection = self.status();
        let status = connection.borrow_and_update().clone();
        let Status::Connected { server, role, .. } = &status else {
            return Err(ContactError::Unavailable);
        };
        if !matches!(role, Role::Operator | Role::Observer | Role::Guest)
            || (sending && *role != Role::Operator)
        {
            return Err(ContactError::Forbidden);
        }
        if address.is_some_and(|a| a.daemon_name().as_str() != server) {
            return Err(ContactError::WrongDaemon);
        }
        let body = match address {
            Some(address) => RequestBody::ResolveContact {
                address: address.clone(),
            },
            None => RequestBody::ListContacts,
        };
        let answer = tokio::time::timeout(
            Duration::from_secs(10),
            self.request_on(body, connection.clone()),
        )
        .await
        .map_err(|_| ContactError::Unavailable)?
        .map_err(|err| contact_error(&err))?;
        if connection.has_changed().unwrap_or(true) {
            return Err(ContactError::Unavailable);
        }
        let ResponseBody::Contacts { entries } = answer else {
            return Err(ContactError::InvalidInventory);
        };
        if *role == Role::Guest && entries.iter().any(|entry| entry.standing_thread.is_some()) {
            return Err(ContactError::InvalidInventory);
        }
        Ok((server.clone(), entries))
    }
}

fn contact_error(error: &crate::CommandError) -> ContactError {
    match error {
        crate::CommandError::Server {
            code: ErrorCode::UnknownMethod,
            ..
        } => ContactError::Unsupported,
        crate::CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        } => ContactError::Forbidden,
        _ => ContactError::Unavailable,
    }
}

fn inventory(
    pin: Fingerprint,
    server: &str,
    exact: Option<&Address>,
    entries: &[ContactEntry],
) -> Result<Vec<(Contact, Option<ThreadId>)>, ContactError> {
    let addresses = validate(server, exact, entries)?;
    Ok(entries
        .iter()
        .zip(addresses)
        .map(|(b, address)| {
            (
                Contact {
                    key: ContactKey {
                        fingerprint: pin,
                        bot: b.id,
                    },
                    address,
                    avatar: b.avatar,
                },
                b.standing_thread,
            )
        })
        .collect())
}

fn validate(
    server: &str,
    exact: Option<&Address>,
    entries: &[ContactEntry],
) -> Result<Vec<Address>, ContactError> {
    let daemon = DaemonName::new(server).map_err(|_| ContactError::InvalidInventory)?;
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    entries
        .iter()
        .map(|b| {
            let address = Address::new(b.name.as_str(), &daemon)
                .map_err(|_| ContactError::InvalidInventory)?;
            if address.is_daemon()
                || exact.is_some_and(|a| a != &address)
                || !ids.insert(b.id)
                || !names.insert(b.name.as_str())
            {
                return Err(ContactError::InvalidInventory);
            }
            Ok(address)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TcpRoute;
    use botd_protocol::DeviceToken;

    #[test]
    fn every_reconnect_route_must_share_the_same_pin() {
        let tcp = |byte| {
            Route::Tcp(TcpRoute {
                address: "example.invalid:7443".into(),
                fingerprint: Fingerprint([byte; 32]),
                token: DeviceToken("fixture".into()),
            })
        };
        assert_eq!(binding(&[tcp(1), tcp(1)]), Some(Fingerprint([1; 32])));
        assert_eq!(binding(&[tcp(1), tcp(2)]), None);
        assert_eq!(binding(&[tcp(1), Route::Bridge(vec![])]), None);
        assert_eq!(binding(&[Route::Socket("local".into()), tcp(1)]), None);
        assert_eq!(binding(&[]), None);
    }

    #[test]
    fn identical_addresses_and_bot_ids_on_different_daemons_are_distinct() {
        let chief = ContactEntry {
            avatar: None,
            id: BotId::from_u128(7),
            name: botd_domain::BotName::new("chief").unwrap(),
            standing_thread: None,
        };
        let mut rows = vec![chief.clone()];
        let read =
            |byte, rows: &[ContactEntry]| inventory(Fingerprint([byte; 32]), "nas", None, rows);
        let first = read(1, &rows).unwrap();
        let second = read(2, &rows).unwrap();
        assert_eq!(first[0].0.address, second[0].0.address);
        assert_ne!(first[0].0.key, second[0].0.key);
        let other = "other@nas".parse().unwrap();
        assert_eq!(
            inventory(Fingerprint([1; 32]), "nas", Some(&other), &rows),
            Err(ContactError::InvalidInventory)
        );
        rows.push(chief);
        assert_eq!(read(1, &rows), Err(ContactError::InvalidInventory));
        rows[1].id = BotId::from_u128(8);
        assert_eq!(read(1, &rows), Err(ContactError::InvalidInventory));
    }
}
