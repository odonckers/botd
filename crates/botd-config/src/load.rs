//! Reading files: the schema walk over each document, and the layers in order.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml_edit::{Document, Item, Key, TableLike, Value};

use crate::build::build_project;
use crate::effective::Effective;

use crate::error::{Diagnostic, Error, Origin, Pos, Problem};
use crate::paths::{Location, XdgPaths};
use crate::read::{Links, read_text};
#[allow(clippy::wildcard_imports)]
use crate::schema::*;

/// The kinds of file the schema describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Config,
    Project,
    Bot,
    Preset,
}

impl FileKind {
    pub fn schema(self) -> &'static Node {
        match self {
            Self::Config => &CONFIG,
            Self::Project => &PROJECT,
            Self::Bot => &BOT,
            Self::Preset => &PRESET,
        }
    }

    /// Guesses the kind from a path: `.botd.toml`, a file in an `bots`
    /// or `presets` directory, or else `config.toml`. `None` for a file in a
    /// `workflows` directory, whose format has no schema yet.
    pub fn of_path(path: &Path) -> Option<Self> {
        let parent = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str());
        match (path.file_name().and_then(|n| n.to_str()), parent) {
            (Some(".botd.toml"), _) => Some(Self::Project),
            (_, Some("bots")) => Some(Self::Bot),
            (_, Some("presets")) => Some(Self::Preset),
            (_, Some("workflows")) => None,
            _ => Some(Self::Config),
        }
    }
}

/// A dotted key split into its parts.
pub(crate) type KeyPath = Vec<String>;

/// Writes a key path the way TOML does, quoting parts that need it.
pub(crate) fn dotted(path: &[String]) -> String {
    let parts: Vec<String> = path
        .iter()
        .map(|p| {
            if !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                p.clone()
            } else {
                format!("{p:?}")
            }
        })
        .collect();
    parts.join(".")
}

/// Parses a dotted key such as `keys.threads."script.test"`.
pub(crate) fn parse_key(key: &str) -> Result<KeyPath, Diagnostic> {
    Key::parse(key)
        .map(|keys| keys.iter().map(|k| k.get().to_owned()).collect())
        .map_err(|e| Diagnostic {
            origin: Origin::Argument,
            key: Some(key.to_owned()),
            problem: Problem::Invalid(format!("not a dotted key: {}", e.message())),
        })
}

/// Whether `root` is the schema of `config.toml`. `CONFIG` is a const, so
/// two references to it need not share an address: compare what it holds.
fn is_config(root: &Node) -> bool {
    root.child_names() == CONFIG.child_names()
}

fn legacy_tui_problem(table: &str) -> Option<Problem> {
    let message = match table {
        "keys" => "[keys] was removed in 0.3.0",
        "tui" | "tools" | "notifications" => {
            "moved to botui's config at `~/.config/botui/config.toml`; botd no longer reads it"
        }
        _ => return None,
    };
    Some(Problem::Invalid(message.to_owned()))
}

