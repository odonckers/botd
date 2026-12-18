//! `bot new` and `bot sessions` for a bot's agent: opening a plain session
//! on a project, and listing the plain sessions the bot may see.
//!
//! What the bot may do is its `sessions` key: `start` opens sessions and
//! `manage` also lists every plain session. A session a bot opens is an
//! ordinary plain session, written by the bot, and runs in the bot's own
//! profile and model, with no wider a permission mode and no more kinds of
//! tool than the thread that asked. The step can wait for the person's yes,
//! through `start_session` in `ask_before`.

use std::fmt;

use botd_config::value::Sessions;
use botd_domain::{
    EngineCommand, FirstTurn, Hops, ItemId, ProjectId, ProjectSelector, SessionCall,
    SessionOutcome, SessionRow, StepKind, TextField, ThreadId, ThreadOrigin, ThreadRole,
    ThreadSpec, TurnId, UserMessage, title_of,
};
use serde_json::json;
use uuid::Uuid;

use super::{AgentTool, Caller, NAMESPACE, ToolError};
use crate::tasks::SubmitError;
use crate::{Engine, EngineError, effects};

/// Why a call about sessions was not done.
#[derive(Debug)]
pub enum SessionError {
    /// The bot's access, or the kind of thread asking, does not allow it.
    Forbidden(String),
    /// The call is not one that can be done as it stands.
    Invalid(String),
    /// The project is not a folder on the server's machine.
    ProjectNotFound(String),
    /// botd could not do it now.
    Unavailable,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forbidden(why) | Self::Invalid(why) | Self::ProjectNotFound(why) => {
                f.write_str(why)
            }
            Self::Unavailable => f.write_str("botd could not do that now."),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<ToolError> for SessionError {
    fn from(error: ToolError) -> Self {
        match error {
            ToolError::Refused(why) => Self::Forbidden(why),
            ToolError::Unavailable => Self::Unavailable,
        }
    }
}

impl From<SessionError> for ToolError {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Forbidden(why)
            | SessionError::Invalid(why)
            | SessionError::ProjectNotFound(why) => Self::Refused(why),
            SessionError::Unavailable => Self::Unavailable,
        }
    }
}

impl From<EngineError> for SessionError {
    fn from(error: EngineError) -> Self {
        ToolError::from(error).into()
    }
}

impl Engine {
    /// A call about sessions, as the server hands it over from `bot`: the
    /// thread that runs `bot` is the bot's own, in a turn.
    pub async fn sessions_for_agent(
        &self,
        thread: ThreadId,
        call: SessionCall,
    ) -> Result<SessionOutcome, SessionError> {
        let seat = self.seat(thread).await?;
        if !seat.audience.allows(AgentTool::StartSession) {
            return Err(SessionError::Forbidden(
                "This command is the bot's own: a worker opens no session. Say in your last \
                 message what should be opened, and your bot decides."
                    .to_owned(),
            ));
        }
        let caller = seat.in_turn(self).await?;
        self.session_call(&caller, call).await
    }

    pub(super) async fn session_call(
        &self,
        caller: &Caller,
        call: SessionCall,
    ) -> Result<SessionOutcome, SessionError> {
        let name = call_name(&call);
        let refused = |error: SessionError| {
            self.shared.steps.record(
                caller
                    .whose()
                    .point(
                        StepKind::BotAccessRefused,
                        format!("sessions refused: {error}"),
                    )
                    .with_body(json!({"call": name})),
            );
            error
        };
        call.check()
            .map_err(|rejection| refused(SessionError::Invalid(format!("The {rejection}."))))?;
        let allowed = caller.decl.access.sessions;
        let needed = match call {
            SessionCall::Start { .. } => Sessions::Start,
            SessionCall::List => Sessions::Manage,
        };
        if allowed < needed {
            return Err(refused(SessionError::Forbidden(format!(
                "Your `sessions` is `{}`. Ask the person to set `sessions = \"{}\"` in your \
                 `[access]` table.",
                allowed.as_str(),
                needed.as_str()
            ))));
        }
        match call {
            SessionCall::Start {
                project,
                title,
                prompt,
            } => self
                .start_session(caller, project, title, prompt)
                .await
                .map_err(|error| match error {
                    SessionError::Unavailable => error,
                    other => refused(other),
                }),
            SessionCall::List => self.list_sessions().await,
        }
    }

