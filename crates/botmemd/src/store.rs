//! Every call of the memory protocol, on the files. Each call first brings
//! the index up to date with the minds it reads, so a file edited by hand
//! is what the call sees.

use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{ApiError, Code};
use crate::file::{MemoryFile, import_id, toml_holds};
use crate::index::Index;
use crate::log::PrimingLog;
use crate::memory::{Kind, Memory, Mind, SourceType, WrittenBy};
use crate::priming::{self, Budget, Filled, Request};
use crate::{Layout, Settings, times};

const MAX_TEXT: usize = 20_000;
const MAX_SUBJECTS: usize = 50;
const MAX_BUDGET: u64 = 20_000;

pub struct Store {
    minds: PathBuf,
    index: Index,
    log: PrimingLog,
    settings: Settings,
}

/// The query of `GET /v1/memories`, checked.
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub kinds: Vec<Kind>,
    pub pinned_only: bool,
    pub q: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

type Result<T> = std::result::Result<T, ApiError>;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message)
}

impl Store {
    pub fn open(layout: &Layout, settings: Settings) -> io::Result<Self> {
        Ok(Self {
            minds: layout.minds.clone(),
            index: Index::open(&layout.index)?,
            log: PrimingLog::new(layout.log.clone()),
            settings,
        })
    }

    fn refresh(&mut self, minds: &[&Mind]) -> io::Result<()> {
        self.index.reopen_if_gone()?;
        for mind in minds {
            self.index.sync(&self.minds, mind)?;
        }
        Ok(())
    }

    fn mind_dir(&self, mind: &Mind) -> PathBuf {
        self.minds.join(mind.as_str())
    }

    /// `POST /v1/prime`.
    pub fn prime(&mut self, agent: &Mind, body: &Value) -> Result<Value> {
        if agent.is_person() {
            return Err(ApiError::new(
                Code::Forbidden,
                "A priming is only for an agent, not for the person.",
            ));
        }
        let (text, request, standing_hash) = prime_request(body)?;
        let person = Mind::person();
        let minds = [agent, &person];
        self.refresh(&minds)?;
        let memories = self.index.memories(&minds)?;
        let words = priming::words(&text, self.settings.search_chars);
        let matches = self.index.search(&minds, &words)?;
        let layers = priming::fill(
            agent,
            memories,
            &matches,
            &request,
            &self.settings,
            times::now(),
        );

        let hash = priming::sha256_hex(&layers.standing.text);
        let context_hash = priming::context_hash(
            &layers.standing.text,
            &layers.cued.text,
            &layers.recent.text,
        );
        let decision_id = Uuid::now_v7();
        self.log
            .append(decision_id, agent, &context_hash, &layers)?;

        let items = |filled: &Filled| -> Vec<Value> {
            filled
                .items
                .iter()
                .map(|(item, tokens)| item.to_json(*tokens))
                .collect()
        };
        let standing = if standing_hash.as_deref() == Some(hash.as_str()) {
            json!({"hash": hash, "unchanged": true})
        } else {
            json!({
                "hash": hash,
                "unchanged": false,
                "text": layers.standing.text,
                "items": items(&layers.standing),
            })
        };
        Ok(json!({
            "standing": standing,
            "cued": {"text": layers.cued.text, "items": items(&layers.cued)},
            "recent": {"text": layers.recent.text, "items": items(&layers.recent)},
            "left_out": {
                "standing": layers.standing.left_out,
                "cued": layers.cued.left_out,
                "recent": layers.recent.left_out,
            },
            "token_estimate": priming::TOKEN_ESTIMATE,
            "decision_id": decision_id.to_string(),
            "context_hash": context_hash,
            "policy_version": priming::POLICY_VERSION,
        }))
    }