/// Finds the definition of a leaf key in a schema.
pub(crate) fn resolve(root: &'static Node, path: &[String]) -> Result<&'static KeyDef, Problem> {
    if let Some(problem) = path.first().and_then(|table| legacy_tui_problem(table))
        && is_config(root)
    {
        return Err(problem);
    }
    let unknown = |node: &Node, at: usize| {
        let prefix = &path[..at];
        let suggestion = nearest(&path[at], &node.child_names()).map(|name| {
            let mut full = prefix.to_vec();
            full.push(name.to_owned());
            dotted(&full)
        });
        Problem::UnknownKey { suggestion }
    };
    let mut node = root;
    for (i, part) in path.iter().enumerate() {
        let last = i + 1 == path.len();
        match node {
            Node::Table { .. } => match node.child(part) {
                Some(Child::Leaf(def)) if last => return Ok(def),
                Some(Child::Node(next)) if !last => node = next,
                Some(Child::Leaf(_)) => {
                    let key = dotted(&path[..=i]);
                    let message =
                        format!("is inside the value of `{key}`, which is set and shown whole");
                    return Err(Problem::Invalid(message));
                }
                Some(_) => return Err(Problem::Invalid("names a table, not a key".into())),
                None => return Err(unknown(node, i)),
            },
            Node::Map { names, of, .. } => {
                names.check(part).map_err(Problem::Invalid)?;
                match of {
                    Node::Leaf(def) if last => return Ok(def),
                    Node::Leaf(_) => return Err(unknown(of, i + 1)),
                    _ if last => return Err(Problem::Invalid("names a table, not a key".into())),
                    _ => node = of,
                }
            }
            Node::Leaf(_) => return Err(unknown(node, i)),
        }
    }
    Err(Problem::Invalid("names a table, not a key".into()))
}

/// The candidate closest to `word` by edit distance, if any is close.
fn nearest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let distance = |a: &str, b: &str| {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.chars().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let cur = row[j + 1];
                row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
                prev = cur;
            }
        }
        row[b.len()]
    };
    let limit = (word.chars().count() / 3).max(2);
    candidates
        .iter()
        .map(|c| (distance(word, c), *c))
        .filter(|(d, _)| *d <= limit)
        .min()
        .map(|(_, c)| c)
}

/// A validated value and where it came from. `Debug` leaves the value out,
/// since it may be a secret; [`Effective`] shows values only through
/// [`Setting`](crate::Setting).
#[derive(Clone)]
pub(crate) struct Entry {
    pub value: Value,
    pub origin: Origin,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

pub(crate) type Entries = BTreeMap<KeyPath, Entry>;

/// A validated file: its values and its `[[folders]]` entries.
pub(crate) struct ReadFile {
    pub entries: Entries,
    pub folders: Vec<Folder>,
}

/// A validated `[[folders]]` entry of `config.toml`.
pub(crate) struct Folder {
    /// The folder as written: absolute, or starting with `~/`.
    pub path: String,
    /// The project-scoped values the entry sets.
    pub entries: Entries,
}

/// Validates one TOML document against a schema and returns its values.
pub(crate) fn read_document(
    kind: FileKind,
    path: &Path,
    text: &str,
) -> Result<ReadFile, Vec<Diagnostic>> {
    let pos = |offset: usize| Pos::at(path.to_owned(), text, offset);
    let doc = Document::parse(text).map_err(|e| {
        vec![Diagnostic {
            origin: origin_in(kind, false, pos(e.span().map_or(0, |s| s.start))),
            key: None,
            problem: Problem::Syntax(e.message().trim().to_owned()),
        }]
    })?;
    let mut walk = Walk {
        kind,
        pos: &pos,
        folder: false,
        entries: Entries::new(),
        folders: Vec::new(),
        diagnostics: Vec::new(),
    };
    walk.table(doc.as_table(), kind.schema(), &mut Vec::new(), 0);
    if walk.diagnostics.is_empty() {
        Ok(ReadFile {
            entries: walk.entries,
            folders: walk.folders,
        })
    } else {
        Err(walk.diagnostics)
    }
}

fn origin_in(kind: FileKind, folder: bool, pos: Pos) -> Origin {
    match kind {
        _ if folder => Origin::Folder(pos),
        FileKind::Project => Origin::ProjectFile(pos),
        _ => Origin::ConfigFile(pos),
    }
}

struct Walk<'a> {
    kind: FileKind,
    /// Whether the walk is inside a `[[folders]]` entry of `config.toml`.
    folder: bool,
    pos: &'a dyn Fn(usize) -> Pos,
    entries: Entries,
    folders: Vec<Folder>,
    diagnostics: Vec<Diagnostic>,
}

