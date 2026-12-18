//! The local endpoint: where a server listens for its own user.
//!
//! An endpoint is named by a path, the socket path botd's layout gives.
//!
//! - On macOS and Linux it is a Unix domain socket at that path, mode
//!   `0600`, in a folder only its owner can enter. The peer's process id
//!   comes from the socket.
//! - On Windows it is the named pipe [`name`] gives for that path. Its
//!   access list grants only the user who made it, who is also its owner,
//!   it refuses clients on other machines, and a client checks its owner
//!   before it sends anything, so a pipe another user made first under the
//!   same name is refused. The peer's process id comes from the pipe.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// What the endpoint for `path` is called: the path itself on Unix, the
/// pipe's name on Windows. For messages and `botd status`.
pub fn name(path: &Path) -> String {
    #[cfg(windows)]
    {
        windows::pipe_name(path)
    }
    #[cfg(not(windows))]
    {
        path.display().to_string()
    }
}

/// Whether a server answers at `path` now. Blocking, and brief.
pub fn answers(path: &Path) -> bool {
    #[cfg(windows)]
    {
        windows::answers(path)
    }
    #[cfg(not(windows))]
    {
        std::os::unix::net::UnixStream::connect(path).is_ok()
    }
}

/// Connects to the server at `path`. A server that is not there fails with
/// [`io::ErrorKind::NotFound`] or [`io::ErrorKind::ConnectionRefused`].
pub async fn connect(path: &Path) -> io::Result<Stream> {
    #[cfg(windows)]
    {
        windows::connect(path).await.map(Stream)
    }
    #[cfg(not(windows))]
    {
        tokio::net::UnixStream::connect(path)
            .await
            .map(|s| Stream(Inner::Unix(s)))
    }
}

/// Connects to the server at `path` without a runtime, for tools and tests
/// that talk to it in plain blocking code.
pub fn connect_blocking(path: &Path) -> io::Result<BlockingStream> {
    #[cfg(windows)]
    {
        windows::connect_blocking(path).map(BlockingStream)
    }
    #[cfg(not(windows))]
    {
        std::os::unix::net::UnixStream::connect(path).map(BlockingStream)
    }
}

/// A blocking connection to a server, from [`connect_blocking`].
pub struct BlockingStream(
    #[cfg(windows)] std::fs::File,
    #[cfg(not(windows))] std::os::unix::net::UnixStream,
);

impl std::io::Read for BlockingStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Write for BlockingStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// A server's end of the endpoint.
pub struct Listener {
    #[cfg(not(windows))]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    inner: windows::Listener,
}

impl Listener {
    /// Listens at `path`, owner-only. On Unix a socket file already there
    /// is removed first: check [`answers`] before, so a live server's is
    /// not. On Windows binding fails with [`io::ErrorKind::AddrInUse`]
    /// while another server listens there. Call it inside a Tokio runtime.
    pub fn bind(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            windows::Listener::bind(path).map(|inner| Self { inner })
        }
        #[cfg(not(windows))]
        {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let inner = tokio::net::UnixListener::bind(path)?;
            crate::private::restrict(path)?;
            Ok(Self { inner })
        }
    }

    /// Waits for a client, and gives its stream and, where the system says,
    /// its process id. Cancel-safe.
    pub async fn accept(&mut self) -> io::Result<(Stream, Option<u32>)> {
        #[cfg(windows)]
        {
            self.inner.accept().await
        }
        #[cfg(not(windows))]
        {
            let (stream, _) = self.inner.accept().await?;
            let pid = stream
                .peer_cred()
                .ok()
                .and_then(|c| c.pid())
                .and_then(|p| u32::try_from(p).ok());
            Ok((Stream(Inner::Unix(stream)), pid))
        }
    }
}

/// One connection on the endpoint, from either end.
pub struct Stream(Inner);

