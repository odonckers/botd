//! The owner-only Unix socket a server listens on.

use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

/// Check before handing the connection to HTTP, even for capabilities.
pub(crate) fn owner_peer(stream: &UnixStream, owner: u32) -> bool {
    // Tokio supplies a synthetic UID of zero on targets without credentials.
    if cfg!(any(
        target_os = "espidf",
        target_os = "fuchsia",
        target_os = "hurd",
        target_os = "nuttx",
        target_os = "vita"
    )) {
        return false;
    }
    matches_owner(stream.peer_cred().ok().map(|cred| cred.uid()), owner)
}

fn matches_owner(peer: Option<u32>, owner: u32) -> bool {
    owner != u32::MAX && peer == Some(owner)
}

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
    pub(crate) policy: Option<PathBuf>,
}

impl Socket {
    /// Binds `path`, making its folder owner-only. A socket that takes no
    /// connection is a dead server's and is replaced; one that takes a
    /// connection is refused. Call it inside a Tokio runtime.
    pub fn bind(path: &Path) -> Result<Self, BindError> {
        match std::env::var_os("BOTD_MEM_ACCESS_FILE") {
            Some(policy) => Self::bind_scoped(path, Path::new(&policy)),
            None => Self::bind_inner(path, None),
        }
    }

    /// Require an explicit private grant file. Recheck on every data request.
    pub fn bind_scoped(path: &Path, policy: &Path) -> Result<Self, BindError> {
        if crate::access::Policy::read(policy).is_none() || path == policy {
            return Err(BindError::Io {
                doing: "loading memory access policy".to_owned(),
                error: io::ErrorKind::InvalidData.into(),
            });
        }
        Self::bind_inner(path, Some(policy.to_owned()))
    }

    fn bind_inner(path: &Path, policy: Option<PathBuf>) -> Result<Self, BindError> {
        let failed = |doing: String| move |error| BindError::Io { doing, error };
        if fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_socket()) {
            return Err(failed("refusing to replace a non-socket".to_owned())(
                io::ErrorKind::AlreadyExists.into(),
            ));
        }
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
            policy,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_matching_uid_is_accepted() {
        assert!(matches_owner(Some(1001), 1001));
        assert!(!matches_owner(Some(1002), 1001));
        assert!(!matches_owner(Some(0), 1001));
        assert!(!matches_owner(None, 0));
        assert!(!matches_owner(None, 1001));
        assert!(!matches_owner(Some(u32::MAX), u32::MAX));
    }

    #[tokio::test]
    async fn accepted_connection_identifies_the_peer_before_input() {
        let dir = tempfile::tempdir().unwrap();
        let socket = Socket::bind(&dir.path().join("memory.sock")).unwrap();
        let _client = UnixStream::connect(socket.path()).await.unwrap();
        let (stream, _) = socket.listener.accept().await.unwrap();
        let uid = rustix::process::geteuid().as_raw();
        assert!(owner_peer(&stream, uid));
        assert!(!owner_peer(&stream, uid ^ 1));
    }
}
