//! botmemd, the memory server that ships with botd. It keeps each memory
//! as a Markdown file, fills Priming's layers from them, and serves the
//! memory protocol on an owner-only Unix socket. See `docs/memory/`.

mod error;
pub mod file;
mod http;
mod index;
mod log;
pub mod memory;
pub mod priming;
mod store;
mod times;

use std::fmt;
use std::fs::{self, DirBuilder};
use std::future::Future;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_config::{Location, XdgPaths};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::UnixListener;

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

const DAY: u64 = 24 * 60 * 60;

impl Default for Settings {
    fn default() -> Self {
        Self {
            citation_weight: 50,
            citation_half_life: Duration::from_secs(30 * DAY),
            recent_window: Duration::from_secs(14 * DAY),
            due_window: Duration::from_secs(7 * DAY),
            search_chars: 1000,
        }
    }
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

fn failed(doing: impl fmt::Display) -> impl FnOnce(io::Error) -> StartError {
    move |error| StartError::Io {
        doing: doing.to_string(),
        error,
    }
}

/// A started botmemd: the index is open and the socket bound.
pub struct Daemon {
    listener: UnixListener,
    socket: PathBuf,
    store: Arc<Mutex<Store>>,
}

impl Daemon {
    /// Opens the index and binds the socket, readable and writable by its
    /// owner only. A socket no one answers on is a dead botmemd's and is
    /// replaced; one that answers is refused.
    /// Call it inside a Tokio runtime.
    pub fn start(layout: &Layout, settings: Settings) -> Result<Self, StartError> {
        let socket = layout.socket.clone();
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return Err(StartError::AlreadyRunning { socket });
        }
        for dir in [&layout.minds, &layout.minds.join("person")] {
            private_dir(dir).map_err(failed(format!("creating {}", dir.display())))?;
        }
        let store = Store::open(layout, settings)
            .map_err(failed(format!("opening {}", layout.index.display())))?;
        if let Some(dir) = socket.parent() {
            private_dir(dir).map_err(failed(format!("creating {}", dir.display())))?;
        }
        match fs::remove_file(&socket) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(failed(format!("removing {}", socket.display()))(e));
            }
            _ => {}
        }
        let listener =
            UnixListener::bind(&socket).map_err(failed(format!("binding {}", socket.display())))?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
            .map_err(failed(format!("restricting {}", socket.display())))?;
        Ok(Self {
            listener,
            socket,
            store: Arc::new(Mutex::new(store)),
        })
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Serves until `shutdown` completes, then removes the socket.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                accepted = self.listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    let store = Arc::clone(&self.store);
                    tokio::spawn(async move {
                        let service = service_fn(move |request| http::handle(Arc::clone(&store), request));
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
            }
        }
        let _ = fs::remove_file(&self.socket);
    }
}

/// Creates `dir` readable only by its owner, or narrows an existing one.
fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Whether a memory server answers `GET /v1/capabilities` on `socket`.
pub fn answers(socket: &Path) -> bool {
    let probe = || -> io::Result<bool> {
        let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(
            b"GET /v1/capabilities HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n",
        )?;
        let mut head = [0; 12];
        stream.read_exact(&mut head)?;
        Ok(&head == b"HTTP/1.1 200")
    };
    probe().unwrap_or(false)
}
