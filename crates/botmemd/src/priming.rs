//! How botmemd fills a priming. Priming's own bookkeeping, the block, refs
//! and hashes, is `botd_memory_server::priming`, re-exported here.
//!
//! Everything here is pure: the store hands in the memories of the agent's
//! and the person's minds and the search's matches, and gets the three
//! layers back.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub use botd_memory_server::priming::{
    Item, Layer, Layers, PrimeRequest, context_hash, fit, refs, render_layer, sha256_hex, tokens,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Settings;
use crate::memory::{Kind, Memory, Mind};

pub const POLICY_VERSION: &str = "botmemd.one-reader.v1";

/// The common English words a search leaves out.
static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("stopwords.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
});

/// The words of a text a search looks for: runs of letters and digits,
/// folded to lower case, three letters or longer, and not a common word.
pub fn words(text: &str, chars: usize) -> Vec<String> {
    let text: String = text.chars().take(chars).collect();
    let mut seen = HashSet::new();
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !STOPWORDS.contains(w.as_str()))
        .filter(|w| seen.insert(w.clone()))
        .collect()
}

/// A memory in one mind that the search found, with its relevance.
#[derive(Debug, Clone)]
pub struct Hit {
    pub mind: Mind,
    pub id: Uuid,
    pub relevance: f64,
}

/// Fills the three layers from the memories of `agent`'s and the person's
/// minds, each with the ids its episode cited. `matches` are the search's
/// hits in either mind.
pub fn fill(
    agent: &Mind,
    mut memories: Vec<(Memory, Vec<Uuid>)>,
    matches: &[Hit],
    request: &PrimeRequest,
    settings: &Settings,
    now: OffsetDateTime,
) -> Layers {
    // An id in both minds, as after importing one into the other, is
    // shown once, as the agent's.
    memories.sort_by_key(|(m, _)| m.mind.is_person());
    let mut ids = HashSet::new();
    memories.retain(|(m, _)| ids.insert(m.id));
    let weights = citation_weights(&memories, settings, now);
    let memories: Vec<Memory> = memories.into_iter().map(|(m, _)| m).collect();
    let pool = Pool {
        agent,
        refs: refs(&memories.iter().map(|m| m.id).collect::<Vec<_>>()),
        shown: memories.iter().filter(|m| !m.expired(now)).collect(),
        now,
    };

    let standing = fit(Layer::Standing, pool.standing(), request.budget.standing);
    let mut taken: HashSet<Uuid> = standing.items.iter().map(|(i, _)| i.id).collect();
    let cued_items = pool.cued(matches, &weights, &request.subject_ids, &taken);
    let cued = fit(Layer::Cued, cued_items, request.budget.cued);
    taken.extend(cued.items.iter().map(|(i, _)| i.id));
    let recent = fit(
        Layer::Recent,
        pool.recent(settings, &taken),
        request.budget.recent,
    );
    Layers {
        standing,
        cued,
        recent,
    }
}

/// The memories a priming may show, unexpired, with their refs.
struct Pool<'a> {
    agent: &'a Mind,
    refs: HashMap<Uuid, String>,
    shown: Vec<&'a Memory>,
    now: OffsetDateTime,
}

/// Why a memory about the event's people is cued.
fn about_why(m: &Memory) -> (&Memory, &'static str) {
    let why = if m.kind == Kind::Intent {
        "open_promise"
    } else {
        "about_these_people"
    };
    (m, why)
}

fn oldest_first(m: &Memory) -> (OffsetDateTime, Uuid) {
    (m.recorded_at, m.id)
}

fn newest_first(m: &Memory) -> std::cmp::Reverse<(OffsetDateTime, Uuid)> {
    std::cmp::Reverse((m.recorded_at, m.id))
}