impl Walk<'_> {
    fn report(&mut self, offset: Option<usize>, path: &[String], problem: Problem) {
        self.diagnostics.push(Diagnostic {
            origin: origin_in(self.kind, self.folder, (self.pos)(offset.unwrap_or(0))),
            key: (!path.is_empty()).then(|| dotted(path)),
            problem,
        });
    }

    fn table(&mut self, table: &dyn TableLike, node: &'static Node, path: &mut KeyPath, at: usize) {
        for (name, item) in table.iter() {
            let key_at = table.key(name).and_then(Key::span).map(|s| s.start);
            let top_level = self.kind == FileKind::Config && !self.folder && path.is_empty();
            if top_level && name == "folders" {
                self.folders(item, key_at);
                continue;
            }
            path.push(name.to_owned());
            match node.child(name) {
                Some(Child::Leaf(def)) => self.leaf(def, item, path, key_at),
                Some(Child::Node(child)) => self.node(child, item, path, key_at),
                None => {
                    let problem = if top_level && let Some(problem) = legacy_tui_problem(name) {
                        problem
                    } else {
                        let suggestion = nearest(name, &node.child_names()).map(|s| {
                            let mut full = path[..path.len() - 1].to_vec();
                            full.push(s.to_owned());
                            dotted(&full)
                        });
                        Problem::UnknownKey { suggestion }
                    };
                    self.report(key_at, path, problem);
                }
            }
            path.pop();
        }
        if let Node::Table { keys, .. } = node {
            for def in keys.iter().filter(|d| d.default == DefaultValue::Required) {
                if !table.contains_key(def.name) {
                    path.push(def.name.to_owned());
                    self.report(Some(at), path, Problem::Missing);
                    path.pop();
                }
            }
        }
    }

    /// The `[[folders]]` entries: each is walked as a table of its own, so
    /// its keys never mix with `config.toml`'s.
    fn folders(&mut self, item: &Item, key_at: Option<usize>) {
        let Some(entries) = item.as_array_of_tables() else {
            let at = item.span().map(|s| s.start).or(key_at);
            let problem = Problem::Invalid("expected an array of tables, `[[folders]]`".into());
            return self.report(at, &["folders".to_owned()], problem);
        };
        for table in entries {
            let at = table.span().map_or(0, |s| s.start);
            let outer = std::mem::take(&mut self.entries);
            self.folder = true;
            self.table(table, &FOLDER, &mut Vec::new(), at);
            let mut own = std::mem::replace(&mut self.entries, outer);
            let Some(path) = own.remove(&vec!["path".to_owned()]) else {
                self.folder = false;
                continue;
            };
            let text = path.value.as_str().unwrap_or_default().to_owned();
            if text == "~" || text.starts_with("~/") || Path::new(&text).is_absolute() {
                self.folders.push(Folder {
                    path: text,
                    entries: own,
                });
            } else {
                let message = "must be an absolute path or start with `~/`".to_owned();
                self.diagnostics.push(Diagnostic {
                    origin: path.origin,
                    key: Some("path".to_owned()),
                    problem: Problem::Invalid(message),
                });
            }
            self.folder = false;
        }
    }

    fn node(
        &mut self,
        node: &'static Node,
        item: &Item,
        path: &mut KeyPath,
        key_at: Option<usize>,
    ) {
        if let Node::Leaf(def) = node {
            return self.leaf(def, item, path, key_at);
        }
        let Some(table) = item.as_table_like() else {
            return self.report(
                item.span().map(|s| s.start),
                path,
                Problem::Invalid("expected a table".into()),
            );
        };
        let at = item
            .span()
            .or_else(|| key_at.map(|k| k..k))
            .map_or(0, |s| s.start);
        match node {
            Node::Map { names, of, .. } => {
                for (name, child) in table.iter() {
                    let child_at = table.key(name).and_then(Key::span).map(|s| s.start);
                    path.push(name.to_owned());
                    match names.check(name) {
                        Ok(()) => {
                            self.node(of, child, path, child_at);
                        }
                        Err(e) => self.report(child_at, path, Problem::Invalid(e)),
                    }
                    path.pop();
                }
            }
            _ => self.table(table, node, path, at),
        }
    }

    fn leaf(&mut self, def: &KeyDef, item: &Item, path: &[String], key_at: Option<usize>) {
        let value_at = item.span().map(|s| s.start).or(key_at);
        let Ok(value) = item.clone().into_value() else {
            return self.report(
                value_at,
                path,
                Problem::Invalid(format!("expected {}", def.kind.type_name())),
            );
        };
        if let Err(e) = def.kind.check(&value) {
            return self.report(value_at, path, Problem::Invalid(e));
        }
        if (self.kind == FileKind::Project || self.folder) && def.scope != Scope::Project {
            return self.report(key_at, path, Problem::NotProjectScoped);
        }
        let origin = origin_in(self.kind, self.folder, (self.pos)(key_at.unwrap_or(0)));
        self.entries.insert(path.to_vec(), Entry { value, origin });
    }
}

