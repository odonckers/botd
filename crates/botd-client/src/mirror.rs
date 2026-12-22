//! The client's copy of each subscription: a snapshot folded with every
//! later event, in order, with the same reducers the server uses.

use std::collections::BTreeSet;

use botd_domain::{DeltaChannel, ItemId, Sequence, ThreadEvent, ThreadId, ThreadStream, TurnId};
use botd_protocol::{ShellEvent, ShellSnapshot, ThreadRecord, ThreadSnapshot};

/// What a subscription shows, and how current it is.
#[derive(Clone, Debug)]
pub struct View<M> {
    pub sync: SyncState,
    /// `None` until the first snapshot arrives, after an authority change or
    /// log reset, and when the server refuses the subscription.
    pub mirror: Option<M>,
}

/// How current a [`View`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncState {
    /// Waiting for a snapshot or a resume.
    Syncing,
    /// Following the server.
    Live,
    /// The connection dropped. The mirror is what was last known.
    Stale,
    /// The server refused the subscription.
    Failed(String),
}

impl<M> Default for View<M> {
    fn default() -> Self {
        Self {
            sync: SyncState::Syncing,
            mirror: None,
        }
    }
}

/// A mirror's place in the log, and how it folds what its subscription
/// delivers.
pub trait Mirror: Clone + Send + Sync + 'static {
    /// The last log sequence folded in.
    fn sequence(&self) -> Option<Sequence>;
}

/// The shell subscription's mirror.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellMirror {
    pub sequence: Option<Sequence>,
    pub shell: ShellSnapshot,
}

impl Mirror for ShellMirror {
    fn sequence(&self) -> Option<Sequence> {
        self.sequence
    }
}

impl ShellMirror {
    pub(crate) fn apply(&mut self, sequence: Sequence, event: &ShellEvent) {
        for change in &event.changes {
            self.shell.apply(change);
        }
        self.sequence = Some(sequence);
    }
}

/// A thread subscription's mirror: the thread's transcript window as the
/// server folds it, and the text still streaming for items not yet
/// recorded.
#[derive(Clone, Debug)]
pub struct ThreadMirror {
    pub sequence: Option<Sequence>,
    /// Use [`ThreadStream::thread`]; `None` until the thread is created.
    /// It holds the latest turns: the first turn's ordinal says how many
    /// earlier ones the server left out.
    pub stream: ThreadStream,
    /// Command and tool items whose output body the mirror lacks: their
    /// output is empty or null. Fetch one with
    /// [`Client::item_output`](crate::Client::item_output).
    pub elided: BTreeSet<ItemId>,
    /// Text streaming for items, in the order it began. Best effort, and
    /// dropped once the item is recorded or closed or its turn settles.
    pub streaming: Vec<Streaming>,
}

/// Text streamed on one channel of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Streaming {
    pub turn: TurnId,
    pub item: ItemId,
    pub channel: DeltaChannel,
    pub text: String,
}

impl Mirror for ThreadMirror {
    fn sequence(&self) -> Option<Sequence> {
        self.sequence
    }
}

/// An event that does not follow the mirror's stream: it must start again
/// from a snapshot.
#[derive(Debug)]
pub(crate) struct Gap;

impl ThreadMirror {
    pub(crate) fn from_snapshot(sequence: Option<Sequence>, snapshot: &ThreadSnapshot) -> Self {
        // A snapshot carries no output bodies.
        let elided = snapshot
            .stream
            .thread()
            .map(|t| {
                t.items()
                    .iter()
                    .filter(|i| i.result().is_some())
                    .map(botd_domain::Item::id)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            sequence,
            stream: snapshot.stream.clone(),
            elided,
            streaming: Vec::new(),
        }
    }

    pub(crate) fn thread(&self) -> ThreadId {
        self.stream.id()
    }

    pub(crate) fn apply(&mut self, sequence: Sequence, record: &ThreadRecord) -> Result<(), Gap> {
        self.fold(record)?;
        self.sequence = Some(sequence);
        Ok(())
    }

    fn fold(&mut self, record: &ThreadRecord) -> Result<(), Gap> {
        if record.version != self.stream.version().next() {
            return Err(Gap);
        }
        let Some(event) = &record.event else {
            self.stream.skip();
            return Ok(());
        };
        // An event the reducer ignores still takes its version, as on the
        // server.
        let _ = self.stream.apply(event, record.recorded_at);
        match event {
            ThreadEvent::ItemRecorded { item, .. } | ThreadEvent::ItemClosed { item, .. } => {
                self.streaming.retain(|s| s.item != *item);
                if record.output_elided {
                    self.elided.insert(*item);
                }
            }
            ThreadEvent::TurnSettled { turn, .. } => {
                self.streaming.retain(|s| s.turn != *turn);
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn stream_delta(&mut self, delta: &botd_domain::Delta) {
        match self
            .streaming
            .iter_mut()
            .find(|s| s.item == delta.item && s.channel == delta.channel)
        {
            Some(streaming) => streaming.text.push_str(&delta.text),
            None => self.streaming.push(Streaming {
                turn: delta.turn,
                item: delta.item,
                channel: delta.channel,
                text: delta.text.clone(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use botd_domain::{
        CommandId, ModelId, ModelSelection, PermissionMode, ProfileId, ProjectId, StreamVersion,
        Timestamp,
    };

    use super::*;

    fn record(version: u64, event: Option<ThreadEvent>) -> ThreadRecord {
        ThreadRecord {
            version: StreamVersion(version),
            command: CommandId::from_u128(version.into()),
            recorded_at: Timestamp(0),
            origin: None,
            event,
            output_elided: false,
        }
    }

    #[test]
    fn an_event_this_build_cannot_read_takes_its_version() {
        let thread = ThreadId::from_u128(1);
        let snapshot = ThreadSnapshot {
            stream: ThreadStream::new(thread),
        };
        let mut mirror = ThreadMirror::from_snapshot(None, &snapshot);
        mirror.apply(Sequence(1), &record(1, None)).unwrap();
        let created = ThreadEvent::ThreadCreated {
            spec: botd_domain::ThreadSpec {
                project: ProjectId::from_u128(2),
                title: "t".to_owned(),
                profile: ProfileId("fake".to_owned()),
                model: ModelSelection {
                    model: ModelId("m".to_owned()),
                    options: std::collections::BTreeMap::default(),
                },
                permission_mode: PermissionMode::ApprovalRequired,
                tools: botd_domain::Tools::all(),
                origin: botd_domain::ThreadOrigin::Session,
                ..botd_domain::ThreadSpec::for_test()
            },
            role: botd_domain::ThreadRole::Session,
        };
        mirror
            .apply(Sequence(2), &record(2, Some(created)))
            .unwrap();
        assert_eq!(mirror.stream.version(), StreamVersion(2));
        assert_eq!(mirror.stream.thread().unwrap().title(), "t");
        assert!(mirror.apply(Sequence(3), &record(9, None)).is_err());
    }
}