    /// `POST /v1/memories`: a new file in the agent's mind, indexed before
    /// the call returns.
    pub fn remember(&mut self, agent: &Mind, body: &Value) -> Result<Uuid> {
        if agent.is_person() {
            return Err(ApiError::new(
                Code::Forbidden,
                "The person's memory is written by editing or importing, not by remember.",
            ));
        }
        let body = object(body)?;
        let content = text(body.get("content"), "content")?.to_owned();
        let kind = kind(body.get("kind"))?;
        let channel_id = match body.get("channel_id").filter(|v| !v.is_null()) {
            None => None,
            Some(v) => Some(uuid(v, "channel_id")?),
        };
        let subject_ids = uuids(body.get("subject_ids"), "subject_ids")?;
        let valid_to = valid_to(body.get("valid_to"))?;
        let source_type = match body.get("source_type").filter(|v| !v.is_null()) {
            None => SourceType::Inferred,
            Some(v) => v
                .as_str()
                .and_then(SourceType::parse)
                .ok_or_else(|| bad("`source_type` is not a source botmemd knows."))?,
        };
        let payload = match body.get("payload").filter(|v| !v.is_null()) {
            None => Map::new(),
            Some(v) => v
                .as_object()
                .cloned()
                .ok_or_else(|| bad("`payload` must be an object."))?,
        };
        if !payload.values().all(toml_holds) {
            return Err(bad(
                "`payload` cannot hold null or an integer outside the signed 64-bit range.",
            ));
        }
        let cited_ids = match (kind, payload.get("prime").and_then(Value::as_str)) {
            (Kind::Episode, Some(decision)) => {
                let cited: Vec<String> = payload
                    .get("cited")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect();
                self.log.resolve(decision, agent, &cited)?
            }
            _ => Vec::new(),
        };
        let now = times::now();
        let memory = Memory {
            id: Uuid::now_v7(),
            mind: agent.clone(),
            kind,
            content,
            pinned: false,
            channel_id,
            subject_ids,
            valid_to,
            source_type,
            written_by: WrittenBy::Agent,
            recorded_at: now,
            updated_at: now,
            payload,
            cited_ids,
        };
        let name = format!("{}.md", memory.id);
        write_atomic(
            &self.mind_dir(agent),
            &name,
            &MemoryFile::new(&memory).render(),
        )?;
        self.index.sync(&self.minds, agent)?;
        Ok(memory.id)
    }

    fn memories(&mut self, mind: &Mind) -> Result<Vec<Memory>> {
        self.refresh(&[mind])?;
        Ok(self.index.memories(&[mind])?)
    }

    fn find(&mut self, mind: &Mind, id: Uuid) -> Result<Memory> {
        self.memories(mind)?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(ApiError::not_found)
    }

    /// `GET /v1/memories`.
    pub fn list(&mut self, mind: &Mind, query: &ListQuery) -> Result<Value> {
        let mut memories: Vec<Memory> = self
            .memories(mind)?
            .into_iter()
            .filter(|m| query.kinds.is_empty() || query.kinds.contains(&m.kind))
            .filter(|m| !query.pinned_only || m.pinned)
            .collect();
        memories.sort_by_key(|m| std::cmp::Reverse((m.recorded_at, m.id)));
        if let Some(q) = &query.q {
            let words = priming::words(q, usize::MAX);
            let scores: HashMap<Uuid, f64> = self
                .index
                .search(&[mind], &words)?
                .into_iter()
                .map(|hit| (hit.id, hit.relevance))
                .collect();
            memories.retain(|m| scores.contains_key(&m.id));
            // Stable, so equal scores stay newest first.
            memories.sort_by(|a, b| scores[&b.id].total_cmp(&scores[&a.id]));
        }
        let end = query.offset.saturating_add(query.limit);
        let next = (end < memories.len()).then(|| end.to_string());
        let page: Vec<Value> = memories
            .iter()
            .skip(query.offset)
            .take(query.limit)
            .map(Memory::to_json)
            .collect();
        Ok(json!({"memories": page, "next": next}))
    }

    /// `GET /v1/memories/{id}`.
    pub fn read(&mut self, mind: &Mind, id: Uuid) -> Result<Value> {
        Ok(self.find(mind, id)?.to_json())
    }

    /// Rewrites a memory's file with `change` applied to it, keeping every
    /// key it does not touch, and answers with the memory.
    fn rewrite(
        &mut self,
        mind: &Mind,
        id: Uuid,
        change: impl FnOnce(&mut MemoryFile),
    ) -> Result<Value> {
        let recorded_at = self.find(mind, id)?.recorded_at;
        let name = self
            .index
            .file_of(mind, id)?
            .ok_or_else(ApiError::not_found)?;
        let dir = self.mind_dir(mind);
        let text = fs::read_to_string(dir.join(&name))?;
        let mut file = MemoryFile::parse(&text).map_err(|e| ApiError::new(Code::Internal, e.0))?;
        // Unset, it is the file's change time, which the rewrite moves.
        if file.front.get("recorded_at").is_none() {
            file.set_time("recorded_at", Some(recorded_at));
        }
        change(&mut file);
        write_atomic(&dir, &name, &file.render())?;
        self.read(mind, id)
    }