/// Where the layers come from.
#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub paths: &'a XdgPaths,
    /// The root of the project whose `.botd.toml` applies, if any.
    pub project_root: Option<&'a Path>,
    /// The process environment. Only `BOTD_*` variables are read.
    pub env: &'a [(String, String)],
    /// `-c key=value` flags, in order.
    pub flags: &'a [String],
}

/// The entries whose folder holds the project, widest first. Folders are
/// compared by path components on the project's canonical root, so `~/work`
/// holds `~/work/x` and not `~/workshop`. Entries for the same folder keep
/// their order in the file.
fn folders_holding(sources: &Sources<'_>, folders: Vec<Folder>) -> Vec<Folder> {
    let Some(root) = sources.project_root else {
        return Vec::new();
    };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let mut held: Vec<(PathBuf, Folder)> = folders
        .into_iter()
        .filter_map(|folder| {
            let path = match folder.path.strip_prefix('~') {
                Some(rest) => sources.paths.home().join(rest.trim_start_matches('/')),
                None => PathBuf::from(&folder.path),
            };
            let path = path.canonicalize().unwrap_or(path);
            root.starts_with(&path).then_some((path, folder))
        })
        .collect();
    held.sort_by_key(|(path, _)| path.components().count());
    held.into_iter().map(|(_, folder)| folder).collect()
}

