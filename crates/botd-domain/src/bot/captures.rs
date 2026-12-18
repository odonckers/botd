//! Captures: thoughts the person hands a bot, which the bot files.
//!
//! A capture is stored on the bot's stream before it is read, so it is not
//! lost when the bot is busy, the standing thread is replaced or the server
//! restarts. The bot reads it in its standing thread and files it as a note
//! on a task, a subtask or a task of its own. Until then it is unfiled, and
//! a replaced standing thread is handed it again.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::{InboxId, ProjectId, TaskId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::task::{JournalKind, JournalLine, Task, TaskPhase};
use crate::text::TextField;

use super::{Bot, BotEvent};

/// How a bot files a capture, with the words it files it in.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "filing", rename_all = "snake_case")]
pub enum FileAs {
    /// A line in the journal of a task that is open.
    Note { task: TaskId, note: String },
    /// A new part of the open task `parent`, which starts working at once.
    /// The caller mints `task`.
    Subtask {
        task: TaskId,
        parent: TaskId,
        title: String,
        brief: String,
    },
    /// A new task of its own, in the capture's project, which starts working
    /// at once. The caller mints `task`.
    Task {
        task: TaskId,
        title: String,
        brief: String,
    },
}

/// Where a filed capture went.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "filing", rename_all = "snake_case")]
pub enum Filed {
    Note { task: TaskId },
    Subtask { task: TaskId },
    Task { task: TaskId },
}

impl Filed {
    /// The task the capture became, or the task it was noted on.
    pub const fn task(&self) -> TaskId {
        match self {
            Self::Note { task } | Self::Subtask { task } | Self::Task { task } => *task,
        }
    }
}

impl fmt::Display for Filed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Note { task } => write!(f, "as a note on task {task}"),
            Self::Subtask { task } => write!(f, "as subtask {task}"),
            Self::Task { task } => write!(f, "as task {task}"),
        }
    }
}

/// A thought the person handed the bot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Capture {
    pub(crate) id: InboxId,
    pub(crate) text: String,
    pub(crate) project: Option<ProjectId>,
    pub(crate) stored_at: Timestamp,
    pub(crate) filed: Option<Filed>,
}

impl Capture {
    pub const fn id(&self) -> InboxId {
        self.id
    }

    /// The person's words.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The project the person named, which a task made from it runs in.
    pub const fn project(&self) -> Option<ProjectId> {
        self.project
    }

    pub const fn stored_at(&self) -> Timestamp {
        self.stored_at
    }

    /// Where the bot filed it, once it did.
    pub const fn filed(&self) -> Option<Filed> {
        self.filed
    }
}

impl FileAs {
    /// Whether `filed` is where this way of filing would put a capture, which
    /// is what asking again to file it must come to.
    fn lands_in(&self, filed: Filed, bot: &Bot) -> bool {
        match (self, filed) {
            (Self::Note { task, .. }, Filed::Note { task: at })
            | (Self::Task { task, .. }, Filed::Task { task: at }) => *task == at,
            (Self::Subtask { task, parent, .. }, Filed::Subtask { task: at }) => {
                *task == at && bot.task(at).is_some_and(|t| t.parent == Some(*parent))
            }
            _ => false,
        }
    }
}

impl Bot {
    /// Every capture, filed ones included.
    pub fn captures(&self) -> impl Iterator<Item = &Capture> {
        self.captures.values()
    }

    pub fn capture(&self, id: InboxId) -> Option<&Capture> {
        self.captures.get(&id)
    }

    /// The captures the bot has not filed, oldest first.
    pub fn unfiled_captures(&self) -> Vec<&Capture> {
        let mut found: Vec<&Capture> = self
            .captures
            .values()
            .filter(|c| c.filed.is_none())
            .collect();
        found.sort_by_key(|c| (c.stored_at, c.id));
        found
    }

    pub(super) fn store_capture(
        &self,
        capture: InboxId,
        text: &str,
        project: Option<ProjectId>,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.captures.get(&capture) {
            return if existing.text == text && existing.project == project {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        if self.standing.is_none() {
            return Err(Rejection::NoStandingThread);
        }
        TextField::Capture.check(text)?;
        if text.trim().is_empty() {
            return Err(Rejection::EmptyMessage);
        }
        Ok(vec![BotEvent::CaptureStored {
            capture,
            text: text.to_owned(),
            project,
        }])
    }

    pub(super) fn file_capture(
        &self,
        capture: InboxId,
        filing: &FileAs,
    ) -> Result<Vec<BotEvent>, Rejection> {
        let held = self
            .captures
            .get(&capture)
            .ok_or(Rejection::NoSuchCapture { capture })?;
        if let Some(filed) = held.filed {
            return if filing.lands_in(filed, self) {
                Ok(vec![])
            } else {
                Err(Rejection::CaptureFiled { capture, filed })
            };
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        match filing {
            FileAs::Note { task, note } => {
                self.open_task(*task)?;
                TextField::Note.check(note)?;
                if note.trim().is_empty() {
                    return Err(Rejection::EmptyMessage);
                }
                Ok(vec![
                    BotEvent::TaskNoted {
                        task: *task,
                        note: note.clone(),
                    },
                    BotEvent::CaptureFiled {
                        capture,
                        filed: Filed::Note { task: *task },
                    },
                ])
            }
            FileAs::Subtask {
                task,
                parent,
                title,
                brief,
            } => {
                let mut events = self.subtask(*task, *parent, title, brief)?;
                events.push(BotEvent::CaptureFiled {
                    capture,
                    filed: Filed::Subtask { task: *task },
                });
                Ok(events)
            }
            FileAs::Task { task, title, brief } => {
                if self.tasks.contains_key(task) {
                    return Err(Rejection::AlreadyExists);
                }
                TextField::Title.check(title)?;
                TextField::Brief.check(brief)?;
                if brief.trim().is_empty() {
                    return Err(Rejection::EmptyMessage);
                }
                Ok(vec![
                    BotEvent::TaskCreated {
                        task: *task,
                        title: title.clone(),
                        brief: brief.clone(),
                        project: held.project,
                    },
                    BotEvent::CaptureFiled {
                        capture,
                        filed: Filed::Task { task: *task },
                    },
                ])
            }
        }
    }

    /// Folds an event about the bot's captures, and the two that file one
    /// as a task of its own or a note.
    pub(super) fn apply_capture(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::CaptureStored {
                capture,
                text,
                project,
            } => {
                if self.captures.contains_key(capture) {
                    return Err(Ignored::CaptureExists(*capture));
                }
                self.captures.insert(
                    *capture,
                    Capture {
                        id: *capture,
                        text: text.clone(),
                        project: *project,
                        stored_at: at,
                        filed: None,
                    },
                );
            }
            BotEvent::CaptureFiled { capture, filed } => {
                let held = self
                    .captures
                    .get_mut(capture)
                    .ok_or(Ignored::CaptureNotFound(*capture))?;
                if held.filed.is_some() {
                    return Err(Ignored::CaptureFiled(*capture));
                }
                held.filed = Some(*filed);
            }
            BotEvent::TaskNoted { task, note } => {
                self.edit_open(*task, at)?.journal.push(JournalLine {
                    at,
                    kind: JournalKind::Note,
                    line: note.clone(),
                });
            }
            BotEvent::TaskCreated {
                task,
                title,
                brief,
                project,
            } => self.add_task(Task::new(
                *task,
                None,
                title,
                brief,
                *project,
                TaskPhase::Working,
                at,
            ))?,
            _ => {}
        }
        Ok(())
    }
}
