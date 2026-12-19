//! `fetch`: one HTTP request the model asks for, to an address the model
//! chose after reading whatever a page told it. So it reaches the internet
//! and not this machine: loopback, private, shared, link-local, unspecified
//! and multicast addresses are refused, whether the URL writes them, a name
//! resolves to them, or a redirect points at them. The hosts of the
//! profile's own API and of `fetch_allow` are the exceptions.

use std::collections::BTreeSet;
use std::error::Error as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Url};

use crate::files::head;

/// How much of a body is read. The rest is never fetched.
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;

/// Hosts that may be reached although they are local, as written in a URL:
/// lower case, an IPv6 address without its brackets.
#[derive(Clone, Default, Debug)]
pub struct Allow(Arc<BTreeSet<String>>);

impl Allow {
    pub fn new(hosts: impl IntoIterator<Item = String>) -> Self {
        Self(Arc::new(
            hosts
                .into_iter()
                .map(|h| normal(&h))
                .filter(|h| !h.is_empty())
                .collect(),
        ))
    }

    fn has(&self, host: &str) -> bool {
        self.0.contains(&normal(host))
    }
}

fn normal(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// The host of a URL, as [`Allow`] writes it.
pub fn host_of(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()?
        .host_str()
        .map(normal)
        .filter(|h| !h.is_empty())
}

/// Whether `fetch` refuses to connect to `ip`.
pub fn blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => blocked_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped().or_else(|| compatible(v6)) {
                return blocked_v4(v4);
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fe80::/10 and fc00::/7.
                || first & 0xffc0 == 0xfe80
                || first & 0xfe00 == 0xfc00
        }
    }
}

fn blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        // 0.0.0.0/8 and 100.64.0.0/10.
        || a == 0
        || (a == 100 && b & 0xc0 == 64)
}

/// The IPv4 address an `::a.b.c.d` address carries, which some stacks
/// route as that address.
fn compatible(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = v6.segments();
    let [high, low] = [segments[6].to_be_bytes(), segments[7].to_be_bytes()];
    (segments[..6] == [0; 6] && (segments[6] != 0 || segments[7] > 1))
        .then(|| Ipv4Addr::new(high[0], high[1], low[0], low[1]))
}

/// Why `url` may not be fetched, if it may not: a scheme that is not web, or
/// a host written as a local address or as `localhost`. Names that resolve
/// to local addresses are the resolver's to refuse.
fn refused(url: &Url, allow: &Allow) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Some("only http and https URLs can be fetched".to_owned());
    }
    let host = url.host_str().map(normal)?;
    if allow.has(&host) {
        return None;
    }
    let local = match host.parse::<IpAddr>() {
        Ok(ip) => blocked(ip),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    };
    local.then(|| {
        format!(
            "{host} is on this machine or its network, so fetch does not reach it. \
             The profile's `fetch_allow` lists the hosts that are allowed"
        )
    })
}

/// Resolves names as the system does, less the addresses `fetch` refuses.
struct Resolver {
    allow: Allow,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let allow = self.allow.clone();
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let kept: Vec<SocketAddr> = if allow.has(&host) {
                found
            } else {
                found.into_iter().filter(|a| !blocked(a.ip())).collect()
            };
            if kept.is_empty() {
                let why =
                    format!("{host} resolves only to addresses on this machine or its network");
                return Err(why.into());
            }
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// The client `fetch` uses, and the hosts it may reach.
#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    allow: Allow,
}

impl Fetcher {
    /// `builder` has the profile's proxy and timeouts. `allow` is what
    /// `fetch` may reach although it is local. `proxy_host` is the proxy's
    /// own host, which the resolver must not refuse: it is where a
    /// proxied request connects.
    pub fn new(
        builder: ClientBuilder,
        allow: Allow,
        proxy_host: Option<String>,
    ) -> Result<Self, String> {
        let mut reach = allow.0.as_ref().clone();
        reach.extend(proxy_host.map(|h| normal(&h)));
        let for_redirects = allow.clone();
        let client = builder
            .dns_resolver(Arc::new(Resolver {
                allow: Allow(Arc::new(reach)),
            }))
            .redirect(Policy::custom(move |attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    return attempt.error("too many redirects");
                }
                match refused(attempt.url(), &for_redirects) {
                    Some(why) => attempt.error(why),
                    None => attempt.follow(),
                }
            }))
            .build()
            .map_err(|e| format!("the HTTP client could not start: {e}"))?;
        Ok(Self { client, allow })
    }

    /// Fetches `url` and answers with its text. A page is reduced to the
    /// text a reader would see. The profile's API key is never sent here.
    pub async fn fetch(&self, url: &str) -> Result<String, String> {
        let parsed = Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
        if let Some(why) = refused(&parsed, &self.allow) {
            return Err(format!("{url}: {why}"));
        }
        let mut response = self
            .client
            .get(parsed)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("{url}: {}", chain(e)))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("{url}: the server answered {status}"));
        }
        let html = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.contains("html"));
        // Read a chunk at a time and stop at the cap: the rest of a body
        // that never ends is never fetched.
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("{url}: {}", chain(e)))?
        {
            let room = MAX_BODY - body.len();
            body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if body.len() >= MAX_BODY {
                break;
            }
        }
        let text = String::from_utf8_lossy(&body);
        let text = if html {
            html_text(&text)
        } else {
            text.into_owned()
        };
        let (mut out, cut) = head(&text);
        if cut {
            out.push_str("\n[Output truncated]");
        }
        Ok(out)
    }
}

