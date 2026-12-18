//! botmemd, the memory server that ships with botd. It keeps each memory
//! as a Markdown file, fills Priming's layers from them, and serves the
//! memory protocol on an owner-only Unix socket with `botd-memory-server`.
//! See `docs/botmemd.md` and `docs/specs/memory.md`.

mod file;
mod index;
mod log;
pub mod priming;
mod store;
mod times;

use std::fmt;
use std::fs::{self, DirBuilder};
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use botd_config::{Location, XdgPaths};
use botd_memory_server::body::{EditBody, ImportBody, RememberBody};
use botd_memory_server::curation::{Exported, Imported, ListQuery, Page};
pub use botd_memory_server::memory;
use botd_memory_server::{ApiError, BindError, Call, Server, ServerInfo, Socket};
use uuid::Uuid;

use crate::memory::{Memory, Mind};
use crate::priming::{Layers, PrimeRequest};
use crate::store::Store;

/// How botmemd fills a priming: the `[botmemd]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Percent of weight each fresh citation adds to a match.
    pub citation_weight: u16,
    pub citation_half_life: Duration,
    pub recent_window: Duration,
    pub due_window: Duration,
    /// How many characters of the event the cued layer searches with.
    pub search_chars: usize,
}

impl From<&botd_config::schema::Botmemd> for Settings {
    fn from(table: &botd_config::schema::Botmemd) -> Self {
        Self {
            citation_weight: table.citation_weight.get(),
            citation_half_life: table.citation_half_life.get(),
            recent_window: table.recent_window.get(),
            due_window: table.due_window.get(),
            search_chars: usize::from(table.search_chars),
        }
    }
}

/// Where botmemd keeps everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// One folder per mind.
    pub minds: PathBuf,
    /// `primings.jsonl`.
    pub log: PathBuf,
    /// `index.db`, the search index.
    pub index: PathBuf,
    pub socket: PathBuf,
}

impl Layout {
    pub fn new(paths: &XdgPaths) -> Self {
        Self {
            minds: paths.path(Location::MemoryMinds),
            log: paths.path(Location::MemoryLog).join("primings.jsonl"),
            index: paths.path(Location::MemoryIndex).join("index.db"),
            socket: paths.path(Location::MemorySocket),
        }
    }
}

#[derive(Debug)]
pub enum StartError {
    /// Another botmemd answers on the socket.
    AlreadyRunning {
        socket: PathBuf,
    },
    Io {
        doing: String,
        error: io::Error,
    },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning { socket } => {
                write!(f, "another botmemd is serving on {}", socket.display())
            }
            Self::Io { doing, error } => write!(f, "{doing}: {error}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<BindError> for StartError {
    fn from(e: BindError) -> Self {
        match e {
            BindError::AlreadyRunning { socket } => Self::AlreadyRunning { socket },
            BindError::Io { doing, error } => Self::Io { doing, error },
        }
    }
}

fn failed(doing: impl fmt::Display) -> impl FnOnce(io::Error) -> StartError {
    move |error| StartError::Io {
        doing: doing.to_string(),
        error,
    }
}

/// A started botmemd: the index is open and the socket bound.
pub struct Daemon {
    socket: Socket,
    store: Store,
}

impl Daemon {
    /// Binds the socket, readable and writable by its owner only, and opens
    /// the index. A socket that takes no connection is a dead botmemd's
    /// and is replaced; one that takes a connection means botmemd is
    /// running, as `botd status` reads it, and is refused.
    /// Call it inside a Tokio runtime.
    pub fn start(layout: &Layout, settings: Settings) -> Result<Self, StartError> {
        let socket = Socket::bind(&layout.socket)?;
        for dir in [&layout.minds, &layout.minds.join("person")] {
            private_dir(dir).map_err(failed(format!("creating {}", dir.display())))?;
        }
        let store = Store::open(layout, settings)
            .map_err(failed(format!("opening {}", layout.index.display())))?;
        Ok(Self { socket, store })
    }

    pub fn socket(&self) -> &Path {
        self.socket.path()
    }

    /// Serves until `shutdown` completes, then removes the socket.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        let info = ServerInfo {
            name: "botmemd",
            version: env!("CARGO_PKG_VERSION"),
            policy_version: priming::POLICY_VERSION,
        };
        botd_memory_server::serve(Botmemd(Mutex::new(self.store)), info, self.socket, shutdown)
            .await;
    }
}

/// The store as a memory server: one call at a time.
struct Botmemd(Mutex<Store>);

impl Botmemd {
    fn store(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Server for Botmemd {
    const CALLS: &'static [Call] = &Call::ALL;

    fn prime(&self, agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        self.store().prime(agent, request)
    }

    fn remember(&self, agent: &Mind, body: RememberBody) -> Result<Uuid, ApiError> {
        self.store().remember(agent, body)
    }

    fn list(&self, mind: &Mind, query: &ListQuery) -> Result<Page, ApiError> {
        self.store().list(mind, query)
    }

    fn read(&self, mind: &Mind, id: Uuid) -> Result<Memory, ApiError> {
        self.store().read(mind, id)
    }

    fn edit(&self, mind: &Mind, id: Uuid, body: EditBody) -> Result<Memory, ApiError> {
        self.store().edit(mind, id, body)
    }

    fn pin(&self, mind: &Mind, id: Uuid, pinned: bool) -> Result<Memory, ApiError> {
        self.store().pin(mind, id, pinned)
    }

    fn forget(&self, mind: &Mind, id: Uuid) -> Result<(), ApiError> {
        self.store().forget(mind, id)
    }

    fn export(&self, mind: &Mind) -> Result<Exported, ApiError> {
        self.store().export(mind)
    }

    fn import(&self, mind: &Mind, body: ImportBody) -> Result<Imported, ApiError> {
        self.store().import(mind, body)
    }
}

/// Creates `dir` readable only by its owner, or narrows an existing one.
pub(crate) fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}
