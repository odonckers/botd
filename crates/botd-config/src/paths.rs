//! The XDG directory layout. Every path botd reads or writes comes from here.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::value::Name;

/// The user's home directory, which `~` means: `HOME`, or on Windows,
/// where `HOME` is usually unset, `USERPROFILE`. `None` when neither is set.
pub fn home_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = var("HOME");
    #[cfg(windows)]
    let home = home.or_else(|| var("USERPROFILE"));
    home.map(PathBuf::from)
}

/// The five XDG base directories botd uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Config,
    Data,
    State,
    Cache,
    Runtime,
}

impl Dir {
    pub const ALL: [Self; 5] = [
        Self::Config,
        Self::Data,
        Self::State,
        Self::Cache,
        Self::Runtime,
    ];

    /// The environment variable that moves this directory.
    pub fn var(self) -> &'static str {
        match self {
            Self::Config => "XDG_CONFIG_HOME",
            Self::Data => "XDG_DATA_HOME",
            Self::State => "XDG_STATE_HOME",
            Self::Cache => "XDG_CACHE_HOME",
            Self::Runtime => "XDG_RUNTIME_DIR",
        }
    }

    /// The default under the home directory. The runtime directory has none:
    /// unset, it falls back to `run/` in botd's state directory.
    pub fn default_under_home(self) -> Option<&'static str> {
        match self {
            Self::Config => Some(".config"),
            Self::Data => Some(".local/share"),
            Self::State => Some(".local/state"),
            Self::Cache => Some(".cache"),
            Self::Runtime => None,
        }
    }

    /// What botd keeps in this directory, for the docs.
    pub fn holds(self) -> &'static str {
        match self {
            Self::Config => "`botd/` with `config.toml` and the preset folders.",
            Self::Data => "`botd/` with the database cluster and worktrees.",
            Self::State => "`botd/` with logs and TUI layout.",
            Self::Cache => "`botd/` with harness caches.",
            Self::Runtime => {
                "`botd/` with the socket and the runtime record. Unset, these go to `$XDG_STATE_HOME/botd/run/`."
            }
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

macro_rules! locations {
    ($($(#[$meta:meta])* $variant:ident: $dir:ident, $rel:literal, $shown:literal, $contents:literal, $safe:literal;)*) => {
        /// A file or directory in the layout.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Location { $($(#[$meta])* $variant),* }

        impl Location {
            pub const ALL: &'static [Self] = &[$(Self::$variant),*];

            pub fn dir(self) -> Dir {
                match self { $(Self::$variant => Dir::$dir),* }
            }

            /// The path below the botd directory. Empty for the directory itself.
            fn relative(self) -> &'static str {
                match self { $(Self::$variant => $rel),* }
            }

            /// How the docs show the path below the botd directory.
            pub fn shown(self) -> &'static str {
                match self { $(Self::$variant => $shown),* }
            }

            /// What it holds, for the docs.
            pub fn contents(self) -> &'static str {
                match self { $(Self::$variant => $contents),* }
            }

            /// Whether a user may delete it, for the docs.
            pub fn safe_to_delete(self) -> &'static str {
                match self { $(Self::$variant => $safe),* }
            }
        }
    };
}

