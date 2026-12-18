//! The shell's read model, kept beside the server's fold of the whole log:
//! what each event changes in the project and thread summaries and the
//! decision queue.

use std::collections::BTreeMap;

use botd_domain::{BotId, Event, ProjectId, ReadModel, RequestId, Thread, ThreadId, TurnPhase};
use botd_protocol::{
    BotSummary, Decision, ProjectSummary, ShellChange, ShellSnapshot, ThreadStatus, ThreadSummary,
};

/// The summaries as of the last folded event.
#[derive(Default)]
pub(crate) struct Shell {
    projects: BTreeMap<ProjectId, ProjectSummary>,
    threads: BTreeMap<ThreadId, ThreadSummary>,
    bots: BTreeMap<BotId, BotSummary>,
    /// Open decisions in the order they opened.
    decisions: Vec<Decision>,
}

impl Shell {
    pub(crate) fn snapshot(&self) -> ShellSnapshot {
        ShellSnapshot {
            projects: self.projects.values().cloned().collect(),
            threads: self.threads.values().cloned().collect(),
            decisions: self.decisions.clone(),
            bots: self.bots.values().cloned().collect(),
        }
    }

    /// Brings the summaries of `event`'s stream up to `model`, which has
    /// folded it, and returns what changed.
    pub(crate) fn update(&mut self, model: &ReadModel, event: &Event) -> Vec<ShellChange> {
        let mut changes = Vec::new();
        match event {
            Event::Project { project, .. } => {
                let now = model
                    .project(*project)
                    .filter(|p| !p.is_removed())
                    .map(|p| ProjectSummary {
                        id: p.id(),
                        title: p.title().to_owned(),
                        root: p.root().to_owned(),
                        created_at: p.created_at(),
                    });
                match now {
                    Some(summary) if self.projects.get(project) != Some(&summary) => {
                        self.projects.insert(*project, summary.clone());
                        changes.push(ShellChange::ProjectUpserted { project: summary });
                    }
                    None if self.projects.remove(project).is_some() => {
                        changes.push(ShellChange::ProjectRemoved { project: *project });
                    }
                    _ => {}
                }
            }
            Event::Bot { bot, .. } => {
                let now = model
                    .bot(*bot)
                    .filter(|b| !b.is_removed())
                    .map(|b| BotSummary {
                        id: b.id(),
                        name: b.name().to_string(),
                        description: b.description().to_owned(),
                        standing_thread: b.standing().map(|s| s.thread),
                    });
                match now {
                    Some(summary) if self.bots.get(bot) != Some(&summary) => {
                        self.bots.insert(*bot, summary.clone());
                        changes.push(ShellChange::BotUpserted { bot: summary });
                    }
                    None if self.bots.remove(bot).is_some() => {
                        changes.push(ShellChange::BotRemoved { bot: *bot });
                    }
                    _ => {}
                }
            }
            Event::Thread { thread, .. } => {
                let Some(state) = model.thread(*thread) else {
                    return changes;
                };
                let summary = summarize(state);
                if self.threads.get(thread) != Some(&summary) {
                    self.threads.insert(*thread, summary.clone());
                    changes.push(ShellChange::ThreadUpserted { thread: summary });
                }
                let open: Vec<Decision> = open_decisions(state).collect();
                let closed: Vec<RequestId> = self
                    .decisions
                    .iter()
                    .filter(|d| d.thread == *thread && !open.iter().any(|o| o.request == d.request))
                    .map(|d| d.request)
                    .collect();
                for request in closed {
                    self.decisions.retain(|d| d.request != request);
                    changes.push(ShellChange::DecisionClosed { request });
                }
                for decision in open {
                    if !self.decisions.iter().any(|d| d.request == decision.request) {
                        self.decisions.push(decision.clone());
                        changes.push(ShellChange::DecisionOpened { decision });
                    }
                }
            }
        }
        changes
    }
}

fn summarize(thread: &Thread) -> ThreadSummary {
    let count = |phase: fn(TurnPhase) -> bool| {
        let n = thread.turns().iter().filter(|t| phase(t.phase())).count();
        u32::try_from(n).unwrap_or(u32::MAX)
    };
    let open = thread.requests().iter().filter(|r| r.is_open()).count();
    let status = match thread.in_flight_turn().map(botd_domain::Turn::phase) {
        Some(TurnPhase::WaitingOnUser) => ThreadStatus::Waiting,
        Some(_) => ThreadStatus::Running,
        None => ThreadStatus::Idle,
    };
    ThreadSummary {
        id: thread.id(),
        project: thread.project(),
        title: thread.title().to_owned(),
        provider: thread.provider().clone(),
        model: thread.model().clone(),
        permission_mode: thread.permission_mode(),
        tools: thread.tools().clone(),
        origin: thread.origin(),
        bot: thread.role().bot(),
        status,
        archived: thread.is_archived(),
        turns: count(|p| p != TurnPhase::Cancelled),
        queued_turns: count(|p| p == TurnPhase::Queued),
        open_decisions: u32::try_from(open).unwrap_or(u32::MAX),
        created_at: thread.created_at(),
        last_activity_at: thread.last_activity_at(),
    }
}

fn open_decisions(thread: &Thread) -> impl Iterator<Item = Decision> + '_ {
    thread
        .requests()
        .iter()
        .filter(|r| r.is_open())
        .map(|r| Decision {
            request: r.id(),
            thread: thread.id(),
            project: thread.project(),
            turn: r.turn(),
            details: r.details().clone(),
        })
}
