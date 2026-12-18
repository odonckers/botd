//! Where a database is and how to log in to it.
//!
//! A [`Target`] is a connection configuration with no password in it. The
//! password is found when a connection opens, the way libpq finds it, so it
//! never sits in botd's config or in a string botd prints: from
//! `PGPASSWORD`, or from the password file `PGPASSFILE` names, or
//! `~/.pgpass`. rust-postgres reads none of these by itself.

use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use postgres::config::Host;
use postgres::{Client, Config, NoTls};

use crate::error::StoreError;

/// How long a connection attempt may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The port a server uses when none is named, and the one the managed
/// cluster names in its socket file, `.s.PGSQL.5432`.
const DEFAULT_PORT: u16 = 5432;

/// A database botd can open, and the role it logs in as.
#[derive(Clone, Debug)]
pub struct Target {
    config: Config,
    /// Whether this is the managed cluster, which botd reaches as the
    /// cluster says, whatever the user's libpq settings are.
    managed: bool,
}

/// What a server says about a database, from [`Target::inspect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabaseInfo {
    /// The server's version, as `16.4` or `17.0 (Debian 17.0-1)`.
    pub version: String,
    /// The server's major version, `16` for `16.4`.
    pub major: u32,
    /// The database's size in bytes.
    pub size: u64,
}

/// Why a URL is not a [`Target`].
#[derive(Debug)]
pub struct TargetError(String);

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TargetError {}

impl Target {
    /// Parses a `postgres://` or `postgresql://` URL, such as
    /// `postgres://botd@db.example/botd` or, for a socket directory,
    /// `postgres://botd@%2Fvar%2Frun%2Fpostgresql/botd`. It must name a user
    /// and a host and hold no password: see the grammar in `url.rs`, which
    /// `store.database` in `botd-config` shares.
    ///
    /// Connections are not encrypted: botd links no TLS library yet.
    pub fn from_url(url: &str) -> Result<Self, TargetError> {
        crate::url::check(url).map_err(|reason| TargetError(reason.to_owned()))?;
        let mut config: Config = url
            .parse()
            .map_err(|e: postgres::Error| TargetError(e.to_string()))?;
        if config.get_connect_timeout().is_none() {
            config.connect_timeout(CONNECT_TIMEOUT);
        }
        Ok(Self {
            config,
            managed: false,
        })
    }

    /// A database on the Unix socket in `dir`, as the managed cluster serves
    /// it, logged in with `password` when the cluster has one.
    #[cfg(unix)]
    pub(crate) fn socket(dir: &Path, user: &str, database: &str, password: Option<&str>) -> Self {
        let mut config = Config::new();
        config
            .host_path(dir)
            .port(DEFAULT_PORT)
            .user(user)
            .dbname(database)
            .connect_timeout(CONNECT_TIMEOUT);
        if let Some(password) = password {
            config.password(password);
        }
        Self {
            config,
            managed: true,
        }
    }

    /// A database on this machine's loopback address at `port`, as the
    /// managed cluster serves it on Windows, logged in with `password` when
    /// the cluster has one.
    #[cfg(windows)]
    pub(crate) fn loopback(port: u16, user: &str, database: &str, password: Option<&str>) -> Self {
        let mut config = Config::new();
        config
            .host("127.0.0.1")
            .port(port)
            .user(user)
            .dbname(database)
            .connect_timeout(CONNECT_TIMEOUT);
        if let Some(password) = password {
            config.password(password);
        }
        Self {
            config,
            managed: true,
        }
    }

    /// Whether this is the managed cluster: its Unix socket, or on
    /// Windows its loopback port.
    pub(crate) fn is_managed(&self) -> bool {
        self.managed
    }

    /// The same server and role, another database.
    #[must_use]
    pub fn with_database(&self, database: &str) -> Self {
        let mut config = self.config.clone();
        config.dbname(database);
        Self {
            config,
            managed: self.managed,
        }
    }

    /// The same server and database, logged in as another role with its
    /// password.
    #[must_use]
    pub(crate) fn with_login(&self, user: &str, password: &str) -> Self {
        let mut config = self.config.clone();
        config.user(user).password(password);
        Self {
            config,
            managed: self.managed,
        }
    }

    /// The database this target names.
    pub fn database(&self) -> &str {
        self.config
            .get_dbname()
            .or_else(|| self.config.get_user())
            .unwrap_or_default()
    }

    /// A URL for this target, with no password. It parses back with
    /// [`from_url`](Self::from_url), so another process can open the same
    /// database.
    pub fn url(&self) -> String {
        let host = match self.config.get_hosts().first() {
            Some(Host::Tcp(name)) => percent_encode(name),
            #[cfg(unix)]
            Some(Host::Unix(dir)) => percent_encode(&dir.to_string_lossy()),
            None => String::new(),
        };
        let port = self
            .config
            .get_ports()
            .first()
            .copied()
            .unwrap_or(DEFAULT_PORT);
        format!(
            "postgresql://{}@{host}:{port}/{}",
            percent_encode(self.config.get_user().unwrap_or_default()),
            percent_encode(self.database()),
        )
    }

    /// Opens a connection and logs in, finding the password as the module
    /// docs say. The store and the cluster open theirs this way; a test uses
    /// it to look at what the store left behind or to break it on purpose.
    ///
    /// Blocks, because the client does: it runs a runtime of its own inside
    /// and panics on a thread that is already inside a Tokio runtime. An
    /// async caller runs this, and everything else in this crate that
    /// connects, on `spawn_blocking` or a thread of its own.
    pub fn connect(&self) -> Result<Client, postgres::Error> {
        let mut config = self.config.clone();
        if let (None, Some(password)) = (config.get_password(), self.password_from_environment()) {
            config.password(password);
        }
        config.connect(NoTls)
    }

