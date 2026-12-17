//! The priming log: one JSON line per priming, never the event's text.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::memory::Mind;
use crate::priming::{Layer, Layers};
use crate::times;

pub struct PrimingLog {
    path: PathBuf,
}

/// One priming: its decision, for which agent, when, and what it showed.
#[derive(Serialize, Deserialize)]
struct Line {
    decision_id: Uuid,
    agent: String,
    at: String,
    context_hash: String,
    items: Vec<Logged>,
}

#[derive(Serialize, Deserialize)]
struct Logged {
    layer: Layer,
    id: Uuid,
    #[serde(rename = "ref")]
    reference: String,
}

impl PrimingLog {
    /// The log at `path`, its folder created owner-only.
    pub fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            crate::private_dir(dir)?;
        }
        Ok(Self { path })
    }

    /// Appends a priming and flushes it to disk.
    pub fn append(
        &self,
        decision_id: Uuid,
        agent: &Mind,
        context_hash: &str,
        layers: &Layers,
    ) -> io::Result<()> {
        let items = layers
            .all()
            .into_iter()
            .flat_map(|filled| {
                filled.items.iter().map(|(item, _)| Logged {
                    layer: filled.layer,
                    id: item.id,
                    reference: item.reference.clone(),
                })
            })
            .collect();
        let line = Line {
            decision_id,
            agent: agent.as_str().to_owned(),
            at: times::format(times::now()),
            context_hash: context_hash.to_owned(),
            items,
        };
        let mut text = serde_json::to_string(&line).map_err(io::Error::other)?;
        text.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.path)?;
        file.write_all(text.as_bytes())?;
        file.sync_data()
    }

    /// The ids a priming's cited refs name. A cite may be a ref or a whole
    /// id, and matches only an item of that priming, made for that agent.
    pub fn resolve(
        &self,
        decision_id: &str,
        agent: &Mind,
        cited: &[String],
    ) -> io::Result<Vec<Uuid>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let Some(line) = text
            .lines()
            .rev()
            .filter_map(|l| serde_json::from_str::<Line>(l).ok())
            .find(|l| l.decision_id.to_string() == decision_id && l.agent == agent.as_str())
        else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::new();
        for item in line.items {
            let id = item.id.to_string();
            if cited.iter().any(|c| *c == item.reference || *c == id) && !ids.contains(&item.id) {
                ids.push(item.id);
            }
        }
        Ok(ids)
    }
}
