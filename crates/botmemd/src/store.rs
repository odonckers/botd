//! Every call of the memory protocol, on the files. Each call first brings
//! the index up to date with the minds it reads, so a file edited by hand
//! is what the call sees.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};

use botd_memory_server::body::{self, EditBody, ImportBody, RememberBody};
use botd_memory_server::curation::{Exported, ExportedFile, Imported, ListQuery, Page, Refused};
use botd_memory_server::{ApiError, Code};
use serde_json::Value;
use uuid::Uuid;

use crate::file::{MemoryFile, import_id};
use crate::index::{Found, Index};
use crate::log::PrimingLog;
use crate::memory::{Kind, Memory, Mind, SourceType, WrittenBy, word};
use crate::priming::{self, Layers, PrimeRequest};
use crate::{Layout, Settings, times};

pub struct Store {
    minds: PathBuf,
    index: Index,
    log: PrimingLog,
    settings: Settings,
}

type Result<T> = std::result::Result<T, ApiError>;

impl Store {
    pub fn open(layout: &Layout, settings: Settings) -> io::Result<Self> {
        Ok(Self {
            minds: layout.minds.clone(),
            index: Index::open(&layout.index)?,
            log: PrimingLog::open(layout.log.clone())?,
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

    /// `POST /v1/prime`: the layers, logged under the request's decision.
    pub fn prime(&mut self, agent: &Mind, request: &PrimeRequest) -> Result<Layers> {
        let person = Mind::person();
        let minds = [agent, &person];
        self.refresh(&minds)?;
        let memories = self.index.memories(&minds)?;
        let words = priming::words(&request.text, self.settings.search_chars);
        let matches = self.index.search(&minds, &words)?;
        let layers = priming::fill(
            agent,
            memories,
            &matches,
            request,
            &self.settings,
            times::now(),
        );
        self.log
            .append(request.decision_id, agent, &layers.context_hash(), &layers)?;
        Ok(layers)
    }

    /// `POST /v1/memories`: a new file in the agent's mind, indexed before
    /// the call returns.
    pub fn remember(&mut self, agent: &Mind, body: RememberBody) -> Result<Uuid> {
        let kind = body.kind.0;
        let payload = body.payload.map(|p| p.0).unwrap_or_default();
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
            content: body.content.0,
            pinned: false,
            channel_id: body.channel_id.map(|c| c.0),
            subject_ids: body.subject_ids.map(|s| s.0).unwrap_or_default(),
            valid_to: body.valid_to.map(|v| v.0),
            source_type: body.source_type.map_or(SourceType::Inferred, |s| s.0),
            written_by: WrittenBy::Agent,
            recorded_at: now,
            updated_at: now,
            payload,
        };
        let name = format!("{}.md", memory.id);
        write_atomic(
            &self.mind_dir(agent),
            &name,
            &MemoryFile::new(&memory, &cited_ids).render(),
        )?;
        self.index.sync(&self.minds, agent)?;
        Ok(memory.id)
    }

    /// A memory of a mind and its file's name, once the mind is up to date.
    fn find(&mut self, mind: &Mind, id: Uuid) -> Result<Found> {
        self.refresh(&[mind])?;
        self.index.memory(mind, id)?.ok_or_else(ApiError::not_found)
    }

    /// `GET /v1/memories`.
    pub fn list(&mut self, mind: &Mind, query: &ListQuery) -> Result<Page> {
        let offset: usize = match &query.cursor {
            None => 0,
            Some(cursor) => cursor
                .parse()
                .map_err(|_| ApiError::bad_request("`cursor` is not one this server gave."))?,
        };
        self.refresh(&[mind])?;
        let mut memories: Vec<Memory> = self
            .index
            .memories(&[mind])?
            .into_iter()
            .map(|(m, _)| m)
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
        let end = offset.saturating_add(query.limit);
        let next = (end < memories.len()).then(|| end.to_string());
        let memories = memories
            .into_iter()
            .skip(offset)
            .take(query.limit)
            .collect();
        Ok(Page { memories, next })
    }

    /// `GET /v1/memories/{id}`.
    pub fn read(&mut self, mind: &Mind, id: Uuid) -> Result<Memory> {
        Ok(self.find(mind, id)?.memory)
    }

    /// Rewrites a memory's file with `change` applied to it, keeping every
    /// key it does not touch, and answers with the memory.
    fn rewrite(
        &mut self,
        mind: &Mind,
        id: Uuid,
        change: impl FnOnce(&mut MemoryFile),
    ) -> Result<Memory> {
        let Found { name, memory, .. } = self.find(mind, id)?;
        let dir = self.mind_dir(mind);
        let text = fs::read_to_string(dir.join(&name))?;
        let mut file = MemoryFile::parse(&text).map_err(|e| ApiError::new(Code::Internal, e.0))?;
        // Unset, it is the file's change time, which the rewrite moves.
        if file.front.get("recorded_at").is_none() {
            file.set_time("recorded_at", Some(memory.recorded_at));
        }
        change(&mut file);
        write_atomic(&dir, &name, &file.render())?;
        self.read(mind, id)
    }

    /// `PATCH /v1/memories/{id}`.
    pub fn edit(&mut self, mind: &Mind, id: Uuid, body: EditBody) -> Result<Memory> {
        self.rewrite(mind, id, |file| {
            if let Some(content) = body.content {
                file.content = content.0;
            }
            if let Some(kind) = body.kind {
                file.set_str("kind", &word(&kind.0));
            }
            if let Some(ids) = body.subject_ids {
                file.set_ids("subject_ids", &ids.0);
            }
            if let Some(valid_to) = body.valid_to {
                file.set_time("valid_to", valid_to.map(|v| v.0));
            }
        })
    }

    /// `PUT` and `DELETE /v1/memories/{id}/pin`. Doing either twice
    /// changes nothing.
    pub fn pin(&mut self, mind: &Mind, id: Uuid, pinned: bool) -> Result<Memory> {
        let memory = self.find(mind, id)?.memory;
        if memory.pinned == pinned {
            return Ok(memory);
        }
        self.rewrite(mind, id, |file| file.set_bool("pinned", pinned))
    }

    /// `DELETE /v1/memories/{id}`: the file moves to `forgotten/`.
    pub fn forget(&mut self, mind: &Mind, id: Uuid) -> Result<()> {
        let name = self.find(mind, id)?.name;
        let dir = self.mind_dir(mind);
        let forgotten = dir.join("forgotten");
        crate::private_dir(&forgotten)?;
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
    pub fn export(&mut self, mind: &Mind) -> Result<Exported> {
        self.refresh(&[mind])?;
        let files = self
            .index
            .files(mind)?
            .into_iter()
            .map(|(path, content)| {
                let content = self.with_id(mind, &path, content)?;
                Ok(ExportedFile { path, content })
            })
            .collect::<io::Result<_>>()?;
        Ok(Exported { files })
    }

    /// An exported file names its id and recorded time, so importing it back
    /// into its own mind replaces it in place instead of adding a copy under
    /// an import id.
    fn with_id(&self, mind: &Mind, name: &str, content: String) -> io::Result<String> {
        let Ok(mut file) = MemoryFile::parse(&content) else {
            return Ok(content);
        };
        if !matches!(file.id(), Ok(None)) {
            return Ok(content);
        }
        let Ok(parsed) = file.memory(mind, name, times::now()) else {
            return Ok(content);
        };
        let Some(Found { memory, .. }) = self.index.memory(mind, parsed.id)? else {
            return Ok(content);
        };
        file.set_str("id", &memory.id.to_string());
        if file.front.get("recorded_at").is_none() {
            file.set_time("recorded_at", Some(memory.recorded_at));
        }
        Ok(file.render())
    }

    /// `POST /v1/import`. Every file is checked before any is written. A
    /// file whose id the mind holds replaces that memory in its own file;
    /// one with no id gets an id derived from its path, apart from the ids
    /// of files written by hand, and keeps its recorded time, so importing
    /// the same folder again changes nothing.
    pub fn import(&mut self, mind: &Mind, body: ImportBody) -> Result<Imported> {
        self.refresh(&[mind])?;
        let dir = self.mind_dir(mind);
        let mut accepted: Vec<(Uuid, String, String)> = Vec::new();
        let mut refused = Vec::new();
        let now = times::now();
        for body::File { path, content } in body.files.0 {
            let refuse = |message: &str| Refused {
                path: path.clone(),
                message: message.to_owned(),
            };
            if !relative_md(&path) {
                refused.push(refuse("The path is not a relative path to a .md file."));
                continue;
            }
            let parsed = MemoryFile::parse(&content).and_then(|f| {
                f.memory(mind, &path, now)?;
                Ok(f)
            });
            let mut f = match parsed {
                Err(e) => {
                    refused.push(refuse(&e.0));
                    continue;
                }
                Ok(f) => f,
            };
            // `memory` above checked the id.
            let (id, adds_id) = match f.id() {
                Ok(Some(id)) => (id, false),
                _ => (import_id(mind, &path), true),
            };
            let held = self.index.memory(mind, id)?;
            let text = if adds_id {
                f.set_str("id", &id.to_string());
                if f.front.get("recorded_at").is_none() {
                    let recorded = held.as_ref().map_or(now, |h| h.memory.recorded_at);
                    f.set_time("recorded_at", Some(recorded));
                }
                f.render()
            } else {
                content
            };
            // A new memory gets `<id>.md`, unless another file has that name.
            let name = if let Some(held) = held {
                held.name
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
        Ok(Imported {
            imported: accepted.len(),
            refused,
        })
    }
}

fn relative_md(path: &str) -> bool {
    let p = Path::new(path);
    crate::index::is_md(path)
        && !path.contains('\\')
        && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Writes a file whole or not at all: a temporary file in the same folder,
/// flushed, renamed over the name, and the folder flushed.
fn write_atomic(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    crate::private_dir(dir)?;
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
