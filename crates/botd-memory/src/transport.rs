//! One HTTP/1.1 exchange with the memory server, over its Unix socket or
//! over TCP to a loopback address, and the token file a TCP server needs.

use std::fmt::Write as _;
use std::path::PathBuf;

use botd_domain::{BotName, MemoryRefusal};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Error, Tokens, socket_credentials};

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
        tokens: Tokens,
    },
}

impl Route {
    /// The route to an `http://` URL on a loopback host.
    pub(crate) fn http(url: &str, tokens: Tokens) -> Result<Self, String> {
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
        if !botd_domain::is_loopback_host(host) {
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

/// Who a call is made as.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Caller<'a> {
    /// No one: capabilities, or a call made to see it refused.
    Nobody,
    /// A bot: its name and optional credential on the socket, its token over TCP.
    Agent(&'a BotName),
    /// The credential as it is sent, unchecked: the `Memory-Agent` value on
    /// the socket, the bearer token over TCP. For a check that sends one a
    /// server must refuse.
    Raw(&'a str),
}

/// What the server answered: its status and body.
pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) body: Bytes,
}

/// Sends `call` as `caller` on a new connection.
pub(crate) async fn send(route: &Route, caller: Caller<'_>, call: Call) -> Result<Reply, Error> {
    let mut request = Request::builder().method(call.method);
    match route {
        Route::Socket(path) => {
            request = request.uri(call.path).header("host", "localhost");
            let credential = match caller {
                Caller::Nobody => None,
                Caller::Agent(agent) => {
                    request = request.header("memory-agent", agent.as_str());
                    socket_credentials::for_agent(path, agent).await?
                }
                Caller::Raw(value) => {
                    request = request.header("memory-agent", value);
                    None
                }
            };
            let stream = tokio::net::UnixStream::connect(path)
                .await
                .map_err(|e| Error::Unavailable(format!("{}: {e}", path.display())))?;
            let scoped = credential.is_some();
            if let Some(credential) = credential {
                request = request.header("authorization", credential.for_peer(&stream)?);
            }
            exchange(stream, request, call.body, scoped).await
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
            let token = match caller {
                Caller::Nobody => None,
                Caller::Agent(agent) => Some(
                    tokens
                        .read(agent)
                        .map_err(Error::Unavailable)?
                        .ok_or_else(|| Error::Refused {
                            code: botd_domain::MemoryRefusal::Unauthorized,
                            message: format!(
                                "{} holds no token for {agent}",
                                tokens.path().display()
                            ),
                        })?,
                ),
                Caller::Raw(token) => Some(token.to_owned()),
            };
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            let stream = tokio::net::TcpStream::connect((host.as_str(), *port))
                .await
                .map_err(|e| Error::Unavailable(format!("{authority}: {e}")))?;
            exchange(stream, request, call.body, false).await
        }
    }
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    request: hyper::http::request::Builder,
    body: Option<Vec<u8>>,
    scoped: bool,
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
        let response = response.map_err(|e| unavailable(&e))?;
        let status = response.status();
        // A denied write must never become retryable because the error
        // body was cut short. Do not copy its contents into observations.
        if scoped {
            match status {
                StatusCode::UNAUTHORIZED => return Err(Error::denied(MemoryRefusal::Unauthorized)),
                StatusCode::FORBIDDEN => return Err(Error::denied(MemoryRefusal::Forbidden)),
                _ => {}
            }
        }
        let body = response
            .into_body()
            .collect()
            .await
            .map_err(|e| unavailable(&e))?
            .to_bytes();
        Ok(Reply { status, body })
    }
    .await;
    driver.abort();
    reply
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
        match Route::http(url, Tokens::new(PathBuf::new()))? {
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

    #[tokio::test]
    async fn a_scoped_denial_does_not_wait_for_or_copy_the_error_body() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        for (status, code) in [
            ("401 Unauthorized", MemoryRefusal::Unauthorized),
            ("403 Forbidden", MemoryRefusal::Forbidden),
        ] {
            let (stream, mut server) = tokio::io::duplex(1024);
            let request = Request::builder()
                .uri("/v1/memories")
                .header("host", "localhost");
            let responder = async {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(server.read_u8().await.unwrap());
                }
                let partial = format!("HTTP/1.1 {status}\r\nContent-Length: 999\r\n\r\nprivate");
                server.write_all(partial.as_bytes()).await.unwrap();
            };
            // Keep the connection open so reading the body would time out.
            let call = exchange(stream, request, None, true);
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                tokio::join!(call, responder)
            })
            .await
            .unwrap();
            assert_eq!(
                result.err(),
                Some(Error::Refused {
                    code,
                    message: "scoped memory access denied".to_owned(),
                })
            );
        }
    }

    #[test]
    fn a_query_value_is_percent_encoded() {
        assert_eq!(encode("seed list&q=é"), "seed%20list%26q%3D%C3%A9");
    }
}
