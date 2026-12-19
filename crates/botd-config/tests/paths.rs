//! Every path the resolver returns is where `interface.xdg_layout` puts it,
//! and lies under one of the five XDG directories.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use botd_config::value::Name;
use botd_config::{Dir, Location, XdgPaths};
use proptest::prelude::*;

/// Each location's base-directory variable and its path below `botd/`,
/// copied from the statement of `interface.xdg_layout` in `.ael/config/config.k`.
const LAYOUT: &[(Location, &str, &str)] = &[
    (Location::ConfigFile, "XDG_CONFIG_HOME", "config.toml"),
    (Location::ConfigLock, "XDG_CONFIG_HOME", ".config.toml.lock"),
    (Location::Bots, "XDG_CONFIG_HOME", "bots"),
    (Location::Presets, "XDG_CONFIG_HOME", "presets"),
    (Location::Workflows, "XDG_CONFIG_HOME", "workflows"),
    (Location::Database, "XDG_DATA_HOME", "postgres"),
    (
        Location::DatabasePassword,
        "XDG_DATA_HOME",
        "postgres.password",
    ),
    (Location::LegacyDatabase, "XDG_DATA_HOME", "botd.db"),
    (Location::Backups, "XDG_DATA_HOME", "backups"),
    (Location::ServerLock, "XDG_DATA_HOME", "server.lock"),
    (Location::Attachments, "XDG_DATA_HOME", "attachments"),
    (Location::Conversations, "XDG_DATA_HOME", "conversations"),
    (Location::PiSessions, "XDG_DATA_HOME", "pi-sessions"),
    (Location::Worktrees, "XDG_DATA_HOME", "worktrees"),
    (Location::Asks, "XDG_DATA_HOME", "asks"),
    (Location::BotHomes, "XDG_DATA_HOME", "bots"),
    (Location::ServerTls, "XDG_DATA_HOME", "server"),
    (Location::Devices, "XDG_DATA_HOME", "server/devices.json"),
    (
        Location::ClientCredentials,
        "XDG_DATA_HOME",
        "client/credentials.toml",
    ),
    (Location::Logs, "XDG_STATE_HOME", "log"),
    (Location::ProcessLedger, "XDG_STATE_HOME", "processes.toml"),
    (Location::TuiState, "XDG_STATE_HOME", "tui.toml"),
    (Location::Cache, "XDG_CACHE_HOME", ""),
    (Location::Socket, "XDG_RUNTIME_DIR", "server.sock"),
    (Location::RuntimeRecord, "XDG_RUNTIME_DIR", "server.json"),
    (
        Location::MemoryTokens,
        "XDG_DATA_HOME",
        "client/memory-tokens.toml",
    ),
];

/// botd's directory under a base-directory variable, by the XDG Base Directory
/// rules: a variable that is unset, empty or relative is ignored and the
/// default under the home directory applies. `XDG_RUNTIME_DIR` has no default;
/// the layout falls back to `$XDG_STATE_HOME/botd/run/`.
fn botd_dir(home: &Path, vars: &BTreeMap<String, String>, var: &str) -> PathBuf {
    let set = vars.get(var).map(PathBuf::from).filter(|p| p.is_absolute());
    let default = match var {
        "XDG_CONFIG_HOME" => ".config",
        "XDG_DATA_HOME" => ".local/share",
        "XDG_STATE_HOME" => ".local/state",
        "XDG_CACHE_HOME" => ".cache",
        "XDG_RUNTIME_DIR" => {
            return set.map_or_else(
                || botd_dir(home, vars, "XDG_STATE_HOME").join("run"),
                |p| p.join("botd"),
            );
        }
        _ => unreachable!("not an XDG variable: {var}"),
    };
    set.unwrap_or_else(|| home.join(default)).join("botd")
}

fn expected(home: &Path, vars: &BTreeMap<String, String>, location: Location) -> PathBuf {
    let (_, var, relative) = LAYOUT.iter().find(|(l, ..)| *l == location).unwrap();
    let dir = botd_dir(home, vars, var);
    if relative.is_empty() {
        dir
    } else {
        dir.join(relative)
    }
}

#[test]
fn the_layout_table_names_every_location_once() {
    // botd-mem's socket is not under botd's folders; see the test below.
    assert_eq!(LAYOUT.len() + 1, Location::ALL.len());
    for location in Location::ALL
        .iter()
        .filter(|l| **l != Location::MemorySocket)
    {
        let count = LAYOUT.iter().filter(|(l, ..)| l == location).count();
        assert_eq!(count, 1, "{location:?}");
    }
}

fn var_value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        "[a-z./ ]{1,16}",
        "/[a-zA-Z0-9._ /-]{0,24}",
        "/[^\0]{0,24}",
    ]
}

fn environment() -> impl Strategy<Value = BTreeMap<String, String>> {
    let names = Dir::ALL.map(|d| d.var().to_owned()).to_vec();
    prop::collection::btree_map(prop::sample::select(names), var_value(), 0..=5)
}

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z0-9-]{1,12}",
        "[^\0]{0,12}",
        Just("..".to_owned()),
        Just("../x".to_owned())
    ]
}

