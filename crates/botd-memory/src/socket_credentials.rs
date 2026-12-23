//! Owner-controlled Unix credentials. Never cache a token in a route or client.
use std::collections::HashSet;
use std::fs::File;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use botd_domain::{BotName, MemoryRefusal};
use hyper::header::HeaderValue;
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use tokio::net::UnixStream;

use crate::Error;

const VARIABLE: &str = "BOTD_MEM_SOCKET_CREDENTIALS";
pub(crate) fn configured() -> bool {
    std::env::var_os(VARIABLE).is_some()
}

const LIMIT: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    version: u8,
    socket: PathBuf,
    tokens: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    agent: BotName,
    token: String,
}

// No Debug or Display. The header is released only after checking the
// connected stream, never based on the filesystem owner of the socket.
pub(crate) struct Credential(HeaderValue);

fn invalid() -> Error {
    Error::Unavailable("invalid or inaccessible memory socket credentials".into())
}

fn refused() -> Error {
    Error::Refused {
        code: MemoryRefusal::Unauthorized,
        message: "memory socket authorization unavailable".into(),
    }
}

pub(crate) async fn for_agent(socket: &Path, agent: &BotName) -> Result<Option<Credential>, Error> {
    let Some(path) = std::env::var_os(VARIABLE) else {
        return Ok(None);
    };
    let socket = socket.to_owned();
    let agent = agent.clone();
    tokio::task::spawn_blocking(move || read(Path::new(&path), &socket, &agent))
        .await
        .map_err(|_| invalid())?
        .map(Some)
}

fn read(path: &Path, socket: &Path, agent: &BotName) -> Result<Credential, Error> {
    if !path.is_absolute() || !socket.is_absolute() {
        return Err(invalid());
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty()).map_err(|_| invalid())?);
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o600
        || meta.len() > LIMIT
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    // Typed decoding rejects duplicate fields. Serde also accepts positional
    // structs, so independently require named objects at both levels.
    let credentials: Credentials = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let document: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if credentials.version != 1
        || credentials.socket.as_os_str() != socket.as_os_str()
        || !document
            .get("tokens")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|entries| entries.iter().all(serde_json::Value::is_object))
    {
        return Err(invalid());
    }
    let mut agents = HashSet::new();
    let mut tokens = HashSet::new();
    let mut selected = None;
    for entry in &credentials.tokens {
        if entry.token.len() != 64
            || !entry
                .token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !agents.insert(&entry.agent)
            || !tokens.insert(&entry.token)
        {
            return Err(invalid());
        }
        if entry.agent == *agent {
            selected = Some(&entry.token);
        }
    }
    let token = selected.ok_or_else(refused)?;
    let mut header = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| invalid())?;
    header.set_sensitive(true);
    Ok(Credential(header))
}

impl Credential {
    pub(crate) fn for_peer(self, stream: &UnixStream) -> Result<HeaderValue, Error> {
        // Tokio reports a synthetic UID of zero on unsupported platforms.
        if cfg!(any(
            target_os = "espidf",
            target_os = "fuchsia",
            target_os = "hurd",
            target_os = "nuttx",
            target_os = "vita"
        )) {
            return Err(refused());
        }
        let uid = stream.peer_cred().ok().map(|peer| peer.uid());
        if !same_user(uid, rustix::process::geteuid().as_raw()) {
            return Err(refused());
        }
        Ok(self.0)
    }
}