impl Pool<'_> {
    fn item(&self, m: &Memory, why: &'static str) -> Item {
        Item {
            id: m.id,
            reference: self.refs[&m.id].clone(),
            kind: m.kind,
            content: m.content.clone(),
            why,
            source_type: m.source_type,
            written_by: m.written_by,
            recorded_at: m.recorded_at,
            mind: m.mind.clone(),
            valid_to: m.valid_to,
            overdue: m.overdue(self.now),
        }
    }

    /// Pinned memories, then the agent's traits, oldest first. Nothing
    /// here depends on the event.
    fn standing(&self) -> Vec<Item> {
        let mut pinned: Vec<&Memory> = self.shown.iter().copied().filter(|m| m.pinned).collect();
        pinned.sort_by_key(|m| oldest_first(m));
        let mut traits: Vec<&Memory> = self
            .shown
            .iter()
            .copied()
            .filter(|m| !m.pinned && m.kind == Kind::Trait && &m.mind == self.agent)
            .collect();
        traits.sort_by_key(|m| oldest_first(m));
        pinned
            .iter()
            .map(|m| self.item(m, "pinned"))
            .chain(traits.iter().map(|m| self.item(m, "trait")))
            .collect()
    }

    /// The best match, the newest memory about the people, the other
    /// matches best first, then the other memories about the people.
    fn cued(
        &self,
        matches: &[Hit],
        weights: &HashMap<Uuid, f64>,
        subjects: &[Uuid],
        taken: &HashSet<Uuid>,
    ) -> Vec<Item> {
        let cueable = |m: &Memory| m.kind != Kind::Trait && !taken.contains(&m.id);
        let by_id: HashMap<Uuid, &Memory> = self.shown.iter().map(|m| (m.id, *m)).collect();
        let mut ranked: Vec<(&Memory, f64)> = matches
            .iter()
            .filter_map(|hit| {
                // A hit in the copy of an id that is not shown ranks nothing.
                let m = *by_id.get(&hit.id).filter(|m| m.mind == hit.mind)?;
                let weight = weights.get(&hit.id).copied().unwrap_or(1.0);
                cueable(m).then_some((m, hit.relevance * weight))
            })
            .collect();
        ranked.sort_by(|(a, x), (b, y)| {
            y.total_cmp(x)
                .then_with(|| newest_first(a).cmp(&newest_first(b)))
        });
        let mut about: Vec<&Memory> = self
            .shown
            .iter()
            .copied()
            .filter(|m| cueable(m) && m.subject_ids.iter().any(|s| subjects.contains(s)))
            .collect();
        about.sort_by_key(|m| newest_first(m));

        let by_match = ranked.iter().map(|(m, _)| (*m, "matches_event"));
        let mut queued = HashSet::new();
        by_match
            .clone()
            .take(1)
            .chain(about.iter().take(1).map(|m| about_why(m)))
            .chain(by_match)
            .chain(about.iter().map(|m| about_why(m)))
            .filter(|(m, _)| queued.insert(m.id))
            .map(|(m, why)| self.item(m, why))
            .collect()
    }

    /// The agent's episodes within the window, newest first, then intents
    /// due within the window or overdue, soonest first.
    fn recent(&self, settings: &Settings, taken: &HashSet<Uuid>) -> Vec<Item> {
        let since = self.now - settings.recent_window;
        let mut episodes: Vec<&Memory> = self
            .shown
            .iter()
            .copied()
            .filter(|m| m.kind == Kind::Episode && &m.mind == self.agent && m.recorded_at >= since)
            .collect();
        episodes.sort_by_key(|m| newest_first(m));
        let due_by = self.now + settings.due_window;
        let mut due: Vec<&Memory> = self
            .shown
            .iter()
            .copied()
            .filter(|m| m.kind == Kind::Intent && m.valid_to.is_some_and(|end| end <= due_by))
            .collect();
        due.sort_by_key(|m| (m.valid_to, m.id));
        episodes
            .iter()
            .chain(due.iter())
            .filter(|m| !taken.contains(&m.id))
            .map(|m| self.item(m, "recent"))
            .collect()
    }
}

/// Each cited memory's weight: `1 + citation_weight / 100 × Σ 0.5 ^ (age
/// / citation_half_life)` over the episodes that cited it.
fn citation_weights(
    memories: &[(Memory, Vec<Uuid>)],
    settings: &Settings,
    now: OffsetDateTime,
) -> HashMap<Uuid, f64> {
    let half_life = settings.citation_half_life.as_secs_f64().max(1.0);
    let mut sums: HashMap<Uuid, f64> = HashMap::new();
    for (episode, cited_ids) in memories.iter().filter(|(m, _)| m.kind == Kind::Episode) {
        let age = (now - episode.recorded_at).as_seconds_f64().max(0.0);
        let fresh = 0.5_f64.powf(age / half_life);
        for cited in cited_ids {
            *sums.entry(*cited).or_default() += fresh;
        }
    }
    let weight = f64::from(settings.citation_weight) / 100.0;
    sums.into_iter()
        .map(|(id, sum)| (id, 1.0 + weight * sum))
        .collect()
}