    async fn start_session(
        &self,
        caller: &Caller,
        project: String,
        title: Option<String>,
        prompt: String,
    ) -> Result<SessionOutcome, SessionError> {
        if let Err(rejection) = TextField::Prompt.require(&prompt) {
            return Err(SessionError::Invalid(format!(
                "The {rejection}. Say what the session should do."
            )));
        }
        let title = title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_of(&prompt));
        let asked = format!(
            "Open a plain session in {project} ({title}), which starts on this prompt:\n\n{prompt}"
        );
        let arguments = SessionCall::Start {
            project: project.clone(),
            title: Some(title.clone()),
            prompt: prompt.clone(),
        };
        if let Some(held) = self
            .gated(caller, AgentTool::StartSession, &arguments, None, asked)
            .await?
        {
            return Ok(SessionOutcome::Waiting {
                decision: held.decision,
            });
        }
        let selector = ProjectSelector::Path { path: project };
        let project = self
            .resolve_project(&selector, &caller.origin)
            .await
            .map_err(|error| match error {
                SubmitError::ProjectNotFound(why) => SessionError::ProjectNotFound(why),
                SubmitError::Engine(_) => SessionError::Unavailable,
                other => SessionError::Invalid(format!("{other:?}")),
            })?;
        self.open_session(caller, project, title, prompt).await
    }

    /// Makes the session and queues its first message in one step. The same
    /// call in the same turn, or the same approval, names the same thread
    /// and queues no second message.
    async fn open_session(
        &self,
        caller: &Caller,
        project: ProjectId,
        title: String,
        prompt: String,
    ) -> Result<SessionOutcome, SessionError> {
        let source = caller.source(&[
            b"session",
            project.as_uuid().as_bytes(),
            title.as_bytes(),
            prompt.as_bytes(),
        ]);
        let thread = ThreadId::from_uuid(source);
        let named =
            |what: &str| Uuid::new_v5(&NAMESPACE, &[source.as_bytes(), what.as_bytes()].concat());
        let spec = ThreadSpec {
            project,
            title,
            profile: caller.view.profile.clone(),
            model: caller.view.model.clone(),
            // No wider than the thread that asked, which is the mode the bot
            // runs in now.
            permission_mode: caller.view.permission_mode,
            tools: caller.view.tools.clone(),
            origin: ThreadOrigin::Session,
            ask_before: Vec::new(),
        };
        let bot = caller.decl.name.as_str();
        let first = FirstTurn {
            turn: TurnId::from_uuid(named("turn")),
            item: ItemId::from_uuid(named("prompt")),
            message: UserMessage {
                text: format!(
                    "The bot `{bot}` opened this session for you to do this:\n\n{prompt}"
                ),
                attachments: Vec::new(),
            },
            hops: Hops::ZERO,
        };
        let command = EngineCommand::CreateForBot {
            spec,
            role: ThreadRole::Session,
            first: Some(first),
        };
        let id = effects::derived("session", thread, source);
        self.thread_fact(caller, thread, id, command).await?;
        Ok(SessionOutcome::Started { thread })
    }

    /// Every plain session that is not archived, newest first. Only a bot
    /// that manages sessions asks, so there is nothing more to filter.
    async fn list_sessions(&self) -> Result<SessionOutcome, SessionError> {
        let (threads, projects) = self
            .read(|r| {
                let mut threads = Vec::new();
                let mut after = None;
                loop {
                    let page = r.threads(after, botd_store::MAX_PAGE)?;
                    let Some(last) = page.last().map(|t| t.id) else {
                        break;
                    };
                    after = Some(last);
                    threads.extend(page.into_iter().filter(|t| t.bot.is_none() && !t.archived));
                }
                let mut projects = Vec::new();
                let mut after = None;
                loop {
                    let page = r.projects(after, botd_store::MAX_PAGE)?;
                    let Some(last) = page.last().map(|p| p.id) else {
                        break;
                    };
                    after = Some(last);
                    projects.extend(page);
                }
                Ok((threads, projects))
            })
            .await?;
        let mut sessions: Vec<SessionRow> = threads
            .into_iter()
            .map(|t| SessionRow {
                id: t.id,
                title: t.title,
                project: projects
                    .iter()
                    .find(|p| p.id == t.project)
                    .map(|p| p.root.clone())
                    .unwrap_or_default(),
                last_activity_at: t.last_activity_at,
            })
            .collect();
        sessions.sort_by_key(|s| std::cmp::Reverse((s.last_activity_at, s.id)));
        Ok(SessionOutcome::Listed { sessions })
    }
}

const fn call_name(call: &SessionCall) -> &'static str {
    match call {
        SessionCall::Start { .. } => "start",
        SessionCall::List => "list",
    }
}
