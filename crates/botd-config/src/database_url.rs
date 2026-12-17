//! What a `store.database` URL may look like.
//!
//! The URL names a PostgreSQL server and a role, and holds no secret: the
//! password comes from the environment. rust-postgres reads a URL loosely,
//! and takes everything before the first `@` as `user:password`, so a
//! password can hide behind a `/` or a `?` in the user information, or as a
//! `password` parameter in the query with an escaped letter. This grammar is
//! strict enough to leave no such place:
//!
//! ```text
//! postgres://user@host[:port][/database][?key=value&...]
//! ```
//!
//! - The user name ends at the last `@` and holds no `:`, `/`, `?`, `@` or
//!   `#`. A colon would start a password. Percent-encode the rest.
//! - The host is one name, an address in `[brackets]`, or a socket directory
//!   with its slashes written `%2F`. A port, if any, is a number.
//! - Only `sslmode`, `connect_timeout` and `application_name` may follow
//!   the `?`. Keys are read after percent-decoding.
//! - There is no `#`, and every `%` starts a valid escape of UTF-8.
//!
//! `botd-store` parses the same URL for the server and has the same rule,
//! because this crate cannot depend on it. The table in
//! `tests/database_urls.tsv` holds the cases, and both crates test every
//! row, so the two cannot drift apart.

const NO_USER: &str = "it names no user: write `postgres://user@host/database`";

/// Whether `url` is a database URL, or why not. The reasons say nothing of
/// the URL's content, so they are safe to print.
pub(crate) fn check(url: &str) -> Result<(), &'static str> {
    let rest = ["postgres://", "postgresql://"]
        .iter()
        .find_map(|scheme| url.strip_prefix(scheme))
        .ok_or("it does not start with `postgres://` or `postgresql://`")?;
    if rest.contains('#') {
        return Err("it holds a `#`, which must be percent-encoded");
    }
    let (user, rest) = rest.rsplit_once('@').ok_or(NO_USER)?;
    if user.is_empty() {
        return Err(NO_USER);
    }
    if user.contains(':') {
        return Err(
            "it holds a password, which belongs in the `PGPASSWORD` environment variable or a \
             password file, never in the URL",
        );
    }
    if user.contains(['/', '?', '@']) {
        return Err("the user name holds a `/`, `?` or `@`, which must be percent-encoded");
    }
    decode(user)?;

    let (location, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, database) = location.split_once('/').unwrap_or((location, ""));
    host_and_port(host)?;
    decode(database)?;
    for pair in query.split('&').filter(|_| !query.is_empty()) {
        let (key, value) = pair
            .split_once('=')
            .ok_or("a parameter after `?` has no `=`")?;
        match decode(key)?.as_str() {
            "sslmode" if matches!(value, "disable" | "prefer" | "require") => {}
            "connect_timeout" if value.parse::<u32>().is_ok() => {}
            "application_name" => {
                decode(value)?;
            }
            "sslmode" | "connect_timeout" => return Err("a parameter after `?` has a bad value"),
            _ => {
                return Err(
                    "only `sslmode`, `connect_timeout` and `application_name` may follow the `?`",
                );
            }
        }
    }
    Ok(())
}

fn host_and_port(host: &str) -> Result<(), &'static str> {
    const BAD: &str = "the host is empty, a list, or has a port that is not a number";
    if host.is_empty() || host.starts_with(':') || host.contains(',') {
        return Err(BAD);
    }
    let (name, port) = if let Some(inner) = host.strip_prefix('[') {
        let (name, after) = inner.split_once(']').ok_or(BAD)?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':').ok_or(BAD)?),
        };
        (name, port)
    } else {
        match host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        }
    };
    if decode(name)?.is_empty() || port.is_some_and(|port| port.parse::<u16>().is_err()) {
        return Err(BAD);
    }
    Ok(())
}

/// Percent-decodes `s`, which must be well formed and UTF-8.
fn decode(s: &str) -> Result<String, &'static str> {
    const BAD: &str = "it holds a `%` that is not a valid escape of UTF-8 text";
    let mut bytes = Vec::with_capacity(s.len());
    let mut chars = s.bytes();
    while let Some(byte) = chars.next() {
        if byte == b'%' {
            let hex = [chars.next(), chars.next()];
            let digit = |b: Option<u8>| b.and_then(|b| char::from(b).to_digit(16));
            let [Some(high), Some(low)] = hex.map(digit) else {
                return Err(BAD);
            };
            bytes.push(u8::try_from(high * 16 + low).map_err(|_| BAD)?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).map_err(|_| BAD)
}
