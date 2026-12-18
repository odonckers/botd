//! Building the typed configuration from validated values.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use toml_edit::Value;

use crate::error::{Diagnostic, Error, Origin, Problem};
use crate::load::{Entries, FileKind, KeyPath, dotted, read_document};
use crate::read::{Links, read_text};
#[allow(clippy::wildcard_imports)]
use crate::schema::*;
use crate::value::{
    Api, CommitStyle, ConfigValue, Driver, EnvName, HttpUrl, KeyBinding, Name, Route, Routes,
};

/// A provider instance with its driver and binary resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderInstance {
    pub driver: Driver,
    /// The program to run. Empty for an `api` instance, which runs none.
    pub binary: String,
    /// The wire format of an `api` instance, and where it sends requests.
    pub api: Option<ApiEndpoint>,
    pub settings: Provider,
}

/// Where an `api` instance sends its requests, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiEndpoint {
    pub api: Api,
    /// Without a trailing slash.
    pub base_url: String,
}

/// A host with its routes resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct HostEntry {
    pub routes: Vec<Route>,
    pub settings: Host,
}

/// The typed configuration a process runs with.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub server: Server,
    pub store: Store,
    pub threads: Threads,
    pub worktrees: Worktrees,
    pub git: Git,
    /// Always holds `claude` and `codex`. Holds `mistral` and
    /// `mistral-api` only when their tables are written.
    pub providers: BTreeMap<String, ProviderInstance>,
    /// Always holds `local`.
    pub hosts: BTreeMap<String, HostEntry>,
    pub tui: Tui,
    /// Bindings by context, then action. Holds only bindings the user set.
    pub keys: BTreeMap<String, BTreeMap<String, KeyBinding>>,
    pub notifications: Notifications,
    pub schedule: Schedule,
    pub bots: Bots,
    pub ask: Ask,
    pub memory: Memory,
    pub botmemd: Botmemd,
}

/// What a project's `.botd.toml` adds beyond overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSettings {
    pub scripts: BTreeMap<Name, Script>,
    pub worktree: WorktreeSetup,
}

/// Reads the values under `prefix` for a table's `build`.
fn under<'a>(entries: &'a Entries, prefix: &[&str]) -> impl Fn(&str) -> Option<&'a Value> + 'a {
    let prefix: KeyPath = prefix.iter().map(|s| (*s).to_owned()).collect();
    move |key| {
        let mut path = prefix.clone();
        path.push(key.to_owned());
        entries.get(&path).map(|e| &e.value)
    }
}

/// Builds a fixed table such as `[server]` from its values.
fn fixed<T>(
    entries: &Entries,
    table: &str,
    build: fn(Lookup<'_, '_>) -> Result<T, BuildError>,
) -> Result<T, Vec<Diagnostic>> {
    build(&under(entries, &[table])).map_err(|e| vec![build_error(entries, &[table], e)])
}

/// The names of the entries of a map table, such as the instances under `providers`.
fn names_in<'a>(entries: &'a Entries, table: &str) -> BTreeSet<&'a str> {
    entries
        .keys()
        .filter(|k| k[0] == table && k.len() > 1)
        .map(|k| k[1].as_str())
        .collect()
}

/// Where the first value under `prefix` came from, to place a cross-key error.
fn origin_under(entries: &Entries, prefix: &[&str]) -> Origin {
    entries
        .iter()
        .find(|(k, _)| k.len() >= prefix.len() && k.iter().zip(prefix).all(|(a, b)| a == b))
        .map_or(Origin::Default, |(_, e)| e.origin.clone())
}

fn build_error(entries: &Entries, prefix: &[&str], (key, message): BuildError) -> Diagnostic {
    let mut path: Vec<&str> = prefix.to_vec();
    path.push(key);
    let owned: KeyPath = path.iter().map(|s| (*s).to_owned()).collect();
    Diagnostic {
        origin: entries
            .get(&owned)
            .map_or_else(|| origin_under(entries, prefix), |e| e.origin.clone()),
        key: Some(dotted(&owned)),
        problem: Problem::Invalid(message),
    }
}

