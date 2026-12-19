//! The schema as data: JSON Schema for editors, and the reference tables of
//! the configuration page, `docs/configuration.md`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use toml_edit::Value;

use crate::load::FileKind;
use crate::paths::{Dir, Location};
use crate::schema::{Access, Applies, BotFile, DefaultValue, FOLDER, KeyDef, Node, PROJECT, Scope};
use crate::value::{
    Kind, KindedTable, NOTIFIERS, ROUTES, StrRule, TableKey, format_duration, format_size,
};

// ---- JSON Schema ------------------------------------------------------------

enum Json {
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

fn obj(fields: impl IntoIterator<Item = (&'static str, Json)>) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn s(text: &str) -> Json {
    Json::Str(text.to_owned())
}

impl Json {
    fn write(&self, out: &mut String, indent: usize) {
        let pad = |n| "  ".repeat(n);
        match self {
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Num(n) => out.push_str(n),
            Self::Str(text) => {
                out.push('"');
                for c in text.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        c if c.is_control() => {
                            let _ = write!(out, "\\u{:04x}", u32::from(c));
                        }
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            Self::Arr(items) if items.is_empty() => out.push_str("[]"),
            Self::Obj(fields) if fields.is_empty() => out.push_str("{}"),
            Self::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    item.write(out, indent + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(indent));
                out.push(']');
            }
            Self::Obj(fields) => {
                out.push_str("{\n");
                for (i, (key, value)) in fields.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    Self::Str(key.clone()).write(out, indent + 1);
                    out.push_str(": ");
                    value.write(out, indent + 1);
                    out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(indent));
                out.push('}');
            }
        }
    }
}

fn toml_to_json(value: &Value) -> Json {
    match value {
        Value::String(v) => s(v.value()),
        Value::Integer(v) => Json::Num(v.value().to_string()),
        Value::Float(v) => Json::Num(v.value().to_string()),
        Value::Boolean(v) => Json::Bool(*v.value()),
        Value::Datetime(v) => s(&v.value().to_string()),
        Value::Array(a) => Json::Arr(a.iter().map(toml_to_json).collect()),
        Value::InlineTable(t) => Json::Obj(
            t.iter()
                .map(|(k, v)| (k.to_owned(), toml_to_json(v)))
                .collect(),
        ),
    }
}

fn string_schema(rule: StrRule) -> Json {
    let pattern = match rule {
        StrRule::Any => None,
        StrRule::Secret => return obj([("type", s("string")), ("writeOnly", Json::Bool(true))]),
        StrRule::OneOf(values) => {
            return obj([
                ("type", s("string")),
                ("enum", Json::Arr(values.iter().map(|v| s(v)).collect())),
            ]);
        }
        StrRule::Duration { .. } => Some("^[0-9]+[smhd]$"),
        StrRule::DurationOrEmpty { .. } => Some("^([0-9]+[smhd])?$"),
        StrRule::Size { .. } => Some("^[0-9]+(B|KiB|MiB|GiB)$"),
        StrRule::HostPort => Some("^.+:[0-9]+$"),
        StrRule::ModelRef => Some("^([^/]+/.+)?$"),
        StrRule::EnvName => Some("^[A-Za-z_][A-Za-z0-9_]*$"),
        StrRule::CredentialPath => Some("^(/|~/)"),
        StrRule::PathOrEmpty => Some("^((/|~/).*)?$"),
        StrRule::HttpUrl => Some("^https?://.+$"),
        StrRule::MemoryServer => Some("^(botd-mem|off|/.*|~/.*|https?://.+)$"),
        StrRule::DatabaseUrl => Some("^(managed|postgres(ql)?://.+)$"),
        StrRule::NameOrEmpty => Some("^[a-z0-9-]*$"),
        StrRule::Name => Some("^[a-z0-9-]+$"),
        StrRule::Uuid => Some("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"),
    };
    let mut fields = vec![("type", s("string"))];
    fields.extend(pattern.map(|p| ("pattern", s(p))));
    if let Some((min, max)) = duration_bounds(rule) {
        fields.push(("x-botd-minimum", s(&format_duration(min))));
        fields.push(("x-botd-maximum", s(&format_duration(max))));
    }
    if let StrRule::Size { min, max } = rule {
        fields.push(("x-botd-minimum", s(&format_size(min))));
        fields.push(("x-botd-maximum", s(&format_size(max))));
    }
    obj(fields)
}

/// The bounds of a duration, in seconds.
fn duration_bounds(rule: StrRule) -> Option<(u64, u64)> {
    match rule {
        StrRule::Duration { min, max } | StrRule::DurationOrEmpty { min, max } => Some((min, max)),
        _ => None,
    }
}

fn kind_schema(kind: Kind) -> Json {
    match kind {
        Kind::Bool => obj([("type", s("boolean"))]),
        Kind::Integer { min, max } => obj([
            ("type", s("integer")),
            ("minimum", Json::Num(min.to_string())),
            ("maximum", Json::Num(max.to_string())),
        ]),
        Kind::Str(rule) => string_schema(rule),
        Kind::List(rule) => obj([("type", s("array")), ("items", string_schema(rule))]),
        Kind::Map(rule) => obj([
            ("type", s("object")),
            ("additionalProperties", string_schema(rule)),
        ]),
        Kind::Options => obj([
            ("type", s("object")),
            (
                "additionalProperties",
                obj([(
                    "type",
                    Json::Arr(vec![s("string"), s("number"), s("boolean")]),
                )]),
            ),
        ]),
        Kind::Table(table) => {
            let properties = table.keys.iter().map(|key| {
                let mut field = kind_schema(key.kind);
                if let Json::Obj(f) = &mut field {
                    f.push(("description".into(), s(key.doc)));
                }
                (key.name.to_owned(), field)
            });
            obj([
                ("type", s("array")),
                (
                    "items",
                    obj([
                        ("type", s("object")),
                        ("properties", Json::Obj(properties.collect())),
                        ("required", Json::Arr(vec![s("kind")])),
                        ("additionalProperties", Json::Bool(false)),
                    ]),
                ),
            ])
        }
        Kind::Binding => obj([(
            "oneOf",
            Json::Arr(vec![
                obj([("type", s("string"))]),
                kind_schema(Kind::List(StrRule::Any)),
            ]),
        )]),
    }
}

fn key_schema(def: &KeyDef) -> Json {
    let Json::Obj(mut fields) = kind_schema(def.kind) else {
        unreachable!("kind schemas are objects")
    };
    let mut add = |k: &str, v: Json| fields.push((k.to_owned(), v));
    add("description", s(&def.description()));
    if let DefaultValue::Toml(toml) = def.default
        && let Ok(value) = toml.parse::<Value>()
    {
        add("default", toml_to_json(&value));
    }
    add("x-botd-applies", s(applies(def)));
    add(
        "x-botd-project-scoped",
        Json::Bool(def.scope == Scope::Project),
    );
    if def.names_credential {
        add("x-botd-names-credential", Json::Bool(true));
    }
    if def.kind.holds_secrets() {
        add("x-botd-secret-values", Json::Bool(true));
    }
    Json::Obj(fields)
}

fn node_schema(node: &Node) -> Json {
    match node {
        Node::Leaf(def) => key_schema(def),
        Node::Map { of, .. } => obj([
            ("type", s("object")),
            ("additionalProperties", node_schema(of)),
        ]),
        Node::Table {
            keys,
            tables,
            extends,
        } => {
            let mut properties: Vec<(String, Json)> = Vec::new();
            let mut required = Vec::new();
            if let Some(Json::Obj(fields)) = extends.map(node_schema)
                && let Some((_, Json::Obj(inherited))) =
                    fields.into_iter().find(|(k, _)| k == "properties")
            {
                properties.extend(inherited);
            }
            for def in *keys {
                properties.push((def.name.to_owned(), key_schema(def)));
                if def.default == DefaultValue::Required {
                    required.push(s(def.name));
                }
            }
            properties.extend(
                tables
                    .iter()
                    .map(|(name, node)| ((*name).to_owned(), node_schema(node))),
            );
            let mut fields = vec![("type", s("object")), ("properties", Json::Obj(properties))];
            if !required.is_empty() {
                fields.push(("required", Json::Arr(required)));
            }
            fields.push(("additionalProperties", Json::Bool(false)));
            obj(fields)
        }
    }
}

/// The JSON Schema of a kind of file, for editor completion.
pub fn json_schema(kind: FileKind) -> String {
    let title = match kind {
        FileKind::Config => "botd config.toml",
        FileKind::Project => "botd project file .botd.toml",
        FileKind::Bot => "botd bot file",
        FileKind::Preset => "botd preset file",
    };
    let Json::Obj(mut fields) = node_schema(kind.schema()) else {
        unreachable!("file schemas are objects")
    };
    if kind == FileKind::Config {
        let mut items = node_schema(&FOLDER);
        // Only the tables that hold project-scoped keys, as `.botd.toml` has.
        if let Json::Obj(fields) = &mut items
            && let Some((_, Json::Obj(properties))) =
                fields.iter_mut().find(|(k, _)| k == "properties")
        {
            properties.retain(|(name, _)| {
                ["path", "threads", "worktrees", "git"].contains(&name.as_str())
            });
        }
        let folders = obj([("type", s("array")), ("items", items)]);
        if let Some((_, Json::Obj(properties))) = fields.iter_mut().find(|(k, _)| k == "properties")
        {
            properties.push(("folders".to_owned(), folders));
        }
    }
    let mut all = vec![
        (
            "$schema".to_owned(),
            s("https://json-schema.org/draft/2020-12/schema"),
        ),
        ("title".to_owned(), s(title)),
    ];
    all.extend(fields);
    let mut out = String::new();
    Json::Obj(all).write(&mut out, 0);
    out.push('\n');
    out
}

// ---- Reference tables ---------------------------------------------------------

fn applies(def: &KeyDef) -> &'static str {
    match def.applies {
        Applies::Boot => "boot",
        Applies::Live => "live",
    }
}

