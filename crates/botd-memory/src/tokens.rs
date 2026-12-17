//! `memory-tokens.toml`: each bot's bearer token for a memory server
//! reached over TCP. The file must be the user's own and readable by
//! nobody else; that is checked here, before every read and write.

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use botd_domain::BotName;
use toml_edit::DocumentMut;

/// The token file at a path.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tokens {
    path: PathBuf,
}

impl Tokens {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The bot's token, or `None` when the file is missing or holds none.
    pub fn read(&self, bot: &BotName) -> Result<Option<String>, String> {
        let tokens = self.document()?;
        Ok(tokens
            .get(bot.as_str())
            .and_then(|v| v.as_str())
            .filter(|t| !t.is_empty())
            .map(str::to_owned))
    }

    /// Stores the bot's token, keeping the other bots' tokens. The file is
    /// replaced whole, created readable and writable by its owner only.
    pub fn store(&self, bot: &BotName, token: &str) -> Result<(), String> {
        if token.is_empty() || token.chars().any(char::is_control) {
            return Err("the token is empty or holds a control character".to_owned());
        }
        let mut tokens = self.document()?;
        tokens[bot.as_str()] = toml_edit::value(token);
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
                file.write_all(tokens.to_string().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &self.path));
        if let Err(e) = written {
            let _ = fs::remove_file(&temporary);
            return Err(format!("{shown}: {e}"));
        }
        Ok(())
    }

    /// The file's tokens, none when it is missing. Refuses a file another
    /// user owns or others may read.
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
