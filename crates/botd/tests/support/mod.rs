//! A home folder for the tests that run a server and `botd` together: every
//! XDG directory under one temporary directory, and a database of its own
//! that the home's config names, so each test's server has a fresh log and
//! the tests do not start a PostgreSQL apiece.

use std::path::{Path, PathBuf};

use botd_config::XdgPaths;
use botd_engine::testing::TestDatabase;

pub struct Home {
    pub dir: tempfile::TempDir,
    /// The database every server of this home runs on.
    pub db: TestDatabase,
}

impl Home {
    /// A home whose config holds only `[store] database`.
    pub fn new() -> Self {
        let home = Self {
            dir: tempfile::tempdir().unwrap(),
            db: TestDatabase::new(),
        };
        home.write_config("");
        home
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The environment of a process that runs in this home.
    pub fn vars(&self) -> Vec<(&'static str, PathBuf)> {
        let home = self.path();
        vec![
            ("HOME", home.to_owned()),
            ("XDG_CONFIG_HOME", home.join("config")),
            ("XDG_DATA_HOME", home.join("data")),
            ("XDG_STATE_HOME", home.join("state")),
            ("XDG_CACHE_HOME", home.join("cache")),
            ("XDG_RUNTIME_DIR", home.join("run")),
        ]
    }

    pub fn paths(&self) -> XdgPaths {
        let vars = self.vars();
        XdgPaths::resolve(self.path(), |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone().into_os_string())
        })
        .unwrap()
    }

    /// Writes the config file: `text`, then the table that names the test
    /// database.
    pub fn write_config(&self, text: &str) {
        let dir = self.path().join("config/botd");
        std::fs::create_dir_all(&dir).unwrap();
        let store = format!("\n[store]\ndatabase = \"{}\"\n", self.db.url());
        std::fs::write(dir.join("config.toml"), format!("{text}{store}")).unwrap();
    }
}
