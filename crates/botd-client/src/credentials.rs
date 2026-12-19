//! What a client keeps for each host it paired with: the server's pinned
//! certificate fingerprint and the device token. Not configuration: a file
//! of its own under the data folder, readable by its owner only.

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use botd_domain::DeviceName;
use botd_protocol::DeviceToken;
use botd_protocol::pairing::Fingerprint;
use toml_edit::{DocumentMut, Item, Table, value};

/// What pairing with one host left.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Credential {
    /// The server's certificate, pinned.
    pub fingerprint: Fingerprint,
    pub token: DeviceToken,
    /// This device's name on the server.
    pub device: DeviceName,
}

/// The credentials file, `client/credentials.toml`: a table for each host
/// with `fingerprint`, `token` and `device`.
#[derive(Clone, Debug)]
pub struct Credentials {
    path: PathBuf,
}

impl Credentials {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The credential for `host`, `None` when the file is missing or has
    /// none. A file another user owns or others may read is refused.
    pub fn get(&self, host: &str) -> Result<Option<Credential>, String> {
        let document = self.document()?;
        let Some(table) = document.get("hosts").and_then(|h| h.get(host)) else {
            return Ok(None);
        };
        let field = |key: &str| {
            table
                .get(key)
                .and_then(Item::as_str)
                .ok_or_else(|| format!("{}: host `{host}` has no `{key}`", self.path.display()))
        };
        let fingerprint = Fingerprint::parse(field("fingerprint")?).ok_or_else(|| {
            format!(
                "{}: host `{host}` has a `fingerprint` that is not 64 hexadecimal digits",
                self.path.display()
            )
        })?;
        let device = DeviceName::new(field("device")?).map_err(|e| format!("{host}: {e}"))?;
        Ok(Some(Credential {
            fingerprint,
            token: DeviceToken(field("token")?.to_owned()),
            device,
        }))
    }

    /// Stores the credential for `host`, keeping the others. The file is
    /// replaced whole, created readable and writable by its owner only.
    pub fn store(&self, host: &str, credential: &Credential) -> Result<(), String> {
        let mut document = self.document()?;
        if !document.contains_table("hosts") {
            let mut hosts = Table::new();
            hosts.set_implicit(true);
            document.insert("hosts", Item::Table(hosts));
        }
        let mut entry = Table::new();
        entry.insert("fingerprint", value(credential.fingerprint.to_string()));
        entry.insert("token", value(credential.token.0.clone()));
        entry.insert("device", value(credential.device.as_str()));
        document["hosts"][host] = Item::Table(entry);
        self.write(&document)
    }

    /// Forgets `host`'s credential. Whether there was one.
    pub fn remove(&self, host: &str) -> Result<bool, String> {
        let mut document = self.document()?;
        let removed = document
            .get_mut("hosts")
            .and_then(Item::as_table_mut)
            .and_then(|hosts| hosts.remove(host))
            .is_some();
        if removed {
            self.write(&document)?;
        }
        Ok(removed)
    }

    fn write(&self, document: &DocumentMut) -> Result<(), String> {
        let shown = self.path.display();
        let dir = self.path.parent().unwrap_or(Path::new("."));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let temporary = self.path.with_extension("toml.tmp");
        let _ = fs::remove_file(&temporary);
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(document.to_string().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &self.path));
        if let Err(e) = written {
            let _ = fs::remove_file(&temporary);
            return Err(format!("{shown}: {e}"));
        }
        Ok(())
    }

    fn document(&self) -> Result<DocumentMut, String> {
        let shown = self.path.display();
        let mut file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DocumentMut::new()),
            Err(e) => return Err(format!("{shown}: {e}")),
        };
        let meta = file.metadata().map_err(|e| format!("{shown}: {e}"))?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(format!(
                "{shown} must be yours and readable only by you; fix it with `chmod 600 {shown}`"
            ));
        }
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| format!("{shown}: {e}"))?;
        text.parse().map_err(|e| format!("{shown}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn credential(device: &str) -> Credential {
        Credential {
            fingerprint: Fingerprint::of(b"cert"),
            token: DeviceToken(format!("bdt_{}", "a".repeat(64))),
            device: DeviceName::new(device).unwrap(),
        }
    }

    #[test]
    fn a_credential_reads_back_and_the_file_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client/credentials.toml");
        let credentials = Credentials::new(path.clone());
        assert_eq!(credentials.get("nas").unwrap(), None);
        credentials.store("nas", &credential("laptop")).unwrap();
        credentials.store("mac", &credential("phone")).unwrap();
        assert_eq!(credentials.get("nas").unwrap(), Some(credential("laptop")));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(credentials.remove("nas").unwrap());
        assert_eq!(credentials.get("nas").unwrap(), None);
        assert_eq!(credentials.get("mac").unwrap(), Some(credential("phone")));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(credentials.get("mac").unwrap_err().contains("chmod 600"));
    }
}