enum Inner {
    #[cfg(not(windows))]
    Unix(tokio::net::UnixStream),
    #[cfg(windows)]
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
    #[cfg(windows)]
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
}

macro_rules! each {
    ($self:ident, $s:ident => $e:expr) => {
        match &mut $self.get_mut().0 {
            #[cfg(not(windows))]
            Inner::Unix($s) => $e,
            #[cfg(windows)]
            Inner::Server($s) => $e,
            #[cfg(windows)]
            Inner::Client($s) => $e,
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        each!(self, s => Pin::new(s).poll_read(cx, buf))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        each!(self, s => Pin::new(s).poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        each!(self, s => Pin::new(s).poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        each!(self, s => Pin::new(s).poll_shutdown(cx))
    }
}

#[cfg(windows)]
mod windows {
    #![allow(unsafe_code)]

    use std::io;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

    use super::{Inner, Stream};
    use crate::win::{OwnerOnly, owned_by_current_user, pipe_client_pid};

    /// How long a client waits while every instance of the pipe is busy.
    const BUSY_WAIT: Duration = Duration::from_secs(5);

    /// `\\.\pipe\` and the path, with `/` for each `\`, which a pipe name
    /// may not hold.
    pub(super) fn pipe_name(path: &Path) -> String {
        format!(r"\\.\pipe\{}", path.to_string_lossy().replace('\\', "/"))
    }

    fn busy(e: &io::Error) -> bool {
        e.raw_os_error() == i32::try_from(ERROR_PIPE_BUSY).ok()
    }

    pub(super) fn answers(path: &Path) -> bool {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe_name(path))
        {
            Ok(_) => true,
            Err(e) => busy(&e),
        }
    }

    pub(super) async fn connect(path: &Path) -> io::Result<Inner> {
        let name = pipe_name(path);
        let until = Instant::now() + BUSY_WAIT;
        let client = loop {
            match ClientOptions::new().open(&name) {
                Ok(client) => break client,
                Err(e) if busy(&e) && Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => return Err(e),
            }
        };
        if !owned_by_current_user(client.as_raw_handle())? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{name} belongs to another user"),
            ));
        }
        Ok(Inner::Client(client))
    }

    pub(super) fn connect_blocking(path: &Path) -> io::Result<std::fs::File> {
        let name = pipe_name(path);
        let until = Instant::now() + BUSY_WAIT;
        let file = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                Ok(file) => break file,
                Err(e) if busy(&e) && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        };
        if !owned_by_current_user(file.as_raw_handle())? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{name} belongs to another user"),
            ));
        }
        Ok(file)
    }

    pub(super) struct Listener {
        name: String,
        security: OwnerOnly,
        /// The instance the next client connects to.
        next: NamedPipeServer,
    }

    impl Listener {
        pub(super) fn bind(path: &Path) -> io::Result<Self> {
            let name = pipe_name(path);
            let security = OwnerOnly::new()?;
            let next = create(&name, &security, true).map_err(|e| {
                if e.raw_os_error() == i32::try_from(ERROR_ACCESS_DENIED).ok() {
                    io::Error::new(io::ErrorKind::AddrInUse, format!("{name} is in use"))
                } else {
                    e
                }
            })?;
            Ok(Self {
                name,
                security,
                next,
            })
        }

        pub(super) async fn accept(&mut self) -> io::Result<(Stream, Option<u32>)> {
            self.next.connect().await?;
            let fresh = create(&self.name, &self.security, false)?;
            let connected = std::mem::replace(&mut self.next, fresh);
            let pid = pipe_client_pid(connected.as_raw_handle());
            Ok((Stream(Inner::Server(connected)), pid))
        }
    }

    fn create(name: &str, security: &OwnerOnly, first: bool) -> io::Result<NamedPipeServer> {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: the attributes point to a valid descriptor that `security`
        // owns and keeps alive past the call.
        unsafe { options.create_with_security_attributes_raw(name, security.as_ptr()) }
    }
}
