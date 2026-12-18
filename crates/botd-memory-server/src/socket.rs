//! The owner-only Unix socket a server listens on.

use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

#[derive(Debug)]
pub enum BindError {
    /// Another server answers on the socket.
    AlreadyRunning {
        socket: PathBuf,
    },
    Io {
        doing: String,
        error: io::Error,
    },
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning { socket } => {
                write!(f, "another server is serving on {}", socket.display())
            }
            Self::Io { doing, error } => write!(f, "{doing}: {error}"),
        }
    }
}

impl std::error::Error for BindError {}

/// A bound socket, readable and writable by its owner only. Its file is
/// removed when it is dropped, as when [`serve`](crate::serve) returns.
#[derive(Debug)]
pub struct Socket {
    pub(crate) listener: UnixListener,
    path: PathBuf,
}

impl Socket {
    /// Binds `path`, making its folder owner-only. A socket that takes no
    /// connection is a dead server's and is replaced; one that takes a
    /// connection is refused. Call it inside a Tokio runtime.
    pub fn bind(path: &Path) -> Result<Self, BindError> {
        let failed = |doing: String| move |error| BindError::Io { doing, error };
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(BindError::AlreadyRunning {
                socket: path.to_owned(),
            });
        }
        if let Some(dir) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)))
                .map_err(failed(format!("creating {}", dir.display())))?;
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(failed(format!("removing {}", path.display()))(e));
            }
            _ => {}
        }
        let listener =
            UnixListener::bind(path).map_err(failed(format!("binding {}", path.display())))?;
        let socket = Self {
            listener,
            path: path.to_owned(),
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(failed(format!("restricting {}", path.display())))?;
        Ok(socket)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
