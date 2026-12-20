//! The routes a client reaches a server by, and the byte stream each opens.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf};
use tokio::net::UnixStream;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::AutoStart;

/// How long an auto-started server has to open its socket.
const STARTUP: Duration = Duration::from_secs(15);
/// How much of a bridge command's standard error is kept for a failure.
const STDERR_KEPT: usize = 2048;

/// One way to reach a server. Every route is an ordered, reliable byte
/// stream, so the protocol on top is the same whichever opened it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The server's local socket on this machine.
    Socket(PathBuf),
    /// A command whose standard input and output become the connection,
    /// such as `ssh nas botd bridge`. It runs with this process's
    /// environment, so SSH finds its agent, and is killed when the
    /// connection ends.
    Bridge(Vec<OsString>),
    /// A server's TCP listener, over TLS with the certificate pinned when
    /// this client paired with it, and its device token in the hello.
    Tcp(crate::tcp::TcpRoute),
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(path) => write!(f, "{}", path.display()),
            Self::Bridge(command) => {
                let words: Vec<_> = command.iter().map(|w| w.to_string_lossy()).collect();
                write!(f, "`{}`", words.join(" "))
            }
            Self::Tcp(tcp) => write!(f, "tcp {}", tcp.address),
        }
    }
}

/// The byte stream a route opened.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// An opened route, and what its command wrote to standard error, for a
/// bridge whose hello then failed.
pub(crate) struct Opened {
    pub stream: Box<dyn Stream>,
    pub stderr: Option<Stderr>,
}

/// The end of a bridge command's standard error, as it is read.
pub(crate) struct Stderr {
    kept: Arc<Mutex<String>>,
    reading: JoinHandle<()>,
}

impl Stderr {
    /// What the command wrote, once it closed its standard error or a
    /// moment passed: a command often writes why it failed just after its
    /// output closes.
    pub(crate) async fn said(self) -> String {
        let _ = timeout(Duration::from_millis(250), self.reading).await;
        self.kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .trim()
            .to_owned()
    }
}

impl Route {
    /// Opens the route. `autostart` applies to a socket only.
    pub(crate) async fn open(&self, autostart: Option<&AutoStart>) -> io::Result<Opened> {
        match self {
            Self::Socket(path) => Ok(Opened {
                stream: Box::new(open_socket(path, autostart).await?),
                stderr: None,
            }),
            Self::Bridge(command) => {
                let (bridge, stderr) = Bridge::spawn(command)?;
                Ok(Opened {
                    stream: Box::new(bridge),
                    stderr: Some(stderr),
                })
            }
            Self::Tcp(tcp) => {
                let (stream, _) = crate::tcp::connect(&tcp.address, Some(tcp.fingerprint)).await?;
                Ok(Opened {
                    stream: Box::new(stream),
                    stderr: None,
                })
            }
        }
    }
}

/// Connects to a local socket, first starting a server when none answers
/// and `autostart` says how. `botd bridge` uses this to reach the server on
/// its own machine.
pub async fn open_socket(path: &Path, autostart: Option<&AutoStart>) -> io::Result<UnixStream> {
    match UnixStream::connect(path).await {
        Ok(stream) => Ok(stream),
        Err(e) if absent(&e) => {
            let Some(autostart) = autostart else {
                return Err(e);
            };
            autostart
                .spawn()
                .map_err(|e| io::Error::new(e.kind(), format!("starting a server failed: {e}")))?;
            let until = Instant::now() + STARTUP;
            loop {
                sleep(Duration::from_millis(50)).await;
                match UnixStream::connect(path).await {
                    Ok(stream) => return Ok(stream),
                    Err(e) if Instant::now() > until => {
                        return Err(io::Error::new(
                            e.kind(),
                            format!("the server started but its socket did not open: {e}"),
                        ));
                    }
                    Err(_) => {}
                }
            }
        }
        Err(e) => Err(e),
    }
}

fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// A bridge command's standard output and input, as one stream. The
/// child lives as long as the stream.
struct Bridge {
    _child: Child,
    stdout: ChildStdout,
    stdin: ChildStdin,
}

impl Bridge {
    fn spawn(command: &[OsString]) -> io::Result<(Self, Stderr)> {
        let (program, args) = command.split_first().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "the bridge command is empty")
        })?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            // Out of the terminal's foreground, so a command that asks for
            // a password or a passphrase stops instead of writing over a
            // full-screen client and taking its keys. It fails its hello
            // and says why; a bridge needs a key or an agent.
            .process_group(0)
            .spawn()?;
        let (Some(stdin), Some(stdout), Some(mut err)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io::Error::other("the bridge command's pipes did not open"));
        };
        // Kept rather than shown: a bridge runs under a full-screen client,
        // and its messages matter only when the connection fails.
        let stderr = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&stderr);
        let reading = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut kept = kept
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                kept.push_str(&String::from_utf8_lossy(&buf[..n]));
                if kept.len() > STDERR_KEPT {
                    let cut = kept.len() - STDERR_KEPT;
                    let cut = (cut..kept.len())
                        .find(|&i| kept.is_char_boundary(i))
                        .unwrap_or(0);
                    kept.drain(..cut);
                }
            }
        });
        Ok((
            Self {
                _child: child,
                stdout,
                stdin,
            },
            Stderr {
                kept: stderr,
                reading,
            },
        ))
    }
}

impl AsyncRead for Bridge {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for Bridge {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}