fn code(text: &str) -> String {
    format!("`{text}`")
}

/// Escapes what Markdown reads as an HTML tag outside code spans.
fn prose(text: &str) -> String {
    text.split('`')
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 1 {
                part.to_owned()
            } else {
                part.replace('<', "\\<")
            }
        })
        .collect::<Vec<_>>()
        .join("`")
}

/// A Markdown table, padded so a Markdown formatter leaves it as it is.
fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let cells: Vec<Vec<String>> = std::iter::once(header.iter().map(|h| (*h).to_owned()).collect())
        .chain(rows.iter().cloned())
        .map(|row: Vec<String>| row.into_iter().map(|c| c.replace('|', "\\|")).collect())
        .collect();
    let widths: Vec<usize> = (0..header.len())
        .map(|i| {
            cells
                .iter()
                .map(|r| r[i].chars().count())
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();
    let line = |row: &[String]| {
        let padded: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(c, w)| format!("{c}{}", " ".repeat(w - c.chars().count())))
            .collect();
        format!("| {} |", padded.join(" | "))
    };
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    let mut lines = vec![line(&cells[0]), line(&rule)];
    lines.extend(cells[1..].iter().map(|r| line(r)));
    lines.join("\n")
}

fn default_cell(def: &KeyDef) -> String {
    match def.default {
        DefaultValue::Toml(toml) => code(toml),
        DefaultValue::Described(text) => prose(text),
        DefaultValue::Required => "required".into(),
    }
}

