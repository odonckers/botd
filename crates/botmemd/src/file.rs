//! The file format: TOML front matter between `+++` lines, then the
//! content. Keys botmemd does not know are kept as they are.

use serde_json::{Map, Number, Value as Json};
use time::OffsetDateTime;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};
use uuid::Uuid;

use crate::memory::{Kind, Memory, Mind, SourceType, WrittenBy};
use crate::times;

/// Why a file is not a memory, as one sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable(pub String);

fn unreadable(message: impl Into<String>) -> Unreadable {
    Unreadable(message.into())
}

/// A memory file, front matter and content apart.
#[derive(Debug, Clone)]
pub struct MemoryFile {
    pub front: DocumentMut,
    pub content: String,
}

impl MemoryFile {
    /// Splits a file. The content is what follows the closing `+++` line,
    /// less the one line feed that ends the file.
    pub fn parse(text: &str) -> Result<Self, Unreadable> {
        let rest = text
            .strip_prefix("+++\n")
            .or_else(|| text.strip_prefix("+++\r\n"))
            .ok_or_else(|| unreadable("The file does not start with a +++ line."))?;
        let mut front_len = 0;
        let mut body = None;
        for line in rest.split_inclusive('\n') {
            if line.trim_end_matches(['\n', '\r']) == "+++" {
                body = Some(&rest[front_len + line.len()..]);
                break;
            }
            front_len += line.len();
        }
        let body = body.ok_or_else(|| unreadable("The front matter has no closing +++ line."))?;
        let front = rest[..front_len]
            .parse::<DocumentMut>()
            .map_err(|_| unreadable("The front matter is not TOML."))?;
        let content = body.strip_suffix('\n').unwrap_or(body).to_owned();
        Ok(Self { front, content })
    }

    /// A new file for a memory, its keys in the order the docs show.
    pub fn new(memory: &Memory) -> Self {
        let mut file = Self {
            front: DocumentMut::new(),
            content: memory.content.clone(),
        };
        file.set_str("id", &memory.id.to_string());
        file.set_str("kind", memory.kind.as_str());
        file.set_time("recorded_at", Some(memory.recorded_at));
        file.set_str("written_by", memory.written_by.as_str());
        file.set_str("source_type", memory.source_type.as_str());
        file.set_bool("pinned", memory.pinned);
        file.set_ids("subject_ids", &memory.subject_ids);
        if let Some(channel) = memory.channel_id {
            file.set_str("channel_id", &channel.to_string());
        }
        file.set_time("valid_to", memory.valid_to);
        if !memory.cited_ids.is_empty() {
            file.set_ids("cited_ids", &memory.cited_ids);
        }
        if !memory.payload.is_empty() {
            let mut table = Table::new();
            for (key, value) in &memory.payload {
                if let Some(value) = to_toml(value) {
                    table.insert(key, Item::Value(value));
                }
            }
            file.front.insert("payload", Item::Table(table));
        }
        file
    }

    pub fn render(&self) -> String {
        let mut front = self.front.to_string();
        if !front.is_empty() && !front.ends_with('\n') {
            front.push('\n');
        }
        format!("+++\n{front}+++\n{}\n", self.content)
    }

    pub fn set_str(&mut self, key: &str, value: &str) {
        self.front.insert(key, toml_edit::value(value));
    }

    pub fn set_bool(&mut self, key: &str, value: bool) {
        self.front.insert(key, toml_edit::value(value));
    }

    pub fn set_ids(&mut self, key: &str, ids: &[Uuid]) {
        let array: Array = ids.iter().map(Uuid::to_string).collect();
        self.front.insert(key, toml_edit::value(array));
    }

    /// Sets a time, or removes the key for `None`.
    pub fn set_time(&mut self, key: &str, value: Option<OffsetDateTime>) {
        match value.and_then(|t| times::format(t).parse::<toml_edit::Datetime>().ok()) {
            Some(datetime) => {
                self.front.insert(key, toml_edit::value(datetime));
            }
            None => {
                self.front.remove(key);
            }
        }
    }

    pub fn id(&self) -> Result<Option<Uuid>, Unreadable> {
        match self.front.get("id") {
            None => Ok(None),
            Some(item) => item
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .map(Some)
                .ok_or_else(|| unreadable("`id` is not a UUID.")),
        }
    }

