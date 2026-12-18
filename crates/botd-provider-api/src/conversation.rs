//! A conversation as an append-only JSONL file, in the shape pi keeps its
//! sessions: every line is an entry with an id and the id of its parent, and
//! the newest line is the leaf. What the model sees is the path from the
//! leaf back to the root, so a rollback is one more line that points back
//! at an earlier entry, and nothing is ever rewritten.
//!
//! The file is botd's own record of the conversation: the adapter may not
//! reach botd's store, so the conversation lives here, under botd's data
//! folder, as plain text a person can read.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};

use botd_provider::domain::{NativeThreadRef, ThreadId, TurnId};
use serde::{Deserialize, Serialize};

/// The file format's version, written in the header.
const VERSION: u32 = 1;

/// One line of the file.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Line {
    pub id: u64,
    /// The entry this one continues. `None` only for the header.
    pub parent: Option<u64>,
    #[serde(flatten)]
    pub body: Body,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Body {
    /// The first line: which conversation, and which botd thread it serves.
    Header {
        version: u32,
        conversation: String,
        thread: String,
    },
    /// Where one of botd's turns starts. Its entries follow, up to the next
    /// marker.
    Turn {
        turn: String,
    },
    Message {
        message: Message,
    },
    /// A rollback: the entries after `parent` on the old path are no longer
    /// part of the conversation, and the next entry continues from here.
    Rollback {},
    /// A compaction: the model's summary of everything before it, which
    /// the next request starts from.
    Summary {
        text: String,
    },
}

/// One message of the conversation, in no provider's wire format.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reasoning: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        call_id: String,
        name: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// The arguments as the model wrote them, a JSON text.
    pub arguments: String,
}

/// A conversation file, read into memory and kept in step with the file.
pub struct Conversation {
    path: PathBuf,
    id: String,
    lines: Vec<Line>,
    leaf: u64,
}

