//! Every stream folded together, as a rebuild produces it.

use std::collections::BTreeMap;

use crate::bot::{Bot, BotStream};
use crate::event::{Event, RecordedEvent};
use crate::id::{BotId, ProjectId, Sequence, StreamVersion, ThreadId};
use crate::ignored::Ignored;
use crate::project::{Project, ProjectStream};
use crate::thread::{Thread, ThreadStream};

/// All projects, threads and bots, folded from the log in sequence order.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ReadModel {
    sequence: Option<Sequence>,
    projects: BTreeMap<ProjectId, ProjectStream>,
    threads: BTreeMap<ThreadId, ThreadStream>,
    bots: BTreeMap<BotId, BotStream>,
}

/// What [`ReadModel::apply`] did with an event.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ApplyOutcome {
    Applied,
    /// The event took its place in the stream, but its reducer left it out
    /// of the state. A rebuild reports it.
    Ignored(Ignored),
    /// At or before the last applied sequence. Nothing changed, so a range
    /// that overlaps what was applied can be folded again.
    AlreadyApplied,
    /// Not the next version of its stream: an event is missing. Nothing changed.
    Gap,
}

impl ReadModel {
    /// The sequence of the last applied event.
    pub const fn sequence(&self) -> Option<Sequence> {
        self.sequence
    }

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.get(&id).and_then(ProjectStream::project)
    }

    pub fn thread(&self, id: ThreadId) -> Option<&Thread> {
        self.threads.get(&id).and_then(ThreadStream::thread)
    }

    /// A thread's stream, with its version, once it has an event.
    pub fn thread_stream(&self, id: ThreadId) -> Option<&ThreadStream> {
        self.threads.get(&id)
    }

    pub fn bot(&self, id: BotId) -> Option<&Bot> {
        self.bots.get(&id).and_then(BotStream::bot)
    }

    pub fn bots(&self) -> impl Iterator<Item = &Bot> {
        self.bots.values().filter_map(BotStream::bot)
    }

    pub fn projects(&self) -> impl Iterator<Item = &Project> {
        self.projects.values().filter_map(ProjectStream::project)
    }

    pub fn threads(&self) -> impl Iterator<Item = &Thread> {
        self.threads.values().filter_map(ThreadStream::thread)
    }

    pub fn apply(&mut self, recorded: &RecordedEvent) -> ApplyOutcome {
        if self.sequence.is_some_and(|s| recorded.sequence <= s) {
            return ApplyOutcome::AlreadyApplied;
        }
        let next = |version: Option<StreamVersion>| version.unwrap_or_default().next();
        let at = recorded.recorded_at;
        let folded = match &recorded.event {
            Event::Project { project, event } => {
                if next(self.projects.get(project).map(ProjectStream::version)) != recorded.version
                {
                    return ApplyOutcome::Gap;
                }
                self.projects
                    .entry(*project)
                    .or_insert_with(|| ProjectStream::new(*project))
                    .apply(event, at)
            }
            Event::Thread { thread, event } => {
                if next(self.threads.get(thread).map(ThreadStream::version)) != recorded.version {
                    return ApplyOutcome::Gap;
                }
                self.threads
                    .entry(*thread)
                    .or_insert_with(|| ThreadStream::new(*thread))
                    .apply(event, at)
            }
            Event::Bot { bot, event } => {
                if next(self.bots.get(bot).map(BotStream::version)) != recorded.version {
                    return ApplyOutcome::Gap;
                }
                let stream = self
                    .bots
                    .entry(*bot)
                    .or_insert_with(|| BotStream::new(*bot));
                let applied = stream.apply(event, at);
                if let (Ok(()), crate::BotEvent::TaskSubmitted { task, .. }, Some(origin)) = (
                    &applied,
                    event,
                    recorded
                        .origin
                        .as_ref()
                        .filter(|o| o.carries_foreign_work()),
                ) {
                    // The public log lacks the private receipt. Quarantine even
                    // a short path and never authorize from this projection.
                    let count = origin.on_behalf_of().len().saturating_sub(1).max(1);
                    stream.bind_peer_task(
                        *task,
                        recorded.command,
                        crate::Hops::new(u32::try_from(count).unwrap_or(u32::MAX)),
                    )
                } else {
                    applied
                }
            }
        };
        self.sequence = Some(recorded.sequence);
        match folded {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Ignored(reason),
        }
    }
}