fn same_user(peer: Option<u32>, owner: u32) -> bool {
    owner != u32::MAX && peer == Some(owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};

    fn replace(path: &Path, bytes: &[u8]) {
        let tmp = path.with_extension("tmp");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .unwrap()
            .write_all(bytes)
            .unwrap();
        fs::rename(tmp, path).unwrap();
    }

    fn document(socket: &Path, token: &str) -> serde_json::Value {
        json!({"version":1, "socket":socket, "tokens":[{"agent":"scout","token":token}]})
    }

    #[test]
    fn credentials_require_an_exact_path_private_file_and_complete_valid_document() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials");
        let agent = BotName::new("scout").unwrap();
        let socket = Path::new("/run/memory.sock");
        let token = "a1".repeat(32);
        let valid = document(socket, &token);
        let check = || read(&path, socket, &agent);
        assert!(check().is_err());
        replace(&path, valid.to_string().as_bytes());
        assert!(check().is_ok());
        assert!(read(Path::new("relative"), socket, &agent).is_err());
        assert!(read(&path, Path::new("/run/./memory.sock"), &agent).is_err());
        assert!(read(&path, Path::new("/run/other.sock"), &agent).is_err());
        assert!(matches!(
            read(&path, socket, &BotName::new("other").unwrap()),
            Err(Error::Refused { .. })
        ));
        let alias = dir.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert!(read(&alias, socket, &agent).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(check().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&path, dir.path().join("other")).unwrap();
        assert!(check().is_err());
        let mut duplicate = valid.clone();
        duplicate["tokens"]
            .as_array_mut()
            .unwrap()
            .push(json!({"agent":"other","token":token}));
        let mut duplicate_agent = valid.clone();
        duplicate_agent["tokens"]
            .as_array_mut()
            .unwrap()
            .push(json!({"agent":"scout","token":"b2".repeat(32)}));
        let mut person = valid.clone();
        person["tokens"]
            .as_array_mut()
            .unwrap()
            .push(json!({"agent":"person","token":"b2".repeat(32)}));
        let mut unknown = valid.clone();
        unknown["tokens"][0]["extra"] = json!(true);
        for bad in [
            duplicate,
            duplicate_agent,
            person,
            unknown,
            document(socket, &token.to_uppercase()),
            document(socket, &token[..63]),
            json!([1, socket, valid["tokens"]]),
            json!({"version":1, "socket":socket, "tokens":[["scout",token]]}),
            json!({"version":2,"socket":socket,"tokens":valid["tokens"]}),
            json!({"version":1,"socket":socket,"tokens":[]}),
        ] {
            replace(&path, bad.to_string().as_bytes());
            let error = check().err().unwrap();
            assert!(!format!("{error} {error:?}").contains(&token));
        }
        replace(&path, format!(r#"{{"version":1,"version":1,"socket":"/run/memory.sock","tokens":[{{"agent":"scout","token":"{token}"}}]}}"#).as_bytes());
        assert!(check().is_err());
        replace(&path, &vec![b' '; 1024 * 1024 + 1]);
        assert!(check().is_err());
    }

    #[test]
    fn a_missing_or_foreign_kernel_uid_is_never_the_owner() {
        assert!(same_user(Some(42), 42));
        assert!(!same_user(None, 0));
        assert!(!same_user(Some(43), 42));
        assert!(!same_user(Some(u32::MAX), u32::MAX));
    }

    async fn headers(
        mut socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    ) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        String::from_utf8(head).unwrap()
    }

    #[tokio::test]
    async fn socket_authentication_is_scoped_and_reloaded() {
        use crate::transport::{Call, Caller, Route, send};
        use tokio::net::{TcpListener, UnixListener};

        // Isolate environment configuration from other tests in this binary.
        const CHILD: &str = "BOTD_TEST_SOCKET_AUTH_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "socket_credentials::tests::socket_authentication_is_scoped_and_reloaded",
                ])
                .env(CHILD, "1")
                .env(VARIABLE, dir.path().join("credentials"))
                .status()
                .unwrap();
            assert!(status.success() && dir.path().join("credentials").is_file());
            return;
        }
        let path = PathBuf::from(std::env::var_os(VARIABLE).unwrap());
        let socket = path.with_extension("sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let route = Route::Socket(socket.clone());
        let agent = BotName::new("scout").unwrap();
        let call = || Call::new(hyper::Method::GET, "/v1/memories".into());
        let capture = async |caller| {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let (result, head) = tokio::join!(send(&route, caller, call()), async {
                    headers(listener.accept().await.unwrap().0).await
                });
                result.unwrap();
                head
            })
            .await
            .unwrap()
        };
        assert!(send(&route, Caller::Agent(&agent), call()).await.is_err());
        for token in ["01".repeat(32), "ab".repeat(32)] {
            replace(&path, document(&socket, &token).to_string().as_bytes());
            let head = capture(Caller::Agent(&agent)).await;
            assert!(head.contains("memory-agent: scout\r\n"));
            assert!(head.contains(&format!("authorization: Bearer {token}\r\n")));
            assert_eq!(head.matches("authorization:").count(), 1);
            let credential = read(&path, &socket, &agent).unwrap();
            assert!(credential.0.is_sensitive());
            assert!(!format!("{:?}", credential.0).contains(&token));
        }
        for caller in [Caller::Nobody, Caller::Raw("scout")] {
            let head = capture(caller).await;
            assert!(!head.contains("authorization:"));
            assert_eq!(
                head.contains("memory-agent: scout"),
                matches!(caller, Caller::Raw(_))
            );
        }

        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tokens = crate::Tokens::new(path.with_extension("toml"));
        tokens.store(&agent, "tcp-only").unwrap();
        let url = format!("http://{}", tcp.local_addr().unwrap());
        let tcp_route = Route::http(&url, tokens).unwrap();
        let (result, head) = tokio::join!(send(&tcp_route, Caller::Agent(&agent), call()), async {
            headers(tcp.accept().await.unwrap().0).await
        });
        result.unwrap();
        assert!(head.contains("authorization: Bearer tcp-only\r\n"));
        assert_eq!(head.matches("authorization:").count(), 1);
        assert!(!head.contains(&"ab".repeat(32)));
    }
}
