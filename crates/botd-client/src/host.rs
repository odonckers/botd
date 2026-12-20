//! Picking a host from `[hosts]` in the configuration, and its routes.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use botd_config::value::Route as Configured;
use botd_config::{Config, Location, XdgPaths};

use crate::Route;
use crate::credentials::Credentials;
use crate::tcp::TcpRoute;

/// The host a front end connects to when it names none and no host sets
/// `default = true`: the server on this machine.
pub const LOCAL: &str = "local";

/// A host from `[hosts]`, ready to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    /// Its routes, in the order they are tried.
    pub routes: Vec<Route>,
    /// Whether a socket route that finds no server starts this machine's
    /// daemon. Only `local` does.
    pub autostart: bool,
}

/// Why no host could be picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// No host has that name in `[hosts]`.
    Unknown { name: String, known: Vec<String> },
    /// The host's only routes are TCP routes, and this client has not
    /// paired with it.
    NoUsableRoute { name: String },
    /// The credentials file could not be read.
    Credentials { message: String },
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { name, known } if known.is_empty() => {
                write!(f, "no host `{name}`: `[hosts]` in config.toml names none")
            }
            Self::Unknown { name, known } => write!(
                f,
                "no host `{name}` in `[hosts]`; known hosts: {}",
                known.join(", ")
            ),
            Self::NoUsableRoute { name } => write!(
                f,
                "host `{name}` has only TCP routes, and this client has not paired with it: run `botd pair` \
                 on the server, then `botd host add {name} <pairing URI>` here"
            ),
            Self::Credentials { message } => write!(f, "the paired hosts' credentials: {message}"),
        }
    }
}

impl std::error::Error for HostError {}

impl Host {
    /// The host called `name`, else the one with `default = true`, else
    /// [`LOCAL`]. `local` needs no entry: with none, it is this machine's
    /// socket, with auto-start on.
    pub fn pick(config: &Config, paths: &XdgPaths, name: Option<&str>) -> Result<Self, HostError> {
        let name = name.map_or_else(
            || {
                config
                    .hosts
                    .iter()
                    .find(|(_, host)| host.settings.default)
                    .map_or_else(|| LOCAL.to_owned(), |(name, _)| name.clone())
            },
            str::to_owned,
        );
        let socket = || paths.path(Location::Socket);
        let Some(entry) = config.hosts.get(&name) else {
            if name == LOCAL {
                return Ok(Self {
                    name,
                    routes: vec![Route::Socket(socket())],
                    autostart: true,
                });
            }
            return Err(HostError::Unknown {
                name,
                known: config.hosts.keys().cloned().collect(),
            });
        };
        // A TCP route needs the credential pairing left. A host this client
        // has not paired with has none, and its TCP routes are passed over.
        let credential = if entry
            .routes
            .iter()
            .any(|r| matches!(r, Configured::Tcp { .. }))
        {
            Credentials::new(paths.path(Location::ClientCredentials))
                .get(&name)
                .map_err(|message| HostError::Credentials { message })?
        } else {
            None
        };
        let routes: Vec<Route> = entry
            .routes
            .iter()
            .filter_map(|route| match route {
                Configured::Socket { path } => Some(Route::Socket(
                    path.as_ref().map_or_else(socket, PathBuf::from),
                )),
                Configured::Bridge { command } => {
                    Some(Route::Bridge(command.iter().map(OsString::from).collect()))
                }
                Configured::Tcp { address } => credential.as_ref().map(|c| {
                    Route::Tcp(TcpRoute {
                        address: address.as_str().to_owned(),
                        fingerprint: c.fingerprint,
                        token: c.token.clone(),
                    })
                }),
            })
            .collect();
        if routes.is_empty() {
            return Err(HostError::NoUsableRoute { name });
        }
        Ok(Self {
            // Auto-start starts this machine's own daemon, so only the
            // local host may ask for it.
            autostart: name == LOCAL && entry.settings.autostart,
            name,
            routes,
        })
    }
}
