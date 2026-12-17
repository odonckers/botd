//! The priming log: one JSON line per priming, never the event's text.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::memory::Mind;
use crate::priming::Layers;
use crate::times;

pub struct PrimingLog {
    path: PathBuf,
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
        let items: Vec<Value> = [&layers.standing, &layers.cued, &layers.recent]
            .into_iter()
            .zip(["standing", "cued", "recent"])
            .flat_map(|(filled, layer)| {
                filled.items.iter().map(move |(item, _)| {
                    json!({"layer": layer, "id": item.id.to_string(), "ref": item.reference})
                })
            })
            .collect();
        let line = json!({
            "decision_id": decision_id.to_string(),
            "agent": agent.as_str(),
            "at": times::format(times::now()),
            "context_hash": context_hash,
            "items": items,
        });
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.path)?;
        file.write_all(format!("{line}\n").as_bytes())?;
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
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|l| l["decision_id"] == decision_id && l["agent"] == agent.as_str())
        else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::new();
        for item in line["items"].as_array().into_iter().flatten() {
            let (Some(id), Some(reference)) = (item["id"].as_str(), item["ref"].as_str()) else {
                continue;
            };
            let Ok(uuid) = Uuid::parse_str(id) else {
                continue;
            };
            if cited.iter().any(|c| c == reference || c == id) && !ids.contains(&uuid) {
                ids.push(uuid);
            }
        }
        Ok(ids)
    }
}
