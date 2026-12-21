//! Handing a bot a thought: what a client's `capture` does.
//!
//! A capture lives on its bot's stream. Storing one commits `CaptureStored`
//! with the effect that puts it in the standing thread's inbox, so the
//! thought is durable the moment the call returns, whether or not the bot's
//! thread is running or the bot is busy. It stays among the bot's unfiled
//! captures until the bot files it.

use std::fmt::Write as _;

use botd_domain::{
    Bot, BotEngineCommand, BotId, BotName, Capture, CommandId, EngineCommand, Hops, INBOX_LIMIT,
    InboxId, InboxSource, Origin, ProjectSelector, Task, Thread, ThreadId,
};
use botd_store::Outcome;
use uuid::Uuid;

use crate::tasks::{Handed, SubmitError};
use crate::{Engine, EngineError, effects, stream};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d63_6170_7400_0000_0000_0001);

/// A thought a client hands a bot.
#[derive(Clone, Debug)]
pub struct CaptureRequest {
    pub bot: BotName,
    /// The thought, in the person's words.
    pub text: String,
    /// The project a task made from the thought runs in.
    pub project: Option<ProjectSelector>,
}

/// The capture a bot took, and the bot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Captured {
    pub capture: InboxId,
    pub bot: BotId,
}

impl Engine {
    /// Hands a bot a thought. The capture's id comes from `command`, so
    /// sending the same request again stores nothing more and answers the
    /// same capture.
    pub async fn capture(
        &self,
        command: CommandId,
        origin: Origin,
        request: CaptureRequest,
    ) -> Result<Captured, SubmitError> {
        if effects::is_derived(command) {
            return Err(EngineError::ReservedCommandId(command).into());
        }
        let bot = self.bot_named(&request.bot).await?;
        let project = match &request.project {
            Some(selector) => Some(self.resolve_project(selector, &origin).await?),
            None => None,
        };
        let capture = InboxId::from_uuid(Uuid::new_v5(&NAMESPACE, command.as_uuid().as_bytes()));
        let fact = BotEngineCommand::StoreCapture {
            capture,
            text: request.text,
            project,
        };
        let shared = std::sync::Arc::clone(&self.shared);
        match stream::bot_fact(&self.shared, bot, command, origin, move |s| {
            if !shared.bots.directory().human_target(bot) {
                return Err(botd_domain::Rejection::NotCreated);
            }
            s.decide(&fact)
        })
        .await?
        {
            Outcome::Accepted { .. } => Ok(Captured { capture, bot }),
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected {
                what: Handed::Thought,
                rejection,
            }),
        }
    }
}

/// The command that puts a capture in `thread`'s inbox, read as the thought
/// the person handed over.
pub(crate) fn capture_item(thread: ThreadId, bot: &Bot, capture: &Capture) -> EngineCommand {
    EngineCommand::QueueInbox {
        item: item_id(thread, capture.id()),
        source: InboxSource::Capture {
            capture: capture.id(),
        },
        text: capture_text(bot, capture),
        hops: Hops::ZERO,
    }
}

/// The command that queues `capture` for the standing thread `thread`, or
/// `None` when the bot filed it or the thread holds it already. A thread
/// made after the capture was stored queued it when it was made, and the
/// item's text lists the open tasks of that moment, so asking for it again
/// would not be the same item.
pub(crate) fn queue_capture(thread: &Thread, bot: &Bot, capture: InboxId) -> Option<EngineCommand> {
    let held = bot.capture(capture)?;
    let queued = thread.inbox_entry(item_id(thread.id(), capture)).is_some();
    (!queued && held.filed().is_none()).then(|| capture_item(thread.id(), bot, held))
}

/// The inbox item that carries `capture` to `thread`. One thread queues a
/// capture once: its text lists the open tasks of the moment, so a second
/// try would not be the same item.
pub(crate) fn item_id(thread: ThreadId, capture: InboxId) -> InboxId {
    effects::inbox_id(thread, "capture", capture.as_uuid())
}

/// The room kept for the line that says how many open tasks the list left
/// out, in characters.
const LEFT_OUT_ROOM: usize = 100;