locations! {
    ConfigFile: Config, "config.toml", "config.toml", "Settings. See [config.toml](#configtoml).", "Yes. Every key has a default.";
    /// The lock [`set`](crate::set) and [`unset`](crate::unset) hold beside
    /// the config file, even when that file is a link.
    ConfigLock: Config, ".config.toml.lock", ".config.toml.lock",
        "The lock `bot config set` and `unset` hold while they edit `config.toml`.", "Yes, when no edit is running.";
    /// The directory of bot files. See [`XdgPaths::bot_file`].
    Bots: Config, "bots", "bots/*.toml",
        "One file per bot, and its soul as `<name>.soul.md`. See [Bot files](#bot-files).", "Yes. The bot stops existing.";
    /// The directory of preset files. See [`XdgPaths::preset_file`].
    Presets: Config, "presets", "presets/*.toml", "One file per preset. See [Preset files](#preset-files).", "Yes. The preset stops existing.";
    /// The directory of workflow files. See [`XdgPaths::workflow_file`].
    Workflows: Config, "workflows", "workflows/*.toml", "One file per workflow.", "Yes. The workflow stops existing.";
    /// The managed PostgreSQL cluster. With `store.database` set to a URL it
    /// stays empty.
    Database: Data, "postgres", "postgres/",
        "The managed PostgreSQL: every thread, turn, task and decision, as an event log.",
        "No. This is your history.";
    /// The password botd logs in to the managed cluster with, next to the
    /// cluster and readable by its owner only. A secret.
    DatabasePassword: Data, "postgres.password", "postgres.password",
        "The password botd logs in to the managed PostgreSQL with. A secret, readable by you only.",
        "No. botd cannot log in to its database without it.";
    /// botd's event log before 0.2: a SQLite file that the first start of 0.2
    /// imports into PostgreSQL, once, and leaves in place.
    LegacyDatabase: Data, "botd.db", "botd.db",
        "botd's event log before 0.2, imported once into PostgreSQL and kept.",
        "Yes, once botd has started and imported it. Until then it holds your history.";
    /// What `bot backup` writes by default: one folder for each backup.
    Backups: Data, "backups", "backups/botd-<time>/",
        "What `bot backup` writes: a folder for each backup, with `database.dump` and `attachments/`. See [Back up and restore](./backup.md).",
        "Yes. Keep a copy somewhere else first: a backup beside the data it protects does not survive losing the disk.";
    ServerLock: Data, "server.lock", "server.lock",
        "The lock that keeps a second server from opening the database.", "Not while the server runs.";
    Attachments: Data, "attachments", "attachments/",
        "Files and images you attached, stored by content hash.", "No. Threads refer to them.";
    /// The folder of a `botd` profile's conversations. A conversation's file is
    /// `<this>/<profile>/<id>.jsonl`.
    Conversations: Data, "conversations", "conversations/<profile>/<id>.jsonl",
        "Each conversation a `botd` profile holds, as a JSONL file you can read.",
        "No. The threads that use them cannot resume.";
    /// The folder of a `pi` profile's sessions, which it keeps and botd opens again to resume.
    PiSessions: Data, "pi-sessions", "pi-sessions/<profile>/*.jsonl",
        "Each session a `pi` profile holds, as pi's own JSONL file.",
        "No. The threads that use them cannot resume.";
    Worktrees: Data, "worktrees", "worktrees/", "Git worktrees botd created for threads.", "No. Remove worktrees from botd instead.";
    /// The directory of bot homes. See [`XdgPaths::bot_home`].
    BotHomes: Data, "bots", "bots/<name>/",
        "Each bot's home directory, where it keeps its own notes.",
        "Only if you want the bot to lose its notes.";
    /// The scratch folders of asks that run outside a project. An ask's
    /// folder is `<this>/<session id>/`.
    Asks: Data, "asks", "asks/<session>/",
        "The folder of each `bot ask` session that runs outside a project.",
        "Yes. The sessions stay in the history, but files an ask left there are gone.";
    ServerTls: Data, "server", "server/", "The server's TLS certificate and private key.", "Every paired device must pair again.";
    ClientCredentials: Data, "client/credentials.toml", "client/credentials.toml",
        "Device tokens and pinned certificates for the hosts this client paired with.",
        "You must pair with those hosts again.";
    MemoryTokens: Data, "client/memory-tokens.toml", "client/memory-tokens.toml",
        "Tokens for a memory server reached over TCP, one per bot.",
        "You must run `bot memory login` again.";
    /// botmemd's minds. A mind's folder is `<this>/<mind>/`.
    MemoryMinds: Data, "memory/minds", "memory/minds/<mind>/",
        "botmemd's memories, one Markdown file each, and `forgotten/` in each mind.",
        "No. These are the memories.";
    MemoryLog: State, "memory", "memory/",
        "botmemd's log of primings, one line each.",
        "Yes. Citations in later turns no longer match earlier primings.";
    Logs: State, "log", "log/", "Logs.", "Yes.";
    ProcessLedger: State, "processes.toml", "processes.toml",
        "The harness processes the server started, so a later start can stop any left behind.",
        "Not while the server runs.";
    TuiState: State, "tui.toml", "tui.toml", "Panel sizes.", "Yes. Panels go back to their default sizes.";
    Cache: Cache, "", "", "Harness probe results and model catalogs.", "Yes. They are rebuilt.";
    MemoryIndex: Cache, "memory", "memory/",
        "botmemd's search index and citation counts.", "Yes. They are rebuilt from the files.";
    Socket: Runtime, "server.sock", "server.sock",
        "The local socket clients connect to. Falls back to `$XDG_STATE_HOME/botd/run/`.", "Not while the server runs.";
    RuntimeRecord: Runtime, "server.json", "server.json",
        "The running server's process id, socket path and TCP address.", "Not while the server runs.";
    MemorySocket: Runtime, "memory.sock", "memory.sock",
        "botmemd's socket. Falls back to `$XDG_STATE_HOME/botd/run/`.", "Not while botmemd runs.";
}

