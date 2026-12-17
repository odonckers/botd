//! One HTTP/1.1 exchange with the memory server, over its Unix socket or
//! over TCP to a loopback address, and the token file a TCP server needs.

use std::fmt::Write as _;
use std::io::Read as _;
use std::net::IpAddr;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use botd_domain::BotName;
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::Error;

/// How the client reaches the memory server.
#[derive(Clone, Debug)]
pub(crate) enum Route {
    /// An owner-only Unix socket. The agent is named in `Memory-Agent`.
    Socket(PathBuf),
    /// TCP to a loopback address. The agent is named by its bearer token.
    Tcp {
        /// `host:port` as the URL wrote it, for the `Host` header.
        authority: String,
        host: String,
        port: u16,
        /// The URL's path, without a trailing `/`, put ahead of each route.
        base: String,
        tokens: PathBuf,
    },
}

impl Route {
    /// The route to an `http://` URL on a loopback host.
    pub(crate) fn http(url: &str, tokens: PathBuf) -> Result<Self, String> {
        if url.starts_with("https://") {
            return Err(format!(
                "{url}: this build cannot reach a memory server over HTTPS yet; use a Unix \
                 socket, or http:// on a loopback address"
            ));
        }
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("{url}: a memory server URL starts with http://"))?;
        let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if path.contains(['?', '#']) || authority.contains('@') {
            return Err(format!(
                "{url}: a memory server URL has no user, query or fragment"
            ));
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (host, after) = v6
                    .split_once(']')
                    .ok_or_else(|| format!("{url}: an IPv6 address needs its closing `]`"))?;
                (host, after.strip_prefix(':'))
            }
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        let port = match port {
            Some(port) => port
                .parse()
                .map_err(|_| format!("{url}: `{port}` is not a port"))?,
            None => 80,
        };
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !loopback {
            return Err(format!(
                "{url}: plain http:// is only for a loopback address, and this build cannot \
                 reach a memory server over HTTPS yet"
            ));
        }
        Ok(Self::Tcp {
            authority: authority.to_owned(),
            host: host.to_owned(),
            port,
            base: path.trim_end_matches('/').to_owned(),
            tokens,
        })
    }
}

/// A request to send: a method, a route under `/v1/` with its query, and
/// a JSON body. A bulk call, an export or an import, has the longer
/// deadline.
pub(crate) struct Call {
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) bulk: bool,
}

impl Call {
    pub(crate) fn new(method: Method, path: String) -> Self {
        Self {
            method,
            path,
            body: None,
            bulk: false,
        }
    }

    pub(crate) fn body(self, body: &impl serde::Serialize) -> Self {
        Self {
            body: Some(serde_json::to_vec(body).expect("protocol bodies serialize")),
            ..self
        }
    }

    pub(crate) fn bulk(self) -> Self {
        Self { bulk: true, ..self }
    }

    /// The call with `query` after its path, each value percent-encoded.
    pub(crate) fn query(self, query: &[(&str, String)]) -> Self {
        if query.is_empty() {
            return self;
        }
        let query: Vec<String> = query
            .iter()
            .map(|(k, v)| format!("{k}={}", encode(v)))
            .collect();
        Self {
            path: format!("{}?{}", self.path, query.join("&")),
            ..self
        }
    }
}

/// What the server answered: its status and body.
pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) body: Bytes,
}