/// What a bot reads when the person hands it a thought: the words, what to do
/// with them and the open tasks it may file them under. The list stops where
/// an inbox item has no more room, and says how many it left out.
fn capture_text(bot: &Bot, capture: &Capture) -> String {
    let id = capture.id();
    let opening = format!("The person handed you a thought (capture {id}):\n\n");
    let closing = format!(
        "\n\nFile it, once, with file_capture (capture \"{id}\"): as a `note` on one of your open \
         tasks, as a `subtask` of one, or as a `task` of its own. Do not leave it unfiled."
    );
    let head = format!("{opening}{}{closing}", capture.text());
    let open: Vec<&Task> = bot.open_tasks().collect();
    if open.is_empty() {
        return format!("{head}\n\nYou have no open tasks.");
    }
    let lead = "\n\nYour open tasks:";
    let used = head.chars().count() + lead.chars().count() + LEFT_OUT_ROOM;
    let room = INBOX_LIMIT.saturating_sub(used);
    let mut list = String::new();
    let mut length = 0;
    let mut listed = 0;
    for task in &open {
        let line = format!("\n- {}: {}", task.id(), task.title());
        length += line.chars().count();
        if length > room {
            break;
        }
        list.push_str(&line);
        listed += 1;
    }
    let mut text = format!("{head}{lead}{list}");
    if listed < open.len() {
        let _ = write!(
            text,
            "\n\n{} more are open; `botd tasks` lists them.",
            open.len() - listed
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use botd_domain::{
        BotEngineCommand, BotId, BotName, BotStream, ModelId, ModelSelection, PermissionMode,
        ProfileId, ProjectId, ThreadOrigin, ThreadSpec, ThreadStream, Tools,
    };

    use super::*;
    use crate::access::Directory;
    use crate::bots;

    const BOT: BotId = BotId::from_u128(0xb0);
    const STANDING: ThreadId = ThreadId::from_u128(0x77);

    fn declared() -> BotStream {
        let mut state = BotStream::new(BOT);
        let declare = BotEngineCommand::Declare {
            name: BotName::new("chief").unwrap(),
            description: String::new(),
            standing: STANDING,
            spec: ThreadSpec {
                project: ProjectId::from_u128(0x1),
                title: "chief".to_owned(),
                profile: ProfileId("fake".to_owned()),
                model: ModelSelection {
                    model: ModelId("m".to_owned()),
                    options: BTreeMap::default(),
                },
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::default(),
                ..ThreadSpec::for_test()
            },
        };
        apply(&mut state, &declare);
        state
    }

    fn apply(state: &mut BotStream, command: &BotEngineCommand) {
        for event in state.decide(command).unwrap() {
            state.apply(&event, botd_domain::Timestamp(1)).unwrap();
        }
    }

    fn store(state: &mut BotStream, capture: u128, text: &str) -> InboxId {
        let capture = InboxId::from_u128(capture);
        let command = BotEngineCommand::StoreCapture {
            capture,
            text: text.to_owned(),
            project: None,
        };
        apply(state, &command);
        capture
    }

    /// The standing thread as the bot's stream says it is made.
    fn made(state: &BotStream) -> ThreadStream {
        let mut thread = ThreadStream::new(STANDING);
        for command in bots::creation(state, STANDING, &Directory::empty()).unwrap() {
            for event in thread.decide_engine(&command).unwrap() {
                thread.apply(&event, botd_domain::Timestamp(1)).unwrap();
            }
        }
        thread
    }

    #[test]
    fn a_thread_made_after_the_capture_does_not_queue_it_a_second_time() {
        let mut state = declared();
        let capture = store(&mut state, 1, "Look at the seed list.");
        let bot = state.bot().unwrap();
        let thread = made(&state);
        let held = thread.thread().unwrap();
        // Made, the thread holds the capture, as its creation queued it.
        assert!(held.inbox_entry(item_id(STANDING, capture)).is_some());
        assert_eq!(queue_capture(held, bot, capture), None);

        // A task opened since changes the words the item would carry, and
        // the thread still holds the one it has.
        let mut later = state.clone();
        apply(
            &mut later,
            &BotEngineCommand::SubmitTask {
                after: Vec::new(),
                task: botd_domain::TaskId::from_u128(0x5),
                title: "Cut the release.".to_owned(),
                brief: "Cut it.".to_owned(),
                project: None,
            },
        );
        let bot = later.bot().unwrap();
        assert_eq!(queue_capture(held, bot, capture), None);
    }

    #[test]
    fn a_capture_a_thread_does_not_hold_is_queued_until_the_bot_files_it() {
        let mut state = declared();
        let mut thread = ThreadStream::new(STANDING);
        for command in bots::creation(&state, STANDING, &Directory::empty()).unwrap() {
            for event in thread.decide_engine(&command).unwrap() {
                thread.apply(&event, botd_domain::Timestamp(1)).unwrap();
            }
        }
        let capture = store(&mut state, 2, "Note this.");
        let bot = state.bot().unwrap();
        let held = thread.thread().unwrap();
        let Some(EngineCommand::QueueInbox {
            item, source, text, ..
        }) = queue_capture(held, bot, capture)
        else {
            panic!("the capture is queued");
        };
        assert_eq!(item, item_id(STANDING, capture));
        assert_eq!(source, InboxSource::Capture { capture });
        assert!(text.contains("Note this."), "{text}");
        assert_eq!(queue_capture(held, bot, InboxId::from_u128(9)), None);
    }

    #[test]
    fn the_list_of_open_tasks_is_counted_in_characters_and_says_what_it_left_out() {
        let mut state = declared();
        let capture = store(&mut state, 3, "Many tasks.");
        // Titles of multi-byte characters: a byte count would cut the list
        // far earlier than the room allows.
        for n in 0..300u128 {
            apply(
                &mut state,
                &BotEngineCommand::SubmitTask {
                    after: Vec::new(),
                    task: botd_domain::TaskId::from_u128(0x1000 + n),
                    title: "é".repeat(100),
                    brief: "Go.".to_owned(),
                    project: None,
                },
            );
        }
        let bot = state.bot().unwrap();
        let text = capture_text(bot, bot.capture(capture).unwrap());
        assert!(
            text.chars().count() <= INBOX_LIMIT,
            "{}",
            text.chars().count()
        );
        assert!(text.contains("more are open"), "{text}");
        let listed = text.matches("\n- ").count();
        assert!(listed > 20 && listed < 300, "{listed}");
    }
}