/// Why a conversation could not be read or changed.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The file is not a conversation botd wrote.
    Corrupt(String),
    /// A turn the caller named is not on the conversation's current path.
    NoSuchTurn(TurnId),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Corrupt(why) => write!(f, "{why}"),
            Self::NoSuchTurn(turn) => write!(f, "the conversation has no turn {turn}"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The file of conversation `id` of `instance`, under botd's data folder.
/// The instance name is written as a folder name, so no name can climb out.
pub fn file_of(data_dir: &Path, instance: &str, id: &str) -> PathBuf {
    let safe: String = instance
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    data_dir
        .join("conversations")
        .join(safe.trim_start_matches('.'))
        .join(format!("{id}.jsonl"))
}

/// Whether `id` can only name a file in the conversations folder.
fn is_plain_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl Conversation {
    /// Starts a conversation for `thread`, writing its header.
    pub fn create(path: PathBuf, id: &str, thread: ThreadId) -> Result<Self, Error> {
        if !is_plain_id(id) {
            return Err(Error::Corrupt(format!("`{id}` is not a conversation id")));
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let header = Line {
            id: 0,
            parent: None,
            body: Body::Header {
                version: VERSION,
                conversation: id.to_owned(),
                thread: thread.to_string(),
            },
        };
        let mut file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)?;
        write_line(&mut file, &header)?;
        Ok(Self {
            path,
            id: id.to_owned(),
            lines: vec![header],
            leaf: 0,
        })
    }

    /// Reads a conversation file. A last line cut short by a crash is
    /// dropped, because nothing after it was ever written.
    pub fn open(path: PathBuf) -> Result<Self, Error> {
        let reader = BufReader::new(File::open(&path)?);
        let mut lines: Vec<Line> = Vec::new();
        let mut broken = None;
        for (n, text) in reader.lines().enumerate() {
            let text = text?;
            if text.trim().is_empty() {
                continue;
            }
            if broken.is_some() {
                return Err(Error::Corrupt(format!(
                    "{}: line {} is not an entry",
                    path.display(),
                    broken.unwrap_or(0)
                )));
            }
            match serde_json::from_str::<Line>(&text) {
                Ok(line) => lines.push(line),
                Err(_) => broken = Some(n + 1),
            }
        }
        let Some(Line {
            body: Body::Header {
                conversation: id, ..
            },
            ..
        }) = lines.first().cloned()
        else {
            return Err(Error::Corrupt(format!("{} has no header", path.display())));
        };
        let leaf = lines.last().map_or(0, |l| l.id);
        Ok(Self {
            path,
            id,
            lines,
            leaf,
        })
    }

    /// The reference botd records for the thread: the conversation's id.
    pub fn native_ref(&self) -> NativeThreadRef {
        NativeThreadRef(self.id.clone())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The botd thread the header names.
    pub fn thread(&self) -> Option<&str> {
        match &self.lines.first()?.body {
            Body::Header { thread, .. } => Some(thread),
            _ => None,
        }
    }

    /// Appends an entry that continues the leaf, and makes it the leaf.
    pub fn append(&mut self, body: Body) -> Result<u64, Error> {
        self.append_after(self.leaf, body)
    }

    fn append_after(&mut self, parent: u64, body: Body) -> Result<u64, Error> {
        let id = self.lines.last().map_or(0, |l| l.id) + 1;
        let line = Line {
            id,
            parent: Some(parent),
            body,
        };
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        write_line(&mut file, &line)?;
        self.lines.push(line);
        self.leaf = id;
        Ok(id)
    }

    /// The entries from the root to the leaf, which are the conversation as
    /// it stands.
    pub fn path_to_leaf(&self) -> Vec<&Line> {
        let mut path = Vec::new();
        let mut at = Some(self.leaf);
        while let Some(id) = at {
            let Some(line) = self.lines.iter().rev().find(|l| l.id == id) else {
                break;
            };
            path.push(line);
            at = line.parent;
        }
        path.reverse();
        path
    }

    /// What the next request starts from: the latest summary on the path,
    /// as a user message, then every message after it.
    pub fn context(&self) -> Vec<Message> {
        let path = self.path_to_leaf();
        let from = path
            .iter()
            .rposition(|l| matches!(l.body, Body::Summary { .. }));
        let mut messages = Vec::new();
        if let Some(i) = from
            && let Body::Summary { text } = &path[i].body
        {
            messages.push(Message::User {
                text: format!("The conversation so far, summarized by you earlier:\n\n{text}"),
            });
        }
        let rest = from.map_or(0, |i| i + 1);
        messages.extend(path[rest..].iter().filter_map(|l| match &l.body {
            Body::Message { message } => Some(message.clone()),
            _ => None,
        }));
        messages
    }

    /// Marks where a botd turn starts.
    pub fn begin_turn(&mut self, turn: TurnId) -> Result<u64, Error> {
        self.append(Body::Turn {
            turn: turn.to_string(),
        })
    }

    /// The last entry of `turn` on the current path: the entry before the
    /// next turn's marker, or the leaf for the newest turn.
    fn end_of(&self, turn: TurnId) -> Option<u64> {
        let path = self.path_to_leaf();
        let name = turn.to_string();
        let start = path
            .iter()
            .position(|l| matches!(&l.body, Body::Turn { turn } if *turn == name))?;
        let end = path[start + 1..]
            .iter()
            .position(|l| matches!(l.body, Body::Turn { .. }))
            .map_or(path.len() - 1, |i| start + i);
        Some(path[end].id)
    }

    /// Cuts the conversation back to the end of `turn`, or to its start,
    /// with one new line. The entries after it stay in the file.
    pub fn rollback(&mut self, target: Option<TurnId>) -> Result<(), Error> {
        let to = match target {
            Some(turn) => self.end_of(turn).ok_or(Error::NoSuchTurn(turn))?,
            None => 0,
        };
        self.append_after(to, Body::Rollback {})?;
        Ok(())
    }

    /// Writes a new conversation file holding the current path up to the end
    /// of `up_to`, or all of it, for another thread.
    pub fn fork(
        &self,
        path: PathBuf,
        id: &str,
        thread: ThreadId,
        up_to: Option<TurnId>,
    ) -> Result<Self, Error> {
        let end = match up_to {
            Some(turn) => self.end_of(turn).ok_or(Error::NoSuchTurn(turn))?,
            None => self.leaf,
        };
        let mut fork = Self::create(path, id, thread)?;
        let path_ids: Vec<&Line> = self.path_to_leaf();
        let stop = path_ids.iter().position(|l| l.id == end).unwrap_or(0);
        let mut file = OpenOptions::new().append(true).open(&fork.path)?;
        for line in path_ids.iter().take(stop + 1).skip(1) {
            write_line(&mut file, line)?;
            fork.lines.push((*line).clone());
            fork.leaf = line.id;
        }
        Ok(fork)
    }

    /// Records the model's summary of the conversation as it stands.
    pub fn summarize(&mut self, text: String) -> Result<(), Error> {
        self.append(Body::Summary { text })?;
        Ok(())
    }
}

fn write_line(file: &mut File, line: &Line) -> Result<(), Error> {
    let mut text = serde_json::to_string(line).map_err(|e| Error::Corrupt(e.to_string()))?;
    text.push('\n');
    file.write_all(text.as_bytes())?;
    Ok(())
}

/// Every conversation file of an instance, to find the one that serves a
/// thread.
pub fn find_by_thread(data_dir: &Path, instance: &str, thread: ThreadId) -> Option<Conversation> {
    let dir = file_of(data_dir, instance, "x").parent()?.to_owned();
    let wanted = thread.to_string();
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| Conversation::open(p).ok())
        .filter(|c| c.thread() == Some(wanted.as_str()))
        .max_by_key(|c| std::fs::metadata(c.path()).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> Body {
        Body::Message {
            message: Message::User {
                text: text.to_owned(),
            },
        }
    }

    fn texts(c: &Conversation) -> Vec<String> {
        c.context()
            .into_iter()
            .map(|m| match m {
                Message::User { text } => text,
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn started(dir: &Path) -> Conversation {
        Conversation::create(dir.join("c1.jsonl"), "c1", ThreadId::from_u128(1)).unwrap()
    }

    #[test]
    fn a_rollback_hides_later_turns_and_the_next_message_continues_from_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = started(dir.path());
        for (n, text) in ["one", "two", "three"].into_iter().enumerate() {
            c.begin_turn(TurnId::from_u128(n as u128 + 1)).unwrap();
            c.append(user(text)).unwrap();
        }
        c.rollback(Some(TurnId::from_u128(1))).unwrap();
        assert_eq!(texts(&c), ["one"]);
        c.begin_turn(TurnId::from_u128(4)).unwrap();
        c.append(user("four")).unwrap();
        assert_eq!(texts(&c), ["one", "four"]);
        // Nothing was rewritten: the file still holds every line.
        let reopened = Conversation::open(dir.path().join("c1.jsonl")).unwrap();
        assert_eq!(texts(&reopened), ["one", "four"]);
        let all = std::fs::read_to_string(dir.path().join("c1.jsonl")).unwrap();
        assert!(all.contains("three"));
        c.rollback(None).unwrap();
        assert_eq!(texts(&c).len(), 0);
    }

    #[test]
    fn a_turn_that_is_not_on_the_path_cannot_be_rolled_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = started(dir.path());
        c.begin_turn(TurnId::from_u128(1)).unwrap();
        assert!(matches!(
            c.rollback(Some(TurnId::from_u128(9))),
            Err(Error::NoSuchTurn(_))
        ));
    }

    #[test]
    fn a_fork_copies_the_path_up_to_a_turn_into_a_file_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = started(dir.path());
        for (n, text) in ["one", "two"].into_iter().enumerate() {
            c.begin_turn(TurnId::from_u128(n as u128 + 1)).unwrap();
            c.append(user(text)).unwrap();
        }
        let mut fork = c
            .fork(
                dir.path().join("c2.jsonl"),
                "c2",
                ThreadId::from_u128(2),
                Some(TurnId::from_u128(1)),
            )
            .unwrap();
        assert_eq!(texts(&fork), ["one"]);
        assert_eq!(fork.native_ref().0, "c2");
        fork.append(user("branch")).unwrap();
        assert_eq!(texts(&c), ["one", "two"]);
        let reopened = Conversation::open(dir.path().join("c2.jsonl")).unwrap();
        assert_eq!(texts(&reopened), ["one", "branch"]);
        assert_eq!(
            reopened.thread(),
            Some(ThreadId::from_u128(2).to_string().as_str())
        );
    }

    #[test]
    fn a_summary_replaces_everything_before_it_in_the_next_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = started(dir.path());
        c.begin_turn(TurnId::from_u128(1)).unwrap();
        c.append(user("one")).unwrap();
        c.summarize("they said one".to_owned()).unwrap();
        c.begin_turn(TurnId::from_u128(2)).unwrap();
        c.append(user("two")).unwrap();
        let context = texts(&c);
        assert_eq!(context.len(), 2);
        assert!(context[0].contains("they said one"));
        assert_eq!(context[1], "two");
    }

    #[test]
    fn a_last_line_cut_short_by_a_crash_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = started(dir.path());
        c.append(user("kept")).unwrap();
        let path = dir.path().join("c1.jsonl");
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"id\":9,\"parent\":2,\"type\":\"mess")
            .unwrap();
        let reopened = Conversation::open(path).unwrap();
        assert_eq!(texts(&reopened), ["kept"]);
    }

    #[test]
    fn an_instance_name_cannot_climb_out_of_the_conversations_folder() {
        let path = file_of(Path::new("/data/botd"), "../../etc", "c1");
        assert_eq!(path, Path::new("/data/botd/conversations/_.._etc/c1.jsonl"));
    }
}