/// Loads the effective configuration: defaults, `config.toml`, the
/// `[[folders]]` entries that hold the project from the widest to the
/// narrowest, the project's `.botd.toml` (project-scoped keys only), `BOTD_*`
/// variables, then flags.
///
/// A problem in a `[[folders]]` entry fails the load, like any other problem
/// in `config.toml`.
///
/// A problem in the project file does not fail the load: the whole project
/// file is ignored and the problem is kept in [`Effective::project_rejected`].
/// That includes a cross-key rule that only the project's overrides break,
/// and a file that cannot be read: a symbolic link, anything but a regular
/// file, a file over [`MAX_FILE_BYTES`](crate::MAX_FILE_BYTES), or text that
/// is not UTF-8.
pub fn load(sources: &Sources<'_>) -> Result<Effective, Error> {
    let config_path = sources.paths.path(Location::ConfigFile);
    let config_text = read_text(&config_path, Links::Follow).map_err(Error::io(&config_path))?;
    let (config, folders) = match config_text {
        Some(text) => {
            let doc =
                read_document(FileKind::Config, &config_path, &text).map_err(Error::Invalid)?;
            (doc.entries, doc.folders)
        }
        None => (Entries::new(), Vec::new()),
    };
    let folders = folders_holding(sources, folders);

    let mut project = None;
    let mut project_rejected = Vec::new();
    if let Some(root) = sources.project_root {
        let path = root.join(".botd.toml");
        let text = read_text(&path, Links::Refuse).map_err(|e| {
            vec![Diagnostic {
                origin: Origin::ProjectFile(Pos::at(path.clone(), "", 0)),
                key: None,
                problem: Problem::Unreadable(e.to_string()),
            }]
        });
        match text.and_then(|text| {
            let Some(text) = text else { return Ok(None) };
            let entries = read_document(FileKind::Project, &path, &text)?.entries;
            let settings = build_project(&entries)?;
            Ok(Some((entries, settings)))
        }) {
            Ok(read) => project = read,
            Err(diagnostics) => project_rejected = diagnostics,
        }
    }

    let mut later = Entries::new();
    let mut problems = Vec::new();
    for (path, entry) in env_entries(sources.env)
        .into_iter()
        .chain(flag_entries(sources.flags))
    {
        match entry {
            Ok(entry) => {
                later.insert(path, entry);
            }
            Err(d) => problems.push(d),
        }
    }
    if !problems.is_empty() {
        return Err(Error::Invalid(problems));
    }

    let layered = |overrides: Option<&Entries>| {
        let mut entries = config.clone();
        for folder in &folders {
            entries.extend(folder.entries.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Some(overrides) = overrides {
            let overrides = overrides
                .iter()
                .filter(|(k, _)| k[0] != "scripts" && k[0] != "worktree");
            entries.extend(overrides.map(|(k, v)| (k.clone(), v.clone())));
        }
        entries.extend(later.clone());
        entries
    };
    let Some((overrides, settings)) = project else {
        return Effective::build(layered(None), None, project_rejected).map_err(Error::Invalid);
    };
    match Effective::build(layered(Some(&overrides)), Some(settings), Vec::new()) {
        Ok(effective) => Ok(effective),
        Err(with_project) => {
            Effective::build(layered(None), None, with_project).map_err(Error::Invalid)
        }
    }
}

type LayerEntry = (KeyPath, Result<Entry, Diagnostic>);

/// Tables a `BOTD_<TABLE>_<KEY>` variable can name: those that are not maps.
fn env_entries(env: &[(String, String)]) -> Vec<LayerEntry> {
    let Node::Table { tables, .. } = &CONFIG else {
        return Vec::new();
    };
    let mut vars: Vec<_> = env.iter().filter(|(k, _)| k.starts_with("BOTD_")).collect();
    vars.sort();
    let mut out = Vec::new();
    for (var, text) in vars {
        let rest = &var["BOTD_".len()..];
        let Some((table, node)) = tables.iter().find(|(name, _)| {
            rest.strip_prefix(&name.to_ascii_uppercase())
                .is_some_and(|r| r.starts_with('_'))
        }) else {
            continue;
        };
        let key = rest[table.len() + 1..].to_ascii_lowercase();
        let path = vec![(*table).to_owned(), key];
        let diagnostic = |problem| Diagnostic {
            origin: Origin::Env(var.clone()),
            key: Some(dotted(&path)),
            problem,
        };
        let entry = match node {
            Node::Table { .. } => resolve(&CONFIG, &path).map_err(diagnostic).and_then(|def| {
                def.kind
                    .parse_text(text)
                    .map_err(|e| diagnostic(Problem::Invalid(e)))
            }),
            _ => Err(diagnostic(Problem::Invalid(format!(
                "`[{table}.<name>]` keys cannot be set from the environment"
            )))),
        };
        out.push((
            path.clone(),
            entry.map(|value| Entry {
                value,
                origin: Origin::Env(var.clone()),
            }),
        ));
    }
    out
}

fn flag_entries(flags: &[String]) -> Vec<LayerEntry> {
    flags
        .iter()
        .map(|flag| {
            let origin = Origin::flag(flag);
            let Some((key, text)) = flag.split_once('=') else {
                let d = Diagnostic {
                    origin,
                    key: None,
                    problem: Problem::Invalid("expected `key=value`".into()),
                };
                return (Vec::new(), Err(d));
            };
            let path = match parse_key(key.trim()) {
                Ok(path) => path,
                Err(d) => return (Vec::new(), Err(Diagnostic { origin, ..d })),
            };
            let diagnostic = |problem| Diagnostic {
                origin: origin.clone(),
                key: Some(dotted(&path)),
                problem,
            };
            let entry = resolve(&CONFIG, &path)
                .map_err(diagnostic)
                .and_then(|def| {
                    def.kind
                        .parse_text(text)
                        .map_err(|e| diagnostic(Problem::Invalid(e)))
                })
                .map(|value| Entry {
                    value,
                    origin: origin.clone(),
                });
            (path, entry)
        })
        .collect()
}

/// The project root for a directory: the nearest ancestor holding `.git`.
pub fn project_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}