    /// `PATCH /v1/memories/{id}`.
    pub fn edit(&mut self, mind: &Mind, id: Uuid, body: &Value) -> Result<Value> {
        let body = object(body)?;
        if let Some(key) = body
            .keys()
            .find(|k| !["content", "kind", "subject_ids", "valid_to"].contains(&k.as_str()))
        {
            return Err(bad(format!(
                "`{key}` cannot be edited; the body holds content, kind, subject_ids and valid_to."
            )));
        }
        let content = match body.get("content") {
            None => None,
            Some(v) => Some(text(Some(v), "content")?.to_owned()),
        };
        let kind = match body.get("kind") {
            None => None,
            Some(v) => Some(kind(Some(v))?),
        };
        let subject_ids = match body.get("subject_ids") {
            None => None,
            Some(v) => Some(uuids(Some(v), "subject_ids")?),
        };
        let valid_to = match body.get("valid_to") {
            None => None,
            Some(v) => Some(valid_to(Some(v))?),
        };
        self.rewrite(mind, id, |file| {
            if let Some(content) = content {
                file.content = content;
            }
            if let Some(kind) = kind {
                file.set_str("kind", kind.as_str());
            }
            if let Some(ids) = subject_ids {
                file.set_ids("subject_ids", &ids);
            }
            if let Some(valid_to) = valid_to {
                file.set_time("valid_to", valid_to);
            }
        })
    }

    /// `PUT` and `DELETE /v1/memories/{id}/pin`. Doing either twice
    /// changes nothing.
    pub fn pin(&mut self, mind: &Mind, id: Uuid, pinned: bool) -> Result<Value> {
        let memory = self.find(mind, id)?;
        if memory.pinned == pinned {
            return Ok(memory.to_json());
        }
        self.rewrite(mind, id, |file| file.set_bool("pinned", pinned))
    }

    /// `DELETE /v1/memories/{id}`: the file moves to `forgotten/`.
    pub fn forget(&mut self, mind: &Mind, id: Uuid) -> Result<()> {
        self.refresh(&[mind])?;
        let name = self
            .index
            .file_of(mind, id)?
            .ok_or_else(ApiError::not_found)?;
        let dir = self.mind_dir(mind);
        let forgotten = dir.join("forgotten");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&forgotten)?;
        let stem = name.strip_suffix(".md").unwrap_or(&name);
        let mut target = forgotten.join(&name);
        let mut n = 1;
        while target.exists() {
            target = forgotten.join(format!("{stem}.{n}.md"));
            n += 1;
        }
        fs::rename(dir.join(&name), &target)?;
        sync_dir(&dir)?;
        sync_dir(&forgotten)?;
        self.index.sync(&self.minds, mind)?;
        Ok(())
    }

    /// `GET /v1/export`: each memory's file as it is on disk.
    pub fn export(&mut self, mind: &Mind) -> Result<Value> {
        self.refresh(&[mind])?;
        let files: Vec<Value> = self
            .index
            .files(mind)?
            .into_iter()
            .map(|(path, content)| json!({"path": path, "content": content}))
            .collect();
        Ok(json!({"files": files}))
    }

    /// `POST /v1/import`. Every file is checked before any is written. A
    /// file whose id the mind holds replaces that memory in its own file;
    /// one with no id gets an id derived from its path, apart from the ids
    /// of files written by hand, and keeps its recorded time, so importing
    /// the same folder again changes nothing.
    pub fn import(&mut self, mind: &Mind, body: &Value) -> Result<Value> {
        let files = object(body)?
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("`files` must be a list."))?;
        self.refresh(&[mind])?;
        let recorded: HashMap<Uuid, OffsetDateTime> = self
            .index
            .memories(&[mind])?
            .into_iter()
            .map(|m| (m.id, m.recorded_at))
            .collect();
        let dir = self.mind_dir(mind);
        let mut accepted: Vec<(Uuid, String, String)> = Vec::new();
        let mut refused = Vec::new();
        let now = times::now();
        for file in files {
            let path = file.get("path").and_then(Value::as_str);
            let content = file.get("content").and_then(Value::as_str);
            let (Some(path), Some(content)) = (path, content) else {
                return Err(bad("Each file must have a string `path` and `content`."));
            };
            let refuse = |message: &str| json!({"path": path, "message": message});
            if !relative_md(path) {
                refused.push(refuse("The path is not a relative path to a .md file."));
                continue;
            }
            let parsed = MemoryFile::parse(content).and_then(|f| {
                f.memory(mind, path, now)?;
                Ok(f)
            });
            let mut f = match parsed {
                Err(e) => {
                    refused.push(refuse(&e.0));
                    continue;
                }
                Ok(f) => f,
            };
            let (id, text) = if let Ok(Some(id)) = f.id() {
                (id, content.to_owned())
            } else {
                let id = import_id(mind, path);
                f.set_str("id", &id.to_string());
                if f.front.get("recorded_at").is_none() {
                    f.set_time("recorded_at", Some(*recorded.get(&id).unwrap_or(&now)));
                }
                (id, f.render())
            };
            // A new memory gets `<id>.md`, unless another file has that name.
            let name = if let Some(name) = self.index.file_of(mind, id)? {
                name
            } else {
                let name = format!("{id}.md");
                if dir.join(&name).symlink_metadata().is_ok() {
                    refused.push(refuse(&format!(
                        "The mind already has a file named {name} that does not hold this memory."
                    )));
                    continue;
                }
                name
            };
            accepted.push((id, name, text));
        }
        let mut seen = HashSet::new();
        if let Some((id, ..)) = accepted.iter().find(|(id, ..)| !seen.insert(*id)) {
            return Err(ApiError::new(
                Code::Conflict,
                format!("Two files have the id {id}; nothing was imported."),
            ));
        }
        for (_, name, text) in &accepted {
            if fs::read_to_string(dir.join(name)).ok().as_deref() != Some(text.as_str()) {
                write_atomic(&dir, name, text)?;
            }
        }
        self.index.sync(&self.minds, mind)?;
        Ok(json!({"imported": accepted.len(), "refused": refused}))
    }
}