/// Collects cross-key problems while the typed config is built.
struct Conflicts<'a> {
    entries: &'a Entries,
    problems: Vec<Diagnostic>,
}

impl Conflicts<'_> {
    fn report(&mut self, prefix: &[&str], key: &str, message: String) {
        let mut path: KeyPath = prefix.iter().map(|s| (*s).to_owned()).collect();
        path.push(key.to_owned());
        let origin = self
            .entries
            .get(&path)
            .map_or_else(|| origin_under(self.entries, prefix), |e| e.origin.clone());
        self.problems.push(Diagnostic {
            origin,
            key: Some(dotted(&path)),
            problem: Problem::Conflict(message),
        });
    }
}

/// The variables Claude Code reads a plan's token from. botd never handles
/// a plan's token, so no table may pass one: a plan signs in through
/// `claude` itself.
const PLAN_TOKENS: [&str; 3] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
];

fn plan_token_refused(name: &str) -> String {
    format!(
        "may not pass `{name}`: botd never handles a Claude plan's token. Sign in with `claude` itself, or use an API key (see \"Using your Claude plan\" in the docs)"
    )
}

/// The instances botd knows by name: each needs no `driver`, and has a default
/// binary. A `driver` of another kind on one of these names gets that driver's
/// own default binary.
///
/// `claude` and `codex` exist with no configuration. `mistral` and `pi` exist
/// only when the user writes their table, because starting the agent to ask
/// what it can do takes time and a user who never configured it did not ask
/// for that.
const BUILTIN_INSTANCES: [(&str, Driver, &str); 5] = [
    ("claude", Driver::Claude, "claude"),
    ("codex", Driver::Codex, "codex"),
    ("pi", Driver::Pi, "pi"),
    ("mistral", Driver::Acp, "vibe-acp"),
    ("mistral-api", Driver::Api, ""),
];

/// What an `api` instance's `api` and `base_url` default to.
const fn default_base_url(api: Api) -> &'static str {
    match api {
        Api::Mistral => "https://api.mistral.ai/v1",
        Api::Openai => "https://api.openai.com/v1",
    }
}

fn build_providers(
    c: &mut Conflicts<'_>,
) -> Result<BTreeMap<String, ProviderInstance>, Vec<Diagnostic>> {
    let mut providers = BTreeMap::new();
    for name in names_in(c.entries, "providers")
        .into_iter()
        .chain(["claude", "codex"])
    {
        if providers.contains_key(name) {
            continue;
        }
        let prefix = ["providers", name];
        let settings = Provider::build(&under(c.entries, &prefix))
            .map_err(|e| vec![build_error(c.entries, &prefix, e)])?;
        let builtin = BUILTIN_INSTANCES.iter().find(|(n, _, _)| *n == name);
        let Some(driver) = settings.driver.or(builtin.map(|(_, driver, _)| *driver)) else {
            let message = "is required for an instance not named `claude`, `codex`, `pi`, `mistral` or `mistral-api`";
            c.report(&prefix, "driver", message.into());
            continue;
        };
        let named = [
            (
                "env",
                settings.env.keys().map(String::as_str).collect::<Vec<_>>(),
            ),
            (
                "inherit_env",
                settings.inherit_env.iter().map(EnvName::as_str).collect(),
            ),
            (
                "env_files",
                settings.env_files.keys().map(String::as_str).collect(),
            ),
        ];
        for (key, names) in named {
            if let Some(token) = names.into_iter().find(|n| PLAN_TOKENS.contains(n)) {
                c.report(&prefix, key, plan_token_refused(token));
            }
        }
        let default_binary = builtin.filter(|(_, builtin_driver, _)| *builtin_driver == driver);
        let api = if driver == Driver::Api {
            let Some(api) = settings
                .api
                .or_else(|| default_binary.map(|_| Api::Mistral))
            else {
                let message = "is required for an `api` instance not named `mistral-api`: botd cannot guess the wire format";
                c.report(&prefix, "api", message.into());
                continue;
            };
            let base_url = settings
                .base_url
                .as_ref()
                .map_or(default_base_url(api), HttpUrl::as_str);
            Some(ApiEndpoint {
                api,
                base_url: base_url.trim_end_matches('/').to_owned(),
            })
        } else {
            None
        };
        if driver == Driver::Acp && settings.binary.is_none() && default_binary.is_none() {
            let message = "is required for an `acp` instance not named `mistral`: botd cannot guess which agent to run";
            c.report(&prefix, "binary", message.into());
            continue;
        }
        let binary = settings.binary.clone().unwrap_or_else(|| {
            if driver == Driver::Api {
                return String::new();
            }
            default_binary
                .map_or(driver.as_str(), |(_, _, binary)| binary)
                .to_owned()
        });
        let instance = ProviderInstance {
            driver,
            binary,
            api,
            settings,
        };
        providers.insert(name.to_owned(), instance);
    }
    Ok(providers)
}

