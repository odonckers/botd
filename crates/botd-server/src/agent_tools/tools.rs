//! The tools: their names, what an agent reads about them, how their
//! arguments are read, and the calls they make on the engine.

use std::str::FromStr;

use botd_domain::{PermissionMode, TaskReport, ThreadId};
use botd_engine::{Audience, Engine, StartWorker};
use serde_json::{Map, Value, json};

/// A tool of the endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tool {
    StartWorker,
    MessageThread,
    CreateSubtask,
    ReportTask,
}

impl Tool {
    const ALL: [Self; 4] = [
        Self::StartWorker,
        Self::MessageThread,
        Self::CreateSubtask,
        Self::ReportTask,
    ];

    /// The tools a thread of this audience may call, in the order they are
    /// listed.
    pub(super) fn offered(audience: Audience) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |tool| audience == Audience::Bot || !tool.standing_only())
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::StartWorker => "start_worker",
            Self::MessageThread => "message_thread",
            Self::CreateSubtask => "create_subtask",
            Self::ReportTask => "report_task",
        }
    }

    /// Only the bot's standing thread may call it.
    const fn standing_only(self) -> bool {
        matches!(self, Self::CreateSubtask | Self::ReportTask)
    }

    const fn description(self) -> &'static str {
        match self {
            Self::StartWorker => {
                "Start a worker thread for a task and give it a prompt. The worker reads the \
                 prompt and nothing else of this conversation, so write the whole assignment. \
                 When its turn ends you are told what it said last; do not poll for it."
            }
            Self::MessageThread => {
                "Send a message to another thread of this bot: its own thread, or a worker of \
                 one of its open tasks. It is read as the thread's next message, after its \
                 current turn."
            }
            Self::CreateSubtask => {
                "File a part of a task as a task of its own. The parent is done only when every \
                 subtask is."
            }
            Self::ReportTask => {
                "Report a task's progress or end: `status` for a line of progress, `done` when \
                 the work is complete and `failed` when it cannot be. Done refuses while a \
                 subtask is open."
            }
        }
    }

    /// The JSON Schema of the tool's arguments.
    fn schema(self) -> Value {
        let id = |what: &str| json!({"type": "string", "format": "uuid", "description": what});
        let text = |what: &str| json!({"type": "string", "description": what});
        match self {
            Self::StartWorker => json!({
                "type": "object",
                "properties": {
                    "prompt": text("What the worker should do, as a whole assignment."),
                    "task": id("The task the worker serves. Leave it out when you are a worker."),
                    "title": text("A line to show for the thread. Defaults to the prompt's first line."),
                    "permission_mode": {
                        "type": "string",
                        "enum": ["approval_required", "auto_accept_edits", "auto", "full_access"],
                        "description": "The worker's permission mode. It may not be wider than yours."
                    },
                },
                "required": ["prompt"],
            }),
            Self::MessageThread => json!({
                "type": "object",
                "properties": {
                    "thread": id("The thread to message."),
                    "text": text("The message."),
                },
                "required": ["thread", "text"],
            }),
            Self::CreateSubtask => json!({
                "type": "object",
                "properties": {
                    "parent": id("The open task this one is a part of."),
                    "title": text("A line to show for the subtask."),
                    "brief": text("What the subtask is."),
                },
                "required": ["parent", "title", "brief"],
            }),
            Self::ReportTask => json!({
                "type": "object",
                "properties": {
                    "task": id("The task."),
                    "report": {
                        "type": "string",
                        "enum": ["status", "done", "failed"],
                        "description": "What kind of report this is."
                    },
                    "text": text("The status line, the summary of what was done, or the reason it failed."),
                },
                "required": ["task", "report", "text"],
            }),
        }
    }

    /// What `tools/list` says of the tool.
    pub(super) fn listing(self) -> Value {
        json!({
            "name": self.name(),
            "description": self.description(),
            "inputSchema": self.schema(),
        })
    }

    /// Calls the tool as `caller`. `Err` is a sentence for the agent.
    pub(super) async fn call(
        self,
        engine: &Engine,
        caller: ThreadId,
        arguments: Option<Value>,
    ) -> Result<Value, String> {
        let args = Args::of(arguments)?;
        match self {
            Self::StartWorker => {
                let started = engine
                    .start_worker(
                        caller,
                        StartWorker {
                            prompt: args.text("prompt")?,
                            task: args.optional_id("task")?,
                            title: args.optional_text("title")?,
                            permission_mode: args.optional_mode("permission_mode")?,
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({"thread": started.thread, "task": started.task}))
            }
            Self::MessageThread => {
                let (thread, text) = (args.id("thread")?, args.text("text")?);
                engine
                    .message_thread(caller, thread, text)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({"queued": true}))
            }
            Self::CreateSubtask => {
                let (parent, title, brief) =
                    (args.id("parent")?, args.text("title")?, args.text("brief")?);
                let task = engine
                    .create_subtask(caller, parent, title, brief)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({"task": task}))
            }
            Self::ReportTask => {
                let task = args.id("task")?;
                let report = args.report()?;
                let phase = engine
                    .report_task(caller, task, report)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({"phase": phase}))
            }
        }
    }
}

/// The arguments of a call, read one named field at a time. A field that is
/// missing or of the wrong type is a sentence that names it.
struct Args(Map<String, Value>);

impl Args {
    fn of(arguments: Option<Value>) -> Result<Self, String> {
        match arguments {
            None | Some(Value::Null) => Ok(Self(Map::new())),
            Some(Value::Object(map)) => Ok(Self(map)),
            Some(_) => Err("The arguments must be an object.".to_owned()),
        }
    }

    fn field(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }

    fn optional_text(&self, name: &str) -> Result<Option<String>, String> {
        match self.field(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("`{name}` must be a string.")),
        }
    }

    fn text(&self, name: &str) -> Result<String, String> {
        self.optional_text(name)?
            .ok_or_else(|| format!("`{name}` is required."))
    }

    fn optional_id<T: FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        self.optional_text(name)?
            .map(|text| {
                text.parse()
                    .map_err(|_| format!("`{name}` must be an id, not `{text}`."))
            })
            .transpose()
    }

    fn id<T: FromStr>(&self, name: &str) -> Result<T, String> {
        self.optional_id(name)?
            .ok_or_else(|| format!("`{name}` is required."))
    }

    fn optional_mode(&self, name: &str) -> Result<Option<PermissionMode>, String> {
        self.optional_text(name)?
            .map(|text| {
                serde_json::from_value(Value::String(text.clone())).map_err(|_| {
                    format!(
                        "`{name}` must be `approval_required`, `auto_accept_edits`, `auto` or \
                         `full_access`, not `{text}`."
                    )
                })
            })
            .transpose()
    }

    fn report(&self) -> Result<TaskReport, String> {
        let text = self.text("text")?;
        match self.text("report")?.as_str() {
            "status" => Ok(TaskReport::Status { line: text }),
            "done" => Ok(TaskReport::Done { summary: text }),
            "failed" => Ok(TaskReport::Failed { reason: text }),
            other => Err(format!(
                "`report` must be `status`, `done` or `failed`, not `{other}`."
            )),
        }
    }
}