    /// What the server says about the database: its version and its size.
    /// Blocks: see [`connect`](Self::connect).
    pub fn inspect(&self) -> Result<DatabaseInfo, StoreError> {
        let row = self.connect()?.query_one(
            "SELECT current_setting('server_version'),
                    current_setting('server_version_num')::integer / 10000,
                    pg_database_size(current_database())",
            &[],
        )?;
        Ok(DatabaseInfo {
            version: row.get(0),
            major: u32::try_from(row.get::<_, i32>(1)).unwrap_or_default(),
            size: u64::try_from(row.get::<_, i64>(2)).unwrap_or_default(),
        })
    }

    /// The password a connection to this target logs in with, if there is
    /// one. It is for keeping the password out of the activity log and for
    /// nothing else.
    pub fn password(&self) -> Option<String> {
        match self.config.get_password() {
            Some(bytes) => String::from_utf8(bytes.to_vec()).ok(),
            None => self.password_from_environment(),
        }
    }

    /// The password for this target from the environment, if any.
    fn password_from_environment(&self) -> Option<String> {
        if let Some(password) = std::env::var_os("PGPASSWORD").filter(|p| !p.is_empty()) {
            return password.into_string().ok();
        }
        let file = std::env::var_os("PGPASSFILE")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(default_password_file)?;
        let host = match self.config.get_hosts().first()? {
            Host::Tcp(name) => name.clone(),
            // libpq matches a socket connection against `localhost`.
            #[cfg(unix)]
            Host::Unix(_) => "localhost".to_owned(),
        };
        let port = self
            .config
            .get_ports()
            .first()
            .copied()
            .unwrap_or(DEFAULT_PORT);
        let user = self.config.get_user()?;
        password_in_file(&file, &host, port, self.database(), user)
    }
}

/// `user@host:port/database`, for messages.
impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = match self.config.get_hosts().first() {
            Some(Host::Tcp(name)) => name.clone(),
            #[cfg(unix)]
            Some(Host::Unix(dir)) => dir.display().to_string(),
            None => String::new(),
        };
        write!(
            f,
            "{}@{host}/{}",
            self.config.get_user().unwrap_or_default(),
            self.database()
        )
    }
}

/// Where libpq looks for a password file when `PGPASSFILE` is unset:
/// `~/.pgpass`, or on Windows `%APPDATA%\postgresql\pgpass.conf`.
fn default_password_file() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .filter(|p| !p.is_empty())
            .map(|dir| PathBuf::from(dir).join("postgresql").join("pgpass.conf"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".pgpass"))
    }
}

/// Percent-encodes everything but the unreserved characters, which makes a
/// socket directory a valid host in a URL.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            write!(out, "%{byte:02X}").ok();
        }
    }
    out
}

/// The password of the first line of a libpq password file that matches.
///
/// Each line is `host:port:database:user:password`, where a field of `*`
/// matches anything and `\:` and `\\` stand for a colon and a backslash. As
/// libpq does, a file that group or others can read is ignored.
fn password_in_file(
    path: &Path,
    host: &str,
    port: u16,
    database: &str,
    user: &str,
) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path).ok()?.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let text = std::fs::read_to_string(path).ok()?;
    let port = port.to_string();
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let fields = split_fields(line);
            let [h, p, d, u, password] = <[String; 5]>::try_from(fields).ok()?;
            let matches = |field: &str, value: &str| field == "*" || field == value;
            (matches(&h, host) && matches(&p, &port) && matches(&d, database) && matches(&u, user))
                .then_some(password)
        })
}

/// Splits a password file line at the colons that are not escaped.
fn split_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    fields.last_mut().unwrap_or(&mut String::new()).push(next);
                }
            }
            ':' => fields.push(String::new()),
            _ => fields.last_mut().unwrap_or(&mut String::new()).push(c),
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_socket_directory_survives_the_round_trip_through_a_url() {
        let target = Target::socket(Path::new("/run/user/1000/botd"), "botd", "botd", None);
        let again = Target::from_url(&target.url()).unwrap();
        assert_eq!(again.url(), target.url());
        assert_eq!(again.to_string(), "botd@/run/user/1000/botd/botd");
        assert_eq!(again.with_database("other").database(), "other");
    }

    #[test]
    fn a_password_file_is_matched_line_by_line() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pgpass");
        std::fs::write(
            &file,
            "# a comment\n\
             other:5432:*:botd:wrong\n\
             db.example:*:botd:botd:with\\:colon\\\\\n\
             *:*:*:*:fallback\n",
        )
        .unwrap();
        let find = |host, db, user| password_in_file(&file, host, 5432, db, user);

        // Too open: ignored, as libpq ignores it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(find("db.example", "botd", "botd"), None);
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(
            find("db.example", "botd", "botd").as_deref(),
            Some("with:colon\\")
        );
        assert_eq!(find("other", "x", "botd").as_deref(), Some("wrong"));
        assert_eq!(
            find("elsewhere", "botd", "botd").as_deref(),
            Some("fallback")
        );
        assert_eq!(
            password_in_file(&dir.path().join("missing"), "h", 1, "d", "u"),
            None
        );
    }
}