/// Sends `call` as `agent`, or as no agent, on a new connection.
pub(crate) async fn send(
    route: &Route,
    agent: Option<&BotName>,
    call: Call,
) -> Result<Reply, Error> {
    let mut request = Request::builder().method(call.method);
    match route {
        Route::Socket(path) => {
            request = request.uri(call.path).header("host", "localhost");
            if let Some(agent) = agent {
                request = request.header("memory-agent", agent.as_str());
            }
            let stream = tokio::net::UnixStream::connect(path)
                .await
                .map_err(|e| Error::Unavailable(format!("{}: {e}", path.display())))?;
            exchange(stream, request, call.body).await
        }
        Route::Tcp {
            authority,
            host,
            port,
            base,
            tokens,
        } => {
            request = request
                .uri(format!("{base}{}", call.path))
                .header("host", authority.as_str());
            if let Some(agent) = agent {
                let token = token(tokens, agent)?;
                request = request.header("authorization", format!("Bearer {token}"));
            }
            let stream = tokio::net::TcpStream::connect((host.as_str(), *port))
                .await
                .map_err(|e| Error::Unavailable(format!("{authority}: {e}")))?;
            exchange(stream, request, call.body).await
        }
    }
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    request: hyper::http::request::Builder,
    body: Option<Vec<u8>>,
) -> Result<Reply, Error> {
    let unavailable = |e: &dyn std::fmt::Display| Error::Unavailable(e.to_string());
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(body))),
        None => request.body(Full::new(Bytes::new())),
    }
    .map_err(|e| unavailable(&e))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| unavailable(&e))?;
    // The connection ends with this call, so a server that never closes it
    // does not keep the task.
    let driver = tokio::spawn(connection);
    let response = sender.send_request(request).await;
    let reply = async {
        let response = response?;
        let status = response.status();
        let body = response.into_body().collect().await?.to_bytes();
        Ok::<_, hyper::Error>(Reply { status, body })
    }
    .await;
    driver.abort();
    reply.map_err(|e| unavailable(&e))
}

/// The bot's token from the token file, which must be the user's own and
/// readable by nobody else.
fn token(path: &Path, agent: &BotName) -> Result<String, Error> {
    let shown = path.display();
    let login = format!("store one with `bot memory login {agent}`");
    let missing = || Error::Refused {
        code: botd_domain::MemoryRefusal::Unauthorized,
        message: format!("{shown} holds no token for {agent}; {login}"),
    };
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Err(e) => return Err(Error::Unavailable(format!("{shown}: {e}"))),
    };
    let meta = file
        .metadata()
        .map_err(|e| Error::Unavailable(format!("{shown}: {e}")))?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(Error::Unavailable(format!(
            "{shown} must be yours and readable only by you; fix it with `chmod 600 {shown}`"
        )));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|e| Error::Unavailable(format!("{shown}: {e}")))?;
    let tokens: toml_edit::Document<String> = text
        .parse()
        .map_err(|e| Error::Unavailable(format!("{shown}: {e}")))?;
    tokens
        .get(agent.as_str())
        .and_then(|v| v.as_str())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .ok_or_else(missing)
}

/// `s` with every byte but the unreserved ones percent-encoded, for a
/// query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(url: &str) -> Result<(String, u16, String), String> {
        match Route::http(url, PathBuf::new())? {
            Route::Tcp {
                host, port, base, ..
            } => Ok((host, port, base)),
            Route::Socket(_) => unreachable!(),
        }
    }

    #[test]
    fn plain_http_reaches_only_a_loopback_host() {
        assert_eq!(
            route("http://127.0.0.1:4673").unwrap(),
            ("127.0.0.1".to_owned(), 4673, String::new())
        );
        assert_eq!(
            route("http://[::1]:9/memory/").unwrap(),
            ("::1".to_owned(), 9, "/memory".to_owned())
        );
        assert_eq!(route("http://localhost").unwrap().1, 80);
        for refused in [
            "http://10.0.0.2:4673",
            "http://memory.example:80",
            "http://user@127.0.0.1",
            "http://127.0.0.1/?x=1",
        ] {
            assert!(route(refused).is_err(), "{refused}");
        }
        let https = route("https://127.0.0.1:4673").unwrap_err();
        assert!(https.contains("HTTPS"), "{https}");
    }

    #[test]
    fn a_query_value_is_percent_encoded() {
        assert_eq!(encode("seed list&q=é"), "seed%20list%26q%3D%C3%A9");
    }
}