    /// The memory this file holds. `name` is the file's name in the mind's
    /// folder, from which an id is derived when the file has none, and
    /// `changed` its change time.
    pub fn memory(
        &self,
        mind: &Mind,
        name: &str,
        changed: OffsetDateTime,
    ) -> Result<Memory, Unreadable> {
        let front = &self.front;
        let kind = front
            .get("kind")
            .ok_or_else(|| unreadable("The front matter has no `kind`."))?
            .as_str()
            .and_then(Kind::parse)
            .ok_or_else(|| unreadable("`kind` is not episode, fact, intent or trait."))?;
        let source_type = match front.get("source_type") {
            None => SourceType::UserStated,
            Some(item) => item
                .as_str()
                .and_then(SourceType::parse)
                .ok_or_else(|| unreadable("`source_type` is not a source botmemd knows."))?,
        };
        let written_by = match front.get("written_by") {
            None => WrittenBy::Person,
            Some(item) => item
                .as_str()
                .and_then(WrittenBy::parse)
                .ok_or_else(|| unreadable("`written_by` is not agent or person."))?,
        };
        let pinned = match front.get("pinned") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| unreadable("`pinned` is not true or false."))?,
        };
        let channel_id = match front.get("channel_id") {
            None => None,
            Some(item) => Some(
                item.as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| unreadable("`channel_id` is not a UUID."))?,
            ),
        };
        let payload = match front.get("payload") {
            None => Map::new(),
            Some(item) => match to_json(item) {
                Json::Object(map) => map,
                _ => return Err(unreadable("`payload` is not a table.")),
            },
        };
        Ok(Memory {
            id: self.id()?.unwrap_or_else(|| derived_id(mind, name)),
            mind: mind.clone(),
            kind,
            content: self.content.clone(),
            pinned,
            channel_id,
            subject_ids: ids(front, "subject_ids")?,
            valid_to: time(front, "valid_to")?,
            source_type,
            written_by,
            recorded_at: time(front, "recorded_at")?.unwrap_or(changed),
            updated_at: changed,
            payload,
            cited_ids: ids(front, "cited_ids")?,
        })
    }
}

/// The id of a file that names none: stable for its path in its mind.
pub fn derived_id(mind: &Mind, name: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("botmemd:minds/{}/{name}", mind.as_str()).as_bytes(),
    )
}

/// The id of an imported file that names none: stable for its path in
/// the import, and never the id of a file written by hand in the mind.
pub fn import_id(mind: &Mind, path: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("botmemd:import/{}/{path}", mind.as_str()).as_bytes(),
    )
}

fn ids(front: &DocumentMut, key: &str) -> Result<Vec<Uuid>, Unreadable> {
    let Some(item) = front.get(key) else {
        return Ok(Vec::new());
    };
    let wrong = || unreadable(format!("`{key}` is not a list of UUIDs."));
    item.as_array()
        .ok_or_else(wrong)?
        .iter()
        .map(|v| {
            v.as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(wrong)
        })
        .collect()
}

/// A TOML date-time with an offset, or an RFC 3339 string.
fn time(front: &DocumentMut, key: &str) -> Result<Option<OffsetDateTime>, Unreadable> {
    let Some(item) = front.get(key) else {
        return Ok(None);
    };
    let text = match item.as_value() {
        Some(Value::Datetime(dt)) => dt.value().to_string(),
        Some(Value::String(s)) => s.value().clone(),
        _ => String::new(),
    };
    times::parse(&text)
        .map(Some)
        .ok_or_else(|| unreadable(format!("`{key}` is not a date and time with an offset.")))
}

/// Whether TOML holds `json` exactly: it has no `null`, and its integers
/// fit in 64 signed bits.
pub fn toml_holds(json: &Json) -> bool {
    match json {
        Json::Null => false,
        Json::Bool(_) | Json::String(_) => true,
        Json::Number(n) => n.is_i64() || n.is_f64(),
        Json::Array(items) => items.iter().all(toml_holds),
        Json::Object(map) => map.values().all(toml_holds),
    }
}

/// JSON as a TOML value, or `None` when TOML cannot hold it exactly.
fn to_toml(json: &Json) -> Option<Value> {
    Some(match json {
        Json::Null => return None,
        Json::Bool(b) => Value::from(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::from(i),
            None if n.is_f64() => Value::from(n.as_f64()?),
            None => return None,
        },
        Json::String(s) => Value::from(s.as_str()),
        Json::Array(items) => Value::Array(items.iter().map(to_toml).collect::<Option<_>>()?),
        Json::Object(map) => {
            let mut table = InlineTable::new();
            for (key, value) in map {
                table.insert(key, to_toml(value)?);
            }
            Value::InlineTable(table)
        }
    })
}

fn to_json(item: &Item) -> Json {
    match item {
        Item::None => Json::Null,
        Item::Value(value) => value_to_json(value),
        Item::Table(table) => Json::Object(
            table
                .iter()
                .map(|(k, v)| (k.to_owned(), to_json(v)))
                .collect(),
        ),
        Item::ArrayOfTables(tables) => Json::Array(
            tables
                .iter()
                .map(|t| to_json(&Item::Table(t.clone())))
                .collect(),
        ),
    }
}

fn value_to_json(value: &Value) -> Json {
    match value {
        Value::String(s) => Json::String(s.value().clone()),
        Value::Integer(i) => Json::from(*i.value()),
        Value::Float(f) => Number::from_f64(*f.value()).map_or(Json::Null, Json::Number),
        Value::Boolean(b) => Json::Bool(*b.value()),
        Value::Datetime(dt) => Json::String(dt.value().to_string()),
        Value::Array(items) => Json::Array(items.iter().map(value_to_json).collect()),
        Value::InlineTable(table) => Json::Object(
            table
                .iter()
                .map(|(k, v)| (k.to_owned(), value_to_json(v)))
                .collect(),
        ),
    }
}
