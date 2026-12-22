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

pub mod check;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod observe;
mod priming;
mod socket_credentials;
#[cfg(test)]
mod tests;
mod tokens;
mod transport;

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    BotName, MemoryAnswer, MemoryCall, MemoryExport, MemoryId, MemoryRefusal, MemoryServerInfo,
    Mind, Origin,
};
use hyper::{Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::OnceCell;

pub use observe::{CallKind, Observation, Observer};
pub use priming::{
    Budget, EventKind, Item, Layer, LeftOut, PrimeAnswer, PrimeEvent, PrimeRequest, Remember,
    Source, SourceMind, Standing,
};
pub use tokens::Tokens;

use crate::observe::{Watch, answer_value, call_value, value};
use crate::transport::{Call, Caller, Route};

/// Where the memory server is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    /// An owner-only Unix socket. When `BOTD_MEM_SOCKET_CREDENTIALS`
    /// is set, each agent call requires a token bound to this exact path
    /// and a server with the same kernel user ID.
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

impl Error {
    fn denied(code: MemoryRefusal) -> Self {
        Self::Refused {
            code,
            message: "scoped memory access denied".to_owned(),
        }
    }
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

/// A memory server, as one target and the deadlines of its calls. Its
/// clones share the server's capabilities, read once.
#[derive(Clone, Debug)]
pub struct Client {
    route: Route,
    deadlines: Deadlines,
    capabilities: Arc<OnceCell<MemoryServerInfo>>,
    observer: Option<Arc<dyn Observer>>,
    acting: Option<Origin>,
}

impl Client {
    /// A client of the server at `target`. Refuses an `https://` URL,
    /// which this build cannot reach yet, and `http://` to any host but a
    /// loopback address.
    pub fn new(target: Target, deadlines: Deadlines) -> Result<Self, String> {
        let route = match target {
            Target::Socket(path) => Route::Socket(path),
            Target::Http { url, tokens } => Route::http(&url, Tokens::new(tokens))?,
        };
        Ok(Self {
            route,
            deadlines,
            capabilities: Arc::default(),
            observer: None,
            acting: None,
        })
    }

    /// Whether this target requires per-agent Unix credentials. The engine
    /// addresses such a mind by stable bot ID instead of display name.
    pub fn scoped_socket(&self) -> bool {
        matches!(self.route, Route::Socket(_)) && socket_credentials::configured()
    }

    /// The same client reporting every prime, remember and curation call to
    /// `observer`, in place of any observer it had.
    #[must_use]
    pub fn observed(mut self, observer: Arc<dyn Observer>) -> Self {
        self.observer = Some(observer);
        self
    }

    /// The same client, whose calls its observer reports as made for `by`.
    /// The server is never told.
    #[must_use]
    pub fn acting(&self, by: Origin) -> Self {
        Self {
            acting: Some(by),
            ..self.clone()
        }
    }

    /// What the server offers, asked of it the first time and kept. A
    /// call it stops offering later answers `501`, which is
    /// [`Error::Unsupported`] all the same.
    pub async fn capabilities(&self) -> Result<MemoryServerInfo, Error> {
        let call = Call::new(Method::GET, "/v1/capabilities".to_owned());
        self.capabilities
            .get_or_try_init(|| async { json(&self.send(None, call).await?) })
            .await
            .cloned()
    }

    /// The bot's priming for one turn.
    pub async fn prime(&self, bot: &BotName, request: &PrimeRequest) -> Result<PrimeAnswer, Error> {
        let call = Call::new(Method::POST, "/v1/prime".to_owned()).body(request);
        let answer = async { json(&self.send(Some(bot), call).await?) };
        self.report(CallKind::Prime, bot, value(request), answer, value)
            .await
    }

    /// Stores a memory in the bot's mind and returns its id.
    pub async fn remember(&self, bot: &BotName, memory: &Remember) -> Result<MemoryId, Error> {
        #[derive(Deserialize)]
        struct Created {
            id: MemoryId,
        }
        let call = Call::new(Method::POST, "/v1/memories".to_owned()).body(memory);
        let created = async {
            let created: Created = json(&self.send(Some(bot), call).await?)?;
            Ok(created.id)
        };
        self.report(
            CallKind::Remember,
            bot,
            value(memory),
            created,
            |id| serde_json::json!({ "id": id }),
        )
        .await
    }

    /// Makes one curation call on `mind` as the bot. A call the server's
    /// capabilities do not list is [`Error::Unsupported`] without being
    /// sent.
    pub async fn curate(
        &self,
        bot: &BotName,
        mind: Mind,
        call: MemoryCall,
    ) -> Result<MemoryAnswer, Error> {
        let input = call_value(&call);
        let answer = self.curate_unwatched(bot, mind, call);
        self.report(CallKind::Curate, bot, input, answer, answer_value)
            .await
    }

    async fn curate_unwatched(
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
        match self.curation(bot, mind, call, offered).await {
            Err(Error::Refused { code, message }) => Ok(MemoryAnswer::Refused { code, message }),
            answer => answer,
        }
    }

    /// Runs `call` and reports it to the observer, if there is one, as
    /// `kind` for `bot`: `input` as it started, and how it ended as
    /// `describe` shows it. A call dropped before it answers is reported as
    /// cancelled.
    async fn report<T>(
        &self,
        kind: CallKind,
        bot: &BotName,
        input: serde_json::Value,
        call: impl Future<Output = Result<T, Error>>,
        describe: impl FnOnce(&T) -> serde_json::Value,
    ) -> Result<T, Error> {
        let watch = self
            .observer
            .as_ref()
            .map(|observer| Watch::begin(observer, kind, bot, self.acting.as_ref(), input));
        let answer = call.await;
        if let Some(watch) = watch {
            watch.finish(match &answer {
                Ok(answer) => Ok(describe(answer)),
                Err(error) => Err(error.to_string()),
            });
        }
        answer
    }

    async fn curation(
        &self,
        bot: &BotName,
        mind: Mind,
        call: MemoryCall,
        offered: MemoryServerInfo,
    ) -> Result<MemoryAnswer, Error> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if mind == Mind::Person {
            query.push(("mind", "person".to_owned()));
        }
        let memory = |id: MemoryId| format!("/v1/memories/{id}");
        let pin = |id: MemoryId| format!("/v1/memories/{id}/pin");
        let send = |call: Call, query: &[(&str, String)]| self.send(Some(bot), call.query(query));
        Ok(match call {
            MemoryCall::Capabilities => MemoryAnswer::Capabilities(offered),
            MemoryCall::List(q) => {
                query.extend(q.kinds.into_iter().map(|k| ("kind", k)));
                if q.pinned {
                    query.push(("pinned", "true".to_owned()));
                }
                query.extend(q.text.map(|t| ("q", t)));
                query.extend(q.limit.map(|l| ("limit", l.to_string())));
                query.extend(q.cursor.map(|c| ("cursor", c)));
                let call = Call::new(Method::GET, "/v1/memories".to_owned());
                MemoryAnswer::Page(json(&send(call, &query).await?)?)
            }
            MemoryCall::Read { id } => {
                let call = Call::new(Method::GET, memory(id));
                let memory = json(&send(call, &query).await?)?;
                MemoryAnswer::Memory { memory }
            }
            MemoryCall::Edit { id, change } => {
                let call = Call::new(Method::PATCH, memory(id)).body(&change);
                let memory = json(&send(call, &query).await?)?;
                MemoryAnswer::Memory { memory }
            }
            MemoryCall::Pin { id } => {
                let memory = json(&send(Call::new(Method::PUT, pin(id)), &query).await?)?;
                MemoryAnswer::Memory { memory }
            }
            MemoryCall::Unpin { id } => {
                let memory = json(&send(Call::new(Method::DELETE, pin(id)), &query).await?)?;
                MemoryAnswer::Memory { memory }
            }
            MemoryCall::Forget { id } => {
                send(Call::new(Method::DELETE, memory(id)), &query).await?;
                MemoryAnswer::Forgotten
            }
            MemoryCall::Export => {
                let call = Call::new(Method::GET, "/v1/export".to_owned()).bulk();
                MemoryAnswer::Exported(json(&send(call, &query).await?)?)
            }
            MemoryCall::Import { files } => {
                let call = Call::new(Method::POST, "/v1/import".to_owned())
                    .body(&MemoryExport { files })
                    .bulk();
                MemoryAnswer::Imported(json(&send(call, &query).await?)?)
            }
        })
    }

    /// Sends one call within its deadline, and turns an error status into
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
        let deadline = if call.bulk {
            self.deadlines.bulk
        } else {
            self.deadlines.call
        };
        let reply = tokio::time::timeout(
            deadline,
            transport::send(
                &self.route,
                agent.map_or(Caller::Nobody, Caller::Agent),
                call,
            ),
        )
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
            Some(Body { error })
                if self.scoped_socket()
                    && matches!(
                        error.code,
                        MemoryRefusal::Unauthorized | MemoryRefusal::Forbidden
                    ) =>
            {
                Err(Error::denied(error.code))
            }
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

fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body)
        .map_err(|e| Error::Unavailable(format!("its answer did not parse: {e}")))
}