fn build_hosts(c: &mut Conflicts<'_>) -> Result<BTreeMap<String, HostEntry>, Vec<Diagnostic>> {
    let mut hosts = BTreeMap::new();
    for name in names_in(c.entries, "hosts").into_iter().chain(["local"]) {
        let prefix = ["hosts", name];
        let settings = Host::build(&under(c.entries, &prefix))
            .map_err(|e| vec![build_error(c.entries, &prefix, e)])?;
        let routes = match (&settings.routes, name) {
            (Some(Routes(routes)), _) if !routes.is_empty() => routes.clone(),
            (_, "local") => vec![Route::Socket { path: None }],
            _ => {
                let message = "a host other than `local` needs at least one route";
                c.report(&prefix, "routes", message.into());
                continue;
            }
        };
        hosts.insert(name.to_owned(), HostEntry { routes, settings });
    }
    let defaults: Vec<&String> = hosts
        .iter()
        .filter(|(_, h)| h.settings.default)
        .map(|(n, _)| n)
        .collect();
    if let [first, second, ..] = defaults[..] {
        let message = format!("`hosts.{first}` is already the default host");
        c.report(&["hosts", second], "default", message);
    }
    Ok(hosts)
}

type Bindings = BTreeMap<String, BTreeMap<String, KeyBinding>>;

fn build_keys(c: &mut Conflicts<'_>) -> Result<Bindings, Vec<Diagnostic>> {
    let mut keys = Bindings::new();
    for (path, entry) in c.entries.iter().filter(|(k, _)| k[0] == "keys") {
        let binding = <KeyBinding as ConfigValue>::parse(&entry.value).map_err(|e| {
            let key = Some(dotted(path));
            vec![Diagnostic {
                origin: entry.origin.clone(),
                key,
                problem: Problem::Invalid(e),
            }]
        })?;
        keys.entry(path[1].clone())
            .or_default()
            .insert(path[2].clone(), binding);
    }
    for (context, actions) in &keys {
        let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
        for (action, binding) in actions {
            for key in &binding.0 {
                if let Some(other) = seen.insert(key, action) {
                    let message = format!("`{key}` is also bound to `{other}`");
                    c.report(&["keys", context], action, message);
                }
            }
        }
    }
    Ok(keys)
}

pub(crate) fn build_config(entries: &Entries) -> Result<Config, Vec<Diagnostic>> {
    let mut c = Conflicts {
        entries,
        problems: Vec::new(),
    };
    let config = Config {
        server: fixed(entries, "server", Server::build)?,
        store: fixed(entries, "store", Store::build)?,
        threads: fixed(entries, "threads", Threads::build)?,
        worktrees: fixed(entries, "worktrees", Worktrees::build)?,
        git: fixed(entries, "git", Git::build)?,
        providers: build_providers(&mut c)?,
        hosts: build_hosts(&mut c)?,
        tui: fixed(entries, "tui", Tui::build)?,
        keys: build_keys(&mut c)?,
        notifications: fixed(entries, "notifications", Notifications::build)?,
        schedule: fixed(entries, "schedule", Schedule::build)?,
        bots: fixed(entries, "bots", Bots::build)?,
        ask: fixed(entries, "ask", Ask::build)?,
        memory: fixed(entries, "memory", Memory::build)?,
        botmemd: fixed(entries, "botmemd", Botmemd::build)?,
    };
    if config.git.commit_style == CommitStyle::Custom
        && config.git.commit_instructions.trim().is_empty()
    {
        let message = "is required when `git.commit_style` is `custom`";
        c.report(&["git"], "commit_instructions", message.into());
    }
    if c.problems.is_empty() {
        Ok(config)
    } else {
        Err(c.problems)
    }
}

