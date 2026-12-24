//! Serve the memory protocol and Priming from your own memory store.
//!
//! Implement [`Server`]: `prime` chooses the memories for each layer and
//! `remember` stores one. The package reads the `Memory-Agent` header,
//! checks every body against the protocol, keeps an agent to its own mind
//! and the person's, answers `GET /v1/capabilities`, renders and hashes the
//! layers, and writes errors the protocol's way. A curation call the server
//! leaves out of [`Server::CALLS`] answers `501`. botd-mem, the server that
//! ships with botd, is built on it. See `docs/specs/memory.md` and
//! `docs/specs/priming.md`.
//!
//! ```no_run
//! use botd_memory_server::body::RememberBody;
//! use botd_memory_server::memory::Mind;
//! use botd_memory_server::priming::{Layers, PrimeRequest};
//! use botd_memory_server::{ApiError, Server, ServerInfo, Socket, serve};
//! use uuid::Uuid;
//!
//! struct Forgetful;
//!
//! impl Server for Forgetful {
//!     fn prime(&self, _agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
//!         Ok(Layers::fit(request.budget, vec![], vec![], vec![]))
//!     }
//!
//!     fn remember(&self, _agent: &Mind, _body: RememberBody) -> Result<Uuid, ApiError> {
//!         Ok(Uuid::now_v7())
//!     }
//! }
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let info = ServerInfo {
//!     name: "forgetful",
//!     version: "0.1.0",
//!     policy_version: "forgetful.v1",
//! };
//! let socket = Socket::bind("/run/user/1000/forgetful.sock".as_ref())?;
//! serve(Forgetful, info, socket, std::future::pending()).await;
//! # Ok(())
//! # }
//! ```

mod access;
pub mod body;
pub mod curation;
mod error;
mod http;
pub mod memory;
pub mod priming;
mod socket;
pub mod times;

use std::future::Future;
use std::sync::Arc;

use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use uuid::Uuid;

pub use crate::curation::Call;
use crate::curation::{Exported, Imported, ListQuery, Page};
pub use crate::error::{ApiError, Code};
use crate::memory::{Memory, Mind};
use crate::priming::{Layers, PrimeRequest};
pub use crate::socket::{BindError, Socket};

/// The version of the memory protocol this package serves.
pub const PROTOCOL_VERSION: &str = "0.1";
/// The version of Priming its answers follow.
pub const PRIMING_VERSION: &str = "0.6-draft";

/// A memory server. `prime` and `remember` are required. Each curation call
/// answers `501` unless the server lists it in [`Server::CALLS`] and
/// implements it.
///
/// Every call runs on a blocking thread. `agent` is never the person on
/// `prime` and `remember`, and `mind` on a curation call is the agent's own
/// or the person's, as the request asked.
pub trait Server: Send + Sync + 'static {
    /// The curation calls this server offers. Capabilities list them, and
    /// any other answers `501` before it reaches the server.
    const CALLS: &'static [Call] = &[];

    /// The memories for each layer of a priming, fitted to the request's
    /// budget with [`Layers::fit`] or [`priming::fit`].
    fn prime(&self, agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError>;

    /// Stores a memory in the agent's mind, and answers its new id.
    fn remember(&self, agent: &Mind, body: body::RememberBody) -> Result<Uuid, ApiError>;

    fn list(&self, _mind: &Mind, _query: &ListQuery) -> Result<Page, ApiError> {
        Err(ApiError::unsupported(Call::List))
    }

    fn read(&self, _mind: &Mind, _id: Uuid) -> Result<Memory, ApiError> {
        Err(ApiError::unsupported(Call::Read))
    }

    fn edit(&self, _mind: &Mind, _id: Uuid, _body: body::EditBody) -> Result<Memory, ApiError> {
        Err(ApiError::unsupported(Call::Edit))
    }

    /// Pins the memory, or unpins it when `pinned` is false.
    fn pin(&self, _mind: &Mind, _id: Uuid, _pinned: bool) -> Result<Memory, ApiError> {
        Err(ApiError::unsupported(Call::Pin))
    }

    fn forget(&self, _mind: &Mind, _id: Uuid) -> Result<(), ApiError> {
        Err(ApiError::unsupported(Call::Forget))
    }

    fn export(&self, _mind: &Mind) -> Result<Exported, ApiError> {
        Err(ApiError::unsupported(Call::Export))
    }

    fn import(&self, _mind: &Mind, _body: body::ImportBody) -> Result<Imported, ApiError> {
        Err(ApiError::unsupported(Call::Import))
    }
}

/// What a server tells about itself.
#[derive(Debug, Clone, Copy)]
pub struct ServerInfo {
    /// Its name, in capabilities and in front of what it logs.
    pub name: &'static str,
    pub version: &'static str,
    /// The version of its read rule, in every priming's `policy_version`.
    pub policy_version: &'static str,
}

/// Serves the memory protocol on `socket` to peers with the server's
/// effective UID until `shutdown` completes, then closes clients and
/// releases the store before unlinking the socket.
pub async fn serve<S: Server>(
    server: S,
    info: ServerInfo,
    socket: Socket,
    shutdown: impl Future<Output = ()>,
) {
    let shared = Arc::new(http::Shared {
        policy: socket.policy.clone(),
        capabilities: http::capabilities::<S>(&info),
        server,
        info,
    });
    let mut clients = tokio::task::JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            _ = clients.join_next(), if !clients.is_empty() => {}
            accepted = socket.listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                if !socket::owner_peer(&stream, rustix::process::geteuid().as_raw()) {
                    continue;
                }
                let shared = Arc::clone(&shared);
                clients.spawn(async move {
                    let service = service_fn(move |request| http::handle(Arc::clone(&shared), request));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    }
    // A keep-alive client must not retain the previous store after restart.
    // Join cancelled tasks before advertising that the socket is available.
    clients.shutdown().await;
    drop(shared);
    drop(socket);
}
