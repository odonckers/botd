//! `start_session` and `list_sessions`: a bot's agent opens a plain session
//! on a project, or lists the plain sessions, through `bot`.
//!
//! What the bot may do is its `sessions` key: `start` opens sessions and
//! `manage` also lists them. A session a bot opens is an ordinary plain
//! session, written by the bot, with the bot recorded as the one that opened
//! it. It runs in the bot's own profile and model, with no wider a permission
//! mode and no more kinds of tool than the thread that asked, and a bot has
//! only a few of them open at once. The step can wait for the person's yes,
//! through `start_session` in `ask_before`.

use std::path::{Component, Path};

use botd_config::value::Sessions;
use botd_domain::{
    EngineCommand, FirstTurn, Hops, InboxSource, InboxState, ItemId, LIST_SESSIONS_LIMIT,
    MessageSession, OPEN_SESSIONS_LIMIT, ProjectId, ProjectSelector, ReadSession, SessionList,
    SessionRead, SessionRow, SessionStarted, StartSession, StepKind, StopSession, TEXT_LIMIT,
    TextField, ThreadId, ThreadRole, ThreadStream, TurnId, UserMessage, title_of,
};
use botd_store::PlainSession;
use serde_json::{Value, json};
use uuid::Uuid;

use super::gate::Verdict;
use super::plan::ThreadPlan;
use super::{AgentTool, Caller, NAMESPACE, ToolError};
use crate::tasks::SubmitError;
use crate::{Engine, effects};