fn meaning(def: &KeyDef) -> String {
    let mut text = def.description();
    if let Kind::Str(rule) = def.kind
        && let Some((min, max)) = duration_bounds(rule)
    {
        let (min, max) = (format_duration(min), format_duration(max));
        let _ = write!(text, " From `{min}` to `{max}`.");
    }
    if let Kind::Str(StrRule::Size { min, max }) = def.kind {
        let (min, max) = (format_size(min), format_size(max));
        let _ = write!(text, " From `{min}` to `{max}`.");
    }
    if def.names_credential {
        text.push_str(
            " Names a credential: holds a file path or a variable name, never the credential itself.",
        );
    }
    if def.kind.holds_secrets() {
        text.push_str(
            " Its values are secret: botd shows the names and redacts every value, in `bot config` output, in logs and on the wire.",
        );
    }
    if let Some(note) = def.agent.note() {
        text.push(' ');
        text.push_str(&note);
    }
    prose(&text)
}

fn config_table(name: &str, node: &'static Node) -> String {
    let rows: Vec<Vec<String>> = node
        .keys()
        .into_iter()
        .map(|(path, def)| {
            let key = match node {
                Node::Map {
                    of: Node::Table { .. },
                    ..
                }
                | Node::Table { .. } => def.name.to_owned(),
                _ => format!("{name}.{path}"),
            };
            let project = if def.scope == Scope::Project {
                "yes"
            } else {
                "no"
            };
            vec![
                code(&key),
                def.kind.type_name().into(),
                default_cell(def),
                applies(def).into(),
                project.into(),
                meaning(def),
            ]
        })
        .collect();
    table(
        &[
            "Key",
            "Type",
            "Default",
            "Applies",
            "Project-scoped",
            "Meaning",
        ],
        &rows,
    )
}