/// A priming request, checked: the event's text, what the priming asks
/// for, and the standing hash the harness holds.
fn prime_request(body: &Value) -> Result<(String, Request, Option<String>)> {
    let body = object(body)?;
    if let Some(channel) = body.get("channel_id").filter(|v| !v.is_null()) {
        uuid(channel, "channel_id")?;
    }
    let event = body
        .get("event")
        .and_then(Value::as_object)
        .ok_or_else(|| bad("`event` must be an object."))?;
    let text = text(event.get("text"), "event.text")?.to_owned();
    if let Some(kind) = event.get("kind")
        && !matches!(kind.as_str(), Some("message" | "routine" | "event"))
    {
        return Err(bad("`event.kind` must be message, routine or event."));
    }
    let subject_ids = uuids(event.get("subject_ids"), "event.subject_ids")?;
    let budget = body.get("budget").filter(|v| !v.is_null());
    let budget = match budget {
        None => Map::new(),
        Some(b) => b
            .as_object()
            .cloned()
            .ok_or_else(|| bad("`budget` must be an object."))?,
    };
    let layer_budget = |name: &str, default: usize| -> Result<usize> {
        match budget.get(name) {
            None => Ok(default),
            Some(v) => v
                .as_u64()
                .filter(|n| *n <= MAX_BUDGET)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| {
                    bad(format!(
                        "`budget.{name}` must be a whole number from 0 to 20000."
                    ))
                }),
        }
    };
    let request = Request {
        subject_ids,
        budget: Budget {
            standing: layer_budget("standing", 1500)?,
            cued: layer_budget("cued", 1500)?,
            recent: layer_budget("recent", 500)?,
        },
    };
    let standing_hash = match body.get("standing_hash").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|s| s.chars().count() <= 100)
                .ok_or_else(|| {
                    bad("`standing_hash` must be a string of at most 100 characters.")
                })?,
        ),
    };

    Ok((text, request, standing_hash.map(str::to_owned)))
}

fn relative_md(path: &str) -> bool {
    let p = Path::new(path);
    crate::index::is_md(path)
        && !path.contains('\\')
        && p.components().all(|c| matches!(c, Component::Normal(_)))
}

fn object(body: &Value) -> Result<&Map<String, Value>> {
    body.as_object()
        .ok_or_else(|| bad("The body must be a JSON object."))
}

fn text<'a>(value: Option<&'a Value>, name: &str) -> Result<&'a str> {
    value
        .and_then(Value::as_str)
        .filter(|s| (1..=MAX_TEXT).contains(&s.chars().count()))
        .ok_or_else(|| {
            bad(format!(
                "`{name}` must be a string of 1 to 20000 characters."
            ))
        })
}

fn kind(value: Option<&Value>) -> Result<Kind> {
    value
        .and_then(Value::as_str)
        .and_then(Kind::parse)
        .ok_or_else(|| bad("`kind` must be episode, fact, intent or trait."))
}

fn uuid(value: &Value, name: &str) -> Result<Uuid> {
    value
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| bad(format!("`{name}` must be a UUID.")))
}

fn uuids(value: Option<&Value>, name: &str) -> Result<Vec<Uuid>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let wrong = || bad(format!("`{name}` must be a list of up to 50 UUIDs."));
    let list = value
        .as_array()
        .filter(|l| l.len() <= MAX_SUBJECTS)
        .ok_or_else(wrong)?;
    list.iter()
        .map(|v| {
            v.as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(wrong)
        })
        .collect()
}

/// `valid_to`: a time, or `null` for none.
fn valid_to(value: Option<&Value>) -> Result<Option<OffsetDateTime>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .and_then(times::parse)
            .map(Some)
            .ok_or_else(|| bad("`valid_to` must be an ISO 8601 time with an offset, or null.")),
    }
}

/// Writes a file whole or not at all: a temporary file in the same folder,
/// flushed, renamed over the name, and the folder flushed.
fn write_atomic(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let temp = dir.join(format!(".{name}.{}.tmp", Uuid::now_v7().simple()));
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, dir.join(name))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written?;
    sync_dir(dir)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}
