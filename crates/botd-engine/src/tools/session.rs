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
    EngineCommand, FirstTurn, Hops, ItemId, LIST_SESSIONS_LIMIT, OPEN_SESSIONS_LIMIT, ProjectId,
    ProjectSelector, SessionList, SessionRow, SessionStarted, StartSession, StepKind, TextField,
    ThreadId, ThreadRole, TurnId, UserMessage, title_of,
};
use serde_json::json;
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