/// An error with the reasons under it, which reqwest keeps in its sources.
fn chain(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}

/// The text of an HTML page: tags dropped, scripts and styles removed.
pub fn html_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[open + 1..open + close].to_ascii_lowercase();
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        rest = &rest[open + close + 1..];
        if matches!(name.as_str(), "script" | "style") && !tag.starts_with('/') {
            // Everything up to the closing tag is code, whatever it holds.
            let end = format!("</{name}");
            rest = match rest.to_ascii_lowercase().find(&end) {
                Some(at) => rest[at..].find('>').map_or("", |g| &rest[at + g + 1..]),
                None => "",
            };
        } else if matches!(
            name.as_str(),
            "p" | "br" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        ) {
            out.push('\n');
        }
    }
    out.push_str(rest);
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut lines: Vec<&str> = Vec::new();
    for line in decoded.lines().map(str::trim) {
        if !(line.is_empty() && lines.last().is_none_or(|l| l.is_empty())) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    #[test]
    fn a_page_is_reduced_to_its_text() {
        let text = html_text(
            "<html><head><style>p{}</style><script>var x = 1 < 2;</script></head><body><h1>Title</h1><p>One &amp; two</p></body></html>",
        );
        assert_eq!(text, "Title\n\nOne & two");
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn local_ranges_are_blocked_and_public_ones_are_not() {
        for local in [
            "127.0.0.1",
            "127.1.2.3",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.169.254",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "febf::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
        ] {
            assert!(blocked(ip(local)), "{local} should be blocked");
        }
        for public in [
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "fec0::1",
        ] {
            assert!(!blocked(ip(public)), "{public} should be reachable");
        }
    }

    fn fetcher(allow: &[&str]) -> Fetcher {
        Fetcher::new(
            Client::builder().no_proxy(),
            Allow::new(allow.iter().map(|h| (*h).to_owned())),
            None,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn an_address_written_in_the_url_is_refused_unless_allowed() {
        let plain = fetcher(&[]);
        for url in [
            "http://127.0.0.1:1/",
            "http://localhost:1/",
            "http://app.localhost:1/",
            "http://10.0.0.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fd00::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://0.0.0.0/",
            "ftp://example.com/",
        ] {
            let why = plain.fetch(url).await.unwrap_err();
            assert!(
                why.contains("fetch does not reach") || why.contains("only http"),
                "{url}: {why}"
            );
        }
    }

    #[tokio::test]
    async fn localhost_is_reached_only_when_allowed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut sink = [0u8; 1024];
                let _ = socket.read(&mut sink).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi",
                    )
                    .await;
            }
        });
        let url = format!("http://localhost:{port}/");
        assert!(fetcher(&[]).fetch(&url).await.is_err());
        assert_eq!(fetcher(&["localhost"]).fetch(&url).await.unwrap(), "hi");
    }

    #[tokio::test]
    async fn the_resolver_drops_local_addresses_unless_the_name_is_allowed() {
        let name = || "localhost".parse::<Name>().unwrap();
        let strict = Resolver {
            allow: Allow::default(),
        };
        // A domain name that resolves only to local addresses has none left.
        assert!(strict.resolve(name()).await.is_err());
        let lenient = Resolver {
            allow: Allow::new(["localhost".to_owned()]),
        };
        assert!(lenient.resolve(name()).await.unwrap().next().is_some());
    }

    #[tokio::test]
    async fn a_redirect_to_a_local_address_is_refused() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&reached);
        tokio::spawn(async move {
            if target.accept().await.is_ok() {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let front_port = front.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = front.accept().await {
                let mut sink = [0u8; 1024];
                let _ = socket.read(&mut sink).await;
                let head = format!(
                    "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{target_port}/secret\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                let _ = socket.write_all(head.as_bytes()).await;
            }
        });
        // The first hop is allowed, as the profile's own host is; the
        // address it points at is not.
        let why = fetcher(&["localhost"])
            .fetch(&format!("http://localhost:{front_port}/"))
            .await
            .unwrap_err();
        assert!(why.contains("fetch does not reach"), "{why}");
        assert!(!reached.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_body_that_never_ends_is_read_only_up_to_the_cap() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut sink = [0u8; 1024];
                    let _ = socket.read(&mut sink).await;
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ntransfer-encoding: chunked\r\n\r\n")
                        .await;
                    let piece = format!("10000\r\n{}\r\n", "a".repeat(0x10000));
                    loop {
                        if socket.write_all(piece.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let text = tokio::time::timeout(
            Duration::from_secs(10),
            fetcher(&["127.0.0.1"]).fetch(&format!("http://127.0.0.1:{port}/")),
        )
        .await
        .expect("the fetch stopped at its cap")
        .unwrap();
        assert!(text.ends_with("[Output truncated]"));
    }
}