pub(crate) fn build_project(entries: &Entries) -> Result<ProjectSettings, Vec<Diagnostic>> {
    let mut scripts = BTreeMap::new();
    for name in names_in(entries, "scripts") {
        let prefix = ["scripts", name];
        let script = Script::build(&under(entries, &prefix))
            .map_err(|e| vec![build_error(entries, &prefix, e)])?;
        let name = Name::new(name).map_err(|e| vec![build_error(entries, &prefix, ("", e))])?;
        scripts.insert(name, script);
    }
    let worktree = fixed(entries, "worktree", WorktreeSetup::build)?;
    Ok(ProjectSettings { scripts, worktree })
}

/// Validates a file's text without loading anything else.
pub fn check_text(kind: FileKind, path: &Path, text: &str) -> Result<(), Vec<Diagnostic>> {
    let entries = read_document(kind, path, text)?.entries;
    match kind {
        FileKind::Config => build_config(&entries).map(drop),
        FileKind::Project => {
            build_project(&entries)?;
            let overrides = entries
                .into_iter()
                .filter(|(k, _)| k[0] != "scripts" && k[0] != "worktree")
                .collect();
            build_config(&overrides).map(drop)
        }
        FileKind::Bot => BotDocument::parse(path, text).map(drop),
        FileKind::Profile => ProfileFile::parse(path, text).map(drop),
    }
}

/// Validates a file, guessing its kind from its path. See [`FileKind::of_path`].
pub fn check_file(path: &Path) -> Result<(), Error> {
    let Some(kind) = FileKind::of_path(path) else {
        let message = format!(
            "`{}` is a workflow file; workflow files have no schema yet, so botd cannot check them",
            path.display()
        );
        return Err(Error::Invalid(vec![Diagnostic {
            origin: Origin::Argument,
            key: None,
            problem: Problem::Invalid(message),
        }]));
    };
    let text = read_text(path, Links::Follow)
        .map_err(Error::io(path))?
        .ok_or_else(|| Error::io(path)(io::ErrorKind::NotFound.into()))?;
    check_text(kind, path, &text).map_err(Error::Invalid)
}

fn parse_root<T>(
    kind: FileKind,
    path: &Path,
    text: &str,
    build: fn(Lookup<'_, '_>) -> Result<T, BuildError>,
) -> Result<T, Vec<Diagnostic>> {
    let entries = read_document(kind, path, text)?.entries;
    build(&under(&entries, &[])).map_err(|e| vec![build_error(&entries, &[], e)])
}

/// A bot file: its own keys and its `[access]` table.
#[derive(Debug, Clone, PartialEq)]
pub struct BotDocument {
    pub file: BotFile,
    pub access: Access,
}

impl BotDocument {
    pub fn parse(path: &Path, text: &str) -> Result<Self, Vec<Diagnostic>> {
        let entries = read_document(FileKind::Bot, path, text)?.entries;
        let file = BotFile::build(&under(&entries, &[]))
            .map_err(|e| vec![build_error(&entries, &[], e)])?;
        let access = fixed(&entries, "access", Access::build)?;
        Ok(Self { file, access })
    }
}

impl ProfileFile {
    pub fn parse(path: &Path, text: &str) -> Result<Self, Vec<Diagnostic>> {
        parse_root(FileKind::Profile, path, text, Self::build)
    }
}