/// The resolved botd directories: `$XDG_*/botd` for each [`Dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgPaths {
    roots: [PathBuf; 5],
}

impl XdgPaths {
    /// Resolves the layout from a home directory and an environment lookup.
    ///
    /// An `XDG_*` variable that is unset, empty or relative is ignored, as the
    /// XDG Base Directory specification requires, and its default applies on
    /// every platform, macOS included.
    pub fn resolve(home: &Path, var: impl Fn(&str) -> Option<OsString>) -> Result<Self, Error> {
        if !home.is_absolute() {
            return Err(Error::NoHome);
        }
        let base = |dir: Dir| {
            var(dir.var())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let under_home = |dir: Dir| {
            base(dir)
                .unwrap_or_else(|| join(home, dir.default_under_home().unwrap_or_default()))
                .join("botd")
        };
        let state = under_home(Dir::State);
        let runtime = base(Dir::Runtime).map_or_else(|| state.join("run"), |p| p.join("botd"));
        Ok(Self {
            roots: [
                under_home(Dir::Config),
                under_home(Dir::Data),
                state,
                under_home(Dir::Cache),
                runtime,
            ],
        })
    }

    /// Resolves the layout from this process's environment.
    pub fn from_env() -> Result<Self, Error> {
        let home = home_dir().ok_or(Error::NoHome)?;
        Self::resolve(&home, |name| std::env::var_os(name))
    }

    /// botd's own directory inside an XDG base directory.
    pub fn dir(&self, dir: Dir) -> &Path {
        &self.roots[dir.index()]
    }

    pub fn path(&self, location: Location) -> PathBuf {
        let root = self.dir(location.dir());
        match location.relative() {
            "" => root.to_owned(),
            relative => join(root, relative),
        }
    }

    pub fn bot_file(&self, name: &Name) -> PathBuf {
        self.path(Location::Bots)
            .join(format!("{}.toml", name.as_str()))
    }

    pub fn preset_file(&self, name: &Name) -> PathBuf {
        self.path(Location::Presets)
            .join(format!("{}.toml", name.as_str()))
    }

    pub fn workflow_file(&self, name: &Name) -> PathBuf {
        self.path(Location::Workflows)
            .join(format!("{}.toml", name.as_str()))
    }

    pub fn bot_home(&self, name: &Name) -> PathBuf {
        self.path(Location::BotHomes).join(name.as_str())
    }
}

/// `relative`, written with `/`, under `base`, one part at a time, so the
/// path has the platform's own separator throughout.
fn join(base: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(base.to_owned(), |path, part| path.join(part))
}