impl Engine {
    pub(super) async fn start_session(
        &self,
        caller: &Caller,
        call: StartSession,
    ) -> Result<SessionStarted, ToolError> {
        self.allowed(caller, AgentTool::StartSession, Sessions::Start)?;
        call.check()
            .map_err(|rejection| ToolError::Invalid(format!("The {rejection}.")))?;
        let project = resolved(&call.project).await?;
        let title = call
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&call.prompt));
        let bot = caller.decl.name.as_str();
        let text = format!(
            "The bot `{bot}` opened this session for you to do this:\n\n{}",
            call.prompt
        );
        if TextField::Prompt.check(&text).is_err() {
            return Err(ToolError::Invalid(
                "The prompt is too long once the line that says which bot opened the session is \
                 put ahead of it."
                    .to_owned(),
            ));
        }
        let plan = caller.plan(None, None).await?;
        let asked = format!(
            "The bot `{bot}` asks to open a plain session in {project} ({title}).\n\n{}\nIt \
             starts on this prompt:\n\n{}",
            plan.shown(),
            call.prompt
        );
        let held = StartSession {
            project: project.clone(),
            title: Some(title.clone()),
            prompt: call.prompt,
        };
        self.within_limit(caller).await?;
        if let Some(held) = self
            .hold(
                caller,
                AgentTool::StartSession,
                &held,
                None,
                asked,
                Verdict::Free,
            )
            .await?
        {
            return Ok(SessionStarted::Waiting {
                decision: held.decision,
            });
        }
        let selector = ProjectSelector::Path { path: project };
        let project = self
            .resolve_project(&selector, &caller.origin)
            .await
            .map_err(|error| match error {
                SubmitError::ProjectNotFound(why) => ToolError::ProjectNotFound(why),
                SubmitError::Engine(_) => ToolError::Unavailable,
                other => ToolError::Invalid(format!("{other:?}")),
            })?;
        self.open_session(caller, plan, project, title, text).await
    }

    /// Makes the session and queues its first message in one step. The same
    /// call in the same turn, or the same approval, names the same thread
    /// and queues no second message.
    async fn open_session(
        &self,
        caller: &Caller,
        plan: ThreadPlan,
        project: ProjectId,
        title: String,
        text: String,
    ) -> Result<SessionStarted, ToolError> {
        let source = caller.source(&[
            b"session",
            project.as_uuid().as_bytes(),
            title.as_bytes(),
            text.as_bytes(),
        ]);
        let thread = ThreadId::from_uuid(source);
        let named =
            |what: &str| Uuid::new_v5(&NAMESPACE, &[source.as_bytes(), what.as_bytes()].concat());
        let first = FirstTurn {
            turn: TurnId::from_uuid(named("turn")),
            item: ItemId::from_uuid(named("prompt")),
            message: UserMessage {
                text,
                attachments: Vec::new(),
            },
            hops: Hops::ZERO,
        };
        let command = EngineCommand::CreateForBot {
            spec: plan.spec(project, title, Some(caller.bot_id())),
            role: ThreadRole::Session,
            first: Some(first),
        };
        let id = effects::derived("session", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(SessionStarted::Started { thread })
    }

    pub(super) async fn list_sessions(&self, caller: &Caller) -> Result<SessionList, ToolError> {
        self.allowed(caller, AgentTool::ListSessions, Sessions::Manage)?;
        let found = self
            .read(|r| r.plain_sessions(None, LIST_SESSIONS_LIMIT))
            .await?;
        let sessions = found
            .into_iter()
            .map(|s| SessionRow {
                id: s.id,
                title: s.title,
                project: s.root,
                last_activity_at: s.last_activity_at,
            })
            .collect();
        Ok(SessionList { sessions })
    }

    /// The plain session `id`, if the bot's `sessions` reaches it. With
    /// `start` that is a session the bot opened, and every other id, a thread
    /// of a bot or one that does not exist is refused in the same words, so
    /// the bot learns nothing of sessions it may not reach. With `manage`
    /// an id that is no plain session is refused as one nobody has.
    async fn reach(
        &self,
        caller: &Caller,
        tool: AgentTool,
        id: ThreadId,
    ) -> Result<(PlainSession, ThreadStream), ToolError> {
        let has = caller.decl.access.sessions;
        if has < Sessions::Start {
            return self.refuse_logged(
                caller,
                tool,
                ToolError::Refused(format!(
                    "Your `sessions` is `{}`. Ask the person to set `sessions = \"start\"` in \
                     your `[access]` table to reach sessions you opened, or \"manage\" for any \
                     plain session.",
                    has.as_str()
                )),
            );
        }
        let found = self
            .read(move |r| {
                let Some(row) = r.plain_session(id)? else {
                    return Ok(None);
                };
                Ok(Some((row, r.load::<ThreadStream>(id)?)))
            })
            .await?;
        let bot = caller.bot_id();
        match found {
            Some((row, stream)) if has >= Sessions::Manage || row.opened_by == Some(bot) => {
                Ok((row, stream))
            }
            _ if has < Sessions::Manage => self.refuse_logged(
                caller,
                tool,
                ToolError::Refused(format!(
                    "{id} is not a plain session you opened, and your `sessions` is `start`. Ask \
                     the person to set `sessions = \"manage\"` in your `[access]` table to reach \
                     any plain session."
                )),
            ),
            _ => Err(ToolError::Refused(format!(
                "No plain session has the id {id}. `bot sessions` lists them."
            ))),
        }
    }

    pub(super) async fn read_session(
        &self,
        caller: &Caller,
        call: ReadSession,
    ) -> Result<Value, ToolError> {
        let count = call.count().map_err(ToolError::Invalid)?;
        let (row, stream) = self
            .reach(caller, AgentTool::ReadSession, call.session)
            .await?;
        let asked = format!(
            "The bot `{}` asks to read the latest {count} messages of the session {} ({}) in {}.",
            caller.decl.name, row.id, row.title, row.root
        );
        if let Some(held) = self
            .gated(caller, AgentTool::ReadSession, &call, None, asked)
            .await?
        {
            return Ok(held.reply());
        }
        let thread = stream.thread().ok_or(ToolError::Unavailable)?;
        let mine = row.opened_by == Some(caller.bot_id());
        let read = SessionRead::of(thread, row.id, row.root, mine, count);
        serde_json::to_value(read).map_err(|_| ToolError::Unavailable)
    }

    pub(super) async fn message_session(
        &self,
        caller: &Caller,
        call: MessageSession,
    ) -> Result<Value, ToolError> {
        let (row, stream) = self
            .reach(caller, AgentTool::MessageSession, call.session)
            .await?;
        let session = row.id;
        let source = caller.source(&[b"session_message", call.text.as_bytes()]);
        let sender = caller.decl.name.as_str();
        let item = effects::inbox_id(session, "session_message", source);
        let framed = format!(
            "Message from bot `{sender}` (message {item}):\n\n{}",
            call.text
        );
        TextField::Message
            .require(&call.text)
            .map_err(|rejection| ToolError::Invalid(format!("The {rejection}.")))?;
        if framed.chars().count() > TEXT_LIMIT {
            return Err(ToolError::Invalid(format!(
                "The message is too long once the line that says which bot sent it is put ahead \
                 of it: {TEXT_LIMIT} characters at most."
            )));
        }
        if stream.thread().is_none_or(botd_domain::Thread::is_archived) {
            return Err(ToolError::Refused(format!(
                "The session {session} is archived and takes no messages. Ask the person to \
                 unarchive it."
            )));
        }
        let asked = format!(
            "The bot `{sender}` asks to send a message into the session {session} ({}) in {}:\n\n{}",
            row.title, row.root, call.text
        );
        if let Some(held) = self
            .gated(caller, AgentTool::MessageSession, &call, None, asked)
            .await?
        {
            return Ok(held.reply());
        }
        let command = EngineCommand::QueueInbox {
            item,
            source: InboxSource::BotMessage {
                from: caller.bot_id(),
            },
            text: framed,
            hops: Hops::ZERO,
        };
        let id = effects::derived("session_message", session, source);
        self.thread_fact(caller, session, id, command).await?;
        Ok(json!({"queued": true}))
    }

    pub(super) async fn stop_session(
        &self,
        caller: &Caller,
        call: StopSession,
    ) -> Result<Value, ToolError> {
        let (row, stream) = self
            .reach(caller, AgentTool::StopSession, call.session)
            .await?;
        let session = row.id;
        let asked = format!(
            "The bot `{}` asks to stop the work of the session {session} ({}) in {}: the turn that \
             runs is interrupted and the turns and messages that wait are dropped.",
            caller.decl.name, row.title, row.root
        );
        if let Some(held) = self
            .gated(caller, AgentTool::StopSession, &call, None, asked)
            .await?
        {
            return Ok(held.reply());
        }
        let thread = stream.thread().ok_or(ToolError::Unavailable)?;
        let busy = thread.in_flight_turn().is_some()
            || thread.next_queued_turn().is_some()
            || thread
                .inbox()
                .iter()
                .any(|e| thread.inbox_state(e) == InboxState::Pending);
        let source = caller.source(&[b"session_stop", session.as_uuid().as_bytes()]);
        let id = effects::derived("session_stop", session, source);
        self.thread_fact(caller, session, id, EngineCommand::StopWork)
            .await?;
        Ok(json!({"stopped": busy}))
    }

    /// Whether the bot's `sessions` reaches `needed`, and a step that records
    /// the refusal when it does not.
    fn allowed(&self, caller: &Caller, tool: AgentTool, needed: Sessions) -> Result<(), ToolError> {
        let has = caller.decl.access.sessions;
        if has >= needed {
            return Ok(());
        }
        self.refuse_logged(
            caller,
            tool,
            ToolError::Refused(format!(
                "Your `sessions` is `{}`. Ask the person to set `sessions = \"{}\"` in your \
                 `[access]` table.",
                has.as_str(),
                needed.as_str()
            )),
        )
    }

    /// Whether the bot has fewer sessions it opened open than it may.
    async fn within_limit(&self, caller: &Caller) -> Result<(), ToolError> {
        let bot = caller.bot_id();
        let open = self.read(move |r| r.open_sessions_of(bot)).await?;
        if open < OPEN_SESSIONS_LIMIT as u64 {
            return Ok(());
        }
        self.refuse_logged(
            caller,
            AgentTool::StartSession,
            ToolError::Refused(format!(
                "You already have {open} sessions open, the most a bot may. Wait for one to \
                 finish, or ask the person to archive one."
            )),
        )
    }

    /// Records that a call was refused for the bot's access or a limit, and
    /// hands the refusal back. Input that is not valid is not recorded: it
    /// is a mistake of the call and not a try at more than the bot has.
    fn refuse_logged<T>(
        &self,
        caller: &Caller,
        tool: AgentTool,
        error: ToolError,
    ) -> Result<T, ToolError> {
        self.shared.steps.record(
            caller
                .whose()
                .point(
                    StepKind::BotAccessRefused,
                    format!("{} refused: {error}", tool.name()),
                )
                .with_body(json!({"tool": tool.name()})),
        );
        Err(error)
    }
}

/// The folder at `path` as botd opens it: absolute, with no `..` part and its
/// links resolved, so that the session runs where the approval said.
async fn resolved(path: &str) -> Result<String, ToolError> {
    let folder = Path::new(path);
    if !folder.is_absolute() {
        return Err(ToolError::Invalid(
            "The project must be an absolute path.".to_owned(),
        ));
    }
    if folder.components().any(|c| c == Component::ParentDir) {
        return Err(ToolError::Invalid(
            "The project may not have a `..` part. Name the folder itself.".to_owned(),
        ));
    }
    let wanted = path.to_owned();
    let found = tokio::task::spawn_blocking(move || std::fs::canonicalize(&wanted))
        .await
        .map_err(|_| ToolError::Unavailable)?;
    let real = found.map_err(|_| {
        ToolError::ProjectNotFound(format!("{path} is not a folder on this machine."))
    })?;
    if !real.is_dir() {
        return Err(ToolError::ProjectNotFound(format!(
            "{path} is not a folder on this machine."
        )));
    }
    real.into_os_string()
        .into_string()
        .map_err(|_| ToolError::Invalid("The project's path is not text botd can show.".to_owned()))
}