fn file_table(keys: Vec<(String, &'static KeyDef)>, extra: Option<Vec<String>>) -> String {
    let mut rows: Vec<Vec<String>> = keys
        .into_iter()
        .map(|(path, def)| {
            vec![
                code(&path),
                def.kind.type_name().into(),
                default_cell(def),
                meaning(def),
            ]
        })
        .collect();
    rows.extend(extra);
    table(&["Key", "Type", "Default", "Meaning"], &rows)
}

fn layout_table() -> String {
    let mut seen = BTreeSet::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    // botd-mem's socket is not under botd's folders.
    for &location in Location::ALL
        .iter()
        .filter(|l| **l != Location::MemorySocket)
    {
        let dir = location.dir();
        let mut path = code(&format!("${}/botd/{}", dir.var(), location.shown()));
        if let (true, Some(default)) = (seen.insert(dir as usize), dir.default_under_home()) {
            let _ = write!(path, " ({})", code(&format!("~/{default}")));
        }
        rows.push(vec![
            path,
            prose(location.contents()),
            prose(location.safe_to_delete()),
        ]);
    }
    table(&["Path", "Contents", "Safe to delete?"], &rows)
}

fn xdg_table() -> String {
    let rows: Vec<Vec<String>> = Dir::ALL
        .iter()
        .map(|dir| {
            let default = dir
                .default_under_home()
                .map_or_else(|| "none".to_owned(), |d| code(&format!("~/{d}")));
            vec![code(dir.var()), default, prose(dir.holds())]
        })
        .collect();
    table(&["Variable", "Default", "What it moves"], &rows)
}

fn keys_table(of: &KindedTable) -> String {
    let rows: Vec<Vec<String>> = of
        .keys
        .iter()
        .map(
            |TableKey {
                 name,
                 kind,
                 used_by,
                 doc,
                 ..
             }| {
                vec![
                    code(name),
                    kind.type_name().into(),
                    used_by.text(),
                    prose(doc),
                ]
            },
        )
        .collect();
    table(&["Key", "Type", "Used by", "Meaning"], &rows)
}

/// Every reference table, by the id its marker in the docs page names.
pub fn reference_tables() -> Vec<(String, String)> {
    let mut out = vec![
        ("layout".to_owned(), layout_table()),
        ("xdg".to_owned(), xdg_table()),
    ];
    if let Node::Table { tables, .. } = FileKind::Config.schema() {
        out.extend(
            tables
                .iter()
                .map(|(name, node)| (format!("config.{name}"), config_table(name, node))),
        );
    }
    out.push(("config.hosts.routes".into(), keys_table(&ROUTES)));
    out.push(("config.notify.notifiers".into(), keys_table(&NOTIFIERS)));
    let keys_of = |keys: &'static [KeyDef]| {
        keys.iter()
            .map(|def| (def.name.to_owned(), def))
            .collect::<Vec<_>>()
    };
    out.push(("bot".into(), file_table(keys_of(BotFile::KEYS), None)));
    out.push(("bot.access".into(), file_table(keys_of(Access::KEYS), None)));
    out.push((
        "preset".into(),
        file_table(FileKind::Preset.schema().keys(), None),
    ));
    let Node::Table { tables, .. } = PROJECT else {
        unreachable!("the project schema is a table")
    };
    let own: Vec<_> = tables
        .iter()
        .flat_map(|(name, node)| {
            node.keys()
                .into_iter()
                .map(move |(path, def)| (format!("{name}.{path}"), def))
        })
        .collect();
    let inherited = [
        "`threads.*`, `worktrees.*`, `git.*`",
        "as above",
        "inherit",
        "Project-scoped keys from those tables.",
    ];
    out.push((
        "project".into(),
        file_table(own, Some(inherited.map(str::to_owned).to_vec())),
    ));
    out
}

const BEGIN: &str = "<!-- generated from the schema: ";
const END: &str = "<!-- end of generated table -->";

/// Regenerates every marked table in a docs page from the schema.
///
/// A table sits between `<!-- generated from the schema: <id> -->` and
/// `<!-- end of generated table -->`. Fails on an unknown id, an unclosed
/// marker, or a table the page does not include.
pub fn fill_reference(page: &str) -> Result<String, String> {
    let tables = reference_tables();
    let mut used = BTreeSet::new();
    let mut out = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(start) = rest.find(BEGIN) {
        let after = &rest[start..];
        let close = after.find("-->").ok_or("unclosed generated-table marker")? + 3;
        let id = after[BEGIN.len()..close - 3].trim();
        let end = after
            .find(END)
            .ok_or_else(|| format!("no end marker after table `{id}`"))?;
        let (_, generated) = tables
            .iter()
            .find(|(t, _)| t == id)
            .ok_or_else(|| format!("unknown table `{id}`"))?;
        used.insert(id.to_owned());
        let _ = write!(
            out,
            "{}{}\n\n{generated}\n\n{END}",
            &rest[..start],
            &after[..close]
        );
        rest = &after[end + END.len()..];
    }
    out.push_str(rest);
    let missing: Vec<&str> = tables
        .iter()
        .map(|(t, _)| t.as_str())
        .filter(|t| !used.contains(*t))
        .collect();
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(format!("the page lacks tables: {}", missing.join(", ")))
    }
}
