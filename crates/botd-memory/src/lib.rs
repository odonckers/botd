//! A client of Priming and the memory protocol: asks a memory server for a
//! bot's priming before a turn, records the turn after it, and carries the
//! curation calls a person makes to see and fix what a bot remembers.
//!
//! It knows the protocol, not any one server. The caller resolves where
//! the server is into a [`Target`]. Every call opens its own connection
//! and has a deadline. A call the server does not offer, by its
//! capabilities or by answering `501`, is [`Error::Unsupported`]; a server
//! that cannot be reached or does not answer in time is
//! [`Error::Unavailable`].

#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod priming;
#[cfg(test)]
mod tests;
mod transport;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use botd_domain::{
    BotName, Memory, MemoryAnswer, MemoryCall, MemoryFile, MemoryId, MemoryRefusal,
    MemoryServerInfo, Mind, RefusedFile,
};
use hyper::{Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

pub use priming::{
    Budget, EventKind, Item, Layer, LeftOut, PrimeAnswer, PrimeEvent, PrimeRequest, Remember,
    Source, SourceMind, Standing,
};

use crate::transport::{Call, Route};

/// Where the memory server is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    /// A Unix socket, owner-only.
    Socket(PathBuf),
    /// An `http://` URL on a loopback host, with the file that holds each
    /// bot's bearer token.
    Http { url: String, tokens: PathBuf },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    /// The server does not offer the call. `call` names it as the
    /// capabilities list does.
    Unsupported { call: String },
    /// The server cannot be reached, did not answer in time, failed, or
    /// answered with something this build cannot read.
    Unavailable(String),
    /// The server refused the call. `message` is its sentence for a person.
    Refused {
        code: MemoryRefusal,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { call } => {
                write!(f, "the memory server does not offer `{call}`")
            }
            Self::Unavailable(why) => write!(f, "the memory server is unavailable: {why}"),
            Self::Refused { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// How long a call may take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Deadlines {
    /// Every call but export and import.
    pub call: Duration,
    /// Export and import, which carry a whole mind.
    pub bulk: Duration,
}

/// A memory server, as one target and the deadlines of its calls.
#[derive(Clone, Debug)]
pub struct Client {
    route: Route,
    deadlines: Deadlines,
}

impl Client {
    /// A client of the server at `target`. Refuses an `https://` URL,
    /// which this build cannot reach yet, and `http://` to any host but a
    /// loopback address.
    pub fn new(target: Target, deadlines: Deadlines) -> Result<Self, String> {
        let route = match target {
            Target::Socket(path) => Route::Socket(path),
            Target::Http { url, tokens } => Route::http(&url, tokens)?,
        };
        Ok(Self { route, deadlines })
    }

    /// What the server offers.
    pub async fn capabilities(&self) -> Result<MemoryServerInfo, Error> {
        let call = Call {
            method: Method::GET,
            path: "/v1/capabilities".to_owned(),
            body: None,
        };
        json(&self.send(None, call).await?)
    }

    /// The bot's priming for one turn.
    pub async fn prime(&self, bot: &BotName, request: &PrimeRequest) -> Result<PrimeAnswer, Error> {
        let call = Call {
            method: Method::POST,
            path: "/v1/prime".to_owned(),
            body: Some(body(request)),
        };
        json(&self.send(Some(bot), call).await?)
    }

    /// Stores a memory in the bot's mind and returns its id.
    pub async fn remember(&self, bot: &BotName, memory: &Remember) -> Result<MemoryId, Error> {
        #[derive(Deserialize)]
        struct Created {
            id: MemoryId,
        }
        let call = Call {
            method: Method::POST,
            path: "/v1/memories".to_owned(),
            body: Some(body(memory)),
        };
        let created: Created = json(&self.send(Some(bot), call).await?)?;
        Ok(created.id)
    }

    /// Makes one curation call on `mind` as the bot. A call the server's
    /// capabilities leave out is [`Error::Unsupported`] and never sent. A
    /// refusal is the answer [`MemoryAnswer::Refused`].
    pub async fn curate(
        &self,
        bot: &BotName,
        mind: Mind,
        call: MemoryCall,
    ) -> Result<MemoryAnswer, Error> {
        let offered = self.capabilities().await?;
        if let Some(name) = call.capability()
            && !offered.calls.iter().any(|c| c == name)
        {
            return Err(Error::Unsupported {
                call: name.to_owned(),
            });
        }
        let answer = match call {
            MemoryCall::Capabilities => Ok(MemoryAnswer::Capabilities(offered)),
            call => self.curation(bot, mind, call).await,
        };
        match answer {
            Err(Error::Refused { code, message }) => Ok(MemoryAnswer::Refused { code, message }),
            answer => answer,
        }
    }

    async fn curation(
        &self,
        bot: &BotName,
        mind: Mind,
        call: MemoryCall,
    ) -> Result<MemoryAnswer, Error> {
        #[derive(Deserialize)]
        struct Page {
            memories: Vec<Memory>,
            next: Option<String>,
        }
        #[derive(Deserialize)]
        struct Exported {
            files: Vec<MemoryFile>,
        }
        #[derive(Deserialize)]
        struct Imported {
            imported: u64,
            #[serde(default)]
            refused: Vec<RefusedFile>,
        }
        let mut query: Vec<(&str, String)> = Vec::new();
        if mind == Mind::Person {
            query.push(("mind", "person".to_owned()));
        }
        let memory = |id: MemoryId| format!("/v1/memories/{id}");
        let (method, path, body_) = match &call {
            MemoryCall::Capabilities => unreachable!("answered from the capabilities"),
            MemoryCall::List(q) => {
                query.extend(q.kinds.iter().map(|k| ("kind", k.clone())));
                if q.pinned {
                    query.push(("pinned", "true".to_owned()));
                }
                query.extend(q.text.clone().map(|t| ("q", t)));
                query.extend(q.limit.map(|l| ("limit", l.to_string())));
                query.extend(q.cursor.clone().map(|c| ("cursor", c)));
                (Method::GET, "/v1/memories".to_owned(), None)
            }
            MemoryCall::Read { id } => (Method::GET, memory(*id), None),
            MemoryCall::Edit { id, change } => (Method::PATCH, memory(*id), Some(body(change))),
            MemoryCall::Pin { id } => (Method::PUT, format!("{}/pin", memory(*id)), None),
            MemoryCall::Unpin { id } => (Method::DELETE, format!("{}/pin", memory(*id)), None),
            MemoryCall::Forget { id } => (Method::DELETE, memory(*id), None),
            MemoryCall::Export => (Method::GET, "/v1/export".to_owned(), None),
            MemoryCall::Import { files } => (
                Method::POST,
                "/v1/import".to_owned(),
                Some(body(&serde_json::json!({ "files": files }))),
            ),
        };
        let query: Vec<String> = query
            .iter()
            .map(|(k, v)| format!("{k}={}", transport::encode(v)))
            .collect();
        let path = if query.is_empty() {
            path
        } else {
            format!("{path}?{}", query.join("&"))
        };
        let reply = self
            .send(
                Some(bot),
                Call {
                    method,
                    path,
                    body: body_,
                },
            )
            .await?;
        Ok(match call {
            MemoryCall::Capabilities => unreachable!("answered from the capabilities"),
            MemoryCall::List(_) => {
                let page: Page = json(&reply)?;
                MemoryAnswer::Page {
                    memories: page.memories,
                    next: page.next,
                }
            }
            MemoryCall::Read { .. }
            | MemoryCall::Edit { .. }
            | MemoryCall::Pin { .. }
            | MemoryCall::Unpin { .. } => MemoryAnswer::Memory {
                memory: json(&reply)?,
            },
            MemoryCall::Forget { .. } => MemoryAnswer::Forgotten,
            MemoryCall::Export => MemoryAnswer::Exported {
                files: json::<Exported>(&reply)?.files,
            },
            MemoryCall::Import { .. } => {
                let done: Imported = json(&reply)?;
                MemoryAnswer::Imported {
                    imported: done.imported,
                    refused: done.refused,
                }
            }
        })
    }

    /// Sends one call within the deadline, and turns an error status into
    /// an [`Error`].
    async fn send(&self, agent: Option<&BotName>, call: Call) -> Result<Vec<u8>, Error> {
        #[derive(Deserialize)]
        struct Body {
            error: Refusal,
        }
        #[derive(Deserialize)]
        struct Refusal {
            code: MemoryRefusal,
            message: String,
        }
        let call_name = route_name(&call);
        let deadline = if call.path.starts_with("/v1/export") || call.path.starts_with("/v1/import")
        {
            self.deadlines.bulk
        } else {
            self.deadlines.call
        };
        let reply = tokio::time::timeout(deadline, transport::send(&self.route, agent, call))
            .await
            .map_err(|_| {
                Error::Unavailable(format!("no answer within {} s", deadline.as_secs_f32()))
            })??;
        if reply.status.is_success() {
            return Ok(reply.body.to_vec());
        }
        if reply.status == StatusCode::NOT_IMPLEMENTED {
            return Err(Error::Unsupported { call: call_name });
        }
        let refusal = serde_json::from_slice::<Body>(&reply.body).ok();
        match refusal {
            Some(Body { error }) if reply.status.is_client_error() => Err(Error::Refused {
                code: error.code,
                message: error.message,
            }),
            Some(Body { error }) => Err(Error::Unavailable(error.message)),
            None => Err(Error::Unavailable(format!(
                "it answered {} with no error body",
                reply.status
            ))),
        }
    }
}

/// The name of the route a call goes to, for an [`Error::Unsupported`].
fn route_name(call: &Call) -> String {
    format!(
        "{} {}",
        call.method,
        call.path.split('?').next().unwrap_or("")
    )
}

fn body(value: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("protocol bodies serialize")
}

fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body)
        .map_err(|e| Error::Unavailable(format!("its answer did not parse: {e}")))
}