proptest! {
    #[test]
    fn every_path_is_where_the_layout_puts_it(
        home in "/[a-zA-Z0-9._ /-]{0,24}",
        vars in environment(),
        names in prop::collection::vec(name(), 1..4),
    ) {
        let home = PathBuf::from(home);
        let paths = XdgPaths::resolve(&home, |var| vars.get(var).map(OsString::from)).unwrap();
        for location in Location::ALL.iter().filter(|l| **l != Location::MemorySocket) {
            prop_assert_eq!(paths.path(*location), expected(&home, &vars, *location), "{:?}", location);
        }
        let dirs: Vec<PathBuf> = ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"]
            .iter()
            .map(|var| botd_dir(&home, &vars, var))
            .collect();

        let mut every: Vec<PathBuf> = Location::ALL
            .iter()
            .filter(|l| **l != Location::MemorySocket)
            .map(|l| paths.path(*l))
            .collect();
        for name in names.iter().filter_map(|n| Name::new(n).ok()) {
            every.push(paths.bot_file(&name));
            every.push(paths.preset_file(&name));
            every.push(paths.workflow_file(&name));
            every.push(paths.bot_home(&name));
        }
        for path in &every {
            let root = dirs.iter().find(|d| path.starts_with(d));
            prop_assert!(root.is_some(), "{} is outside the XDG directories {:?}", path.display(), dirs);
            let below = path.strip_prefix(root.unwrap()).unwrap();
            let climbs = below.components().any(|c| !matches!(c, std::path::Component::Normal(_)));
            prop_assert!(!climbs, "{} leaves its directory", path.display());
        }
    }
}

#[test]
fn defaults_apply_on_every_platform() {
    let paths = XdgPaths::resolve(Path::new("/home/u"), |_| None).unwrap();
    assert_eq!(
        paths.path(Location::ConfigFile),
        Path::new("/home/u/.config/botd/config.toml")
    );
    assert_eq!(
        paths.path(Location::Database),
        Path::new("/home/u/.local/share/botd/postgres")
    );
    assert_eq!(
        paths.path(Location::ServerLock),
        Path::new("/home/u/.local/share/botd/server.lock")
    );
    assert_eq!(
        paths.path(Location::ProcessLedger),
        Path::new("/home/u/.local/state/botd/processes.toml")
    );
    assert_eq!(
        paths.path(Location::Cache),
        Path::new("/home/u/.cache/botd")
    );
    assert_eq!(
        paths.path(Location::Socket),
        Path::new("/home/u/.local/state/botd/run/server.sock")
    );
}

/// botd-mem's socket is where botd-mem puts it: in its own folder under
/// `XDG_RUNTIME_DIR` when that is set and absolute, else under
/// `XDG_STATE_HOME`.
#[test]
fn the_memory_socket_is_where_botd_mem_puts_it() {
    let resolve = |vars: &'static [(&'static str, &'static str)]| {
        XdgPaths::resolve(Path::new("/home/u"), |var| {
            vars.iter()
                .find(|(k, _)| *k == var)
                .map(|(_, v)| OsString::from(v))
        })
        .unwrap()
        .path(Location::MemorySocket)
    };
    assert_eq!(
        resolve(&[]),
        Path::new("/home/u/.local/state/botd-mem/run/memory.sock")
    );
    assert_eq!(
        resolve(&[("XDG_STATE_HOME", "/s"), ("XDG_RUNTIME_DIR", "run")]),
        Path::new("/s/botd-mem/run/memory.sock")
    );
    assert_eq!(
        resolve(&[
            ("XDG_STATE_HOME", "/s"),
            ("XDG_RUNTIME_DIR", "/run/user/501")
        ]),
        Path::new("/run/user/501/botd-mem/memory.sock")
    );
}

#[test]
fn relative_and_empty_variables_are_ignored() {
    let vars = [
        ("XDG_CONFIG_HOME", "relative/dir"),
        ("XDG_DATA_HOME", ""),
        ("XDG_RUNTIME_DIR", "/run/user/501"),
    ];
    let paths = XdgPaths::resolve(Path::new("/home/u"), |var| {
        vars.iter()
            .find(|(k, _)| *k == var)
            .map(|(_, v)| OsString::from(v))
    })
    .unwrap();
    assert_eq!(paths.dir(Dir::Config), Path::new("/home/u/.config/botd"));
    assert_eq!(paths.dir(Dir::Data), Path::new("/home/u/.local/share/botd"));
    assert_eq!(
        paths.path(Location::Socket),
        Path::new("/run/user/501/botd/server.sock")
    );
}

#[test]
fn a_relative_home_is_refused() {
    assert!(XdgPaths::resolve(Path::new("home"), |_| None).is_err());
}

#[test]
fn names_cannot_hold_separators() {
    for bad in ["", "..", "a/b", "A", "a.b", "a b"] {
        assert!(Name::new(bad).is_err(), "{bad:?} was accepted");
    }
    assert!(Name::new("chief-2").is_ok());
}
