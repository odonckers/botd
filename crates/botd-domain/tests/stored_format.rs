//! Pins the stored form of every event variant and of every rejection.
//!
//! Stored events are kept forever, and a command receipt keeps its rejection,
//! so a change to any payload must fail here. If the change is intended, bump
//! `EVENT_SCHEMA_VERSION`, add an upcasting step to `Event::decode`, keep the
//! old golden file as a fixture the new build must still decode, and
//! regenerate this one with
//! `BOTD_UPDATE_GOLDEN=1 cargo test -p botd-domain --test stored_format`.
//!
//! The samples must reach every variant of every enum a payload holds, and
//! every optional field, which `the_samples_reach_all_stored_vocabulary`
//! checks.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use botd_domain::{
    ApprovalAction, Attachment, Attention, BotEvent, BotId, Capability, ClosedStatus, ContentHash,
    DecisionAnswer, DecisionEnd, DecisionId, DecisionKind, DecodeError, EVENT_SCHEMA_VERSION,
    Event, Feature, FileChange, FileChangeKind, Filed, FirstTurn, Gate, GatedTool, HandOffSpec,
    HandedFrom, HarnessContent, Hops, InboxId, InboxSource, ItemOutcome, ItemResult,
    NativeThreadRef, OrderKind, PermissionMode, Priming, ProfileId, ProjectEvent, Question,
    QuestionAnswer, Rejection, RequestAnswer, RequestDetails, RequestOption, RequestResolution,
    StreamId, TaskId, TaskOutcome, TaskPhase, TextField, ThreadEvent, ThreadOrigin, ThreadRole,
    ThreadSpec, ToolKind, Tools, TurnCheckpoint, TurnOutcome, TurnPhase, Usage, UserMessage,
};
use serde_json::{Value, json};
use support::{PROJECT, THREAD, choose, item, message, model, request, turn};

/// A bot, sampled from version 3 on.
const BOT: BotId = BotId::from_u128(0xb0);

/// The name each payload's `type` field carries. No wildcard, so a new
/// variant does not compile until it is named here.
fn variant(event: &Event) -> &'static str {
    match event {
        Event::Project { event, .. } => match event {
            ProjectEvent::ProjectCreated { .. } => "project_created",
            ProjectEvent::ProjectRenamed { .. } => "project_renamed",
            ProjectEvent::ProjectTrusted => "project_trusted",
            ProjectEvent::ProjectUntrusted => "project_untrusted",
            ProjectEvent::ProjectRemoved => "project_removed",
        },
        Event::Bot { event, .. } => match event {
            BotEvent::BotRegistered { .. } => "bot_registered",
            BotEvent::BotRenamed { .. } => "bot_renamed",
            BotEvent::BotDescribed { .. } => "bot_described",
            BotEvent::BotRevived => "bot_revived",
            BotEvent::BotRemoved => "bot_removed",
            BotEvent::StandingThreadOpened { .. } => "standing_thread_opened",
            BotEvent::TaskSubmitted { .. } => "task_submitted",
            BotEvent::TaskStarted { .. } => "task_started",
            BotEvent::TaskReported { .. } => "task_reported",
            BotEvent::TaskFinished { .. } => "task_finished",
            BotEvent::TaskCancelled { .. } => "task_cancelled",
            BotEvent::SubtaskCreated { .. } => "subtask_created",
            BotEvent::TaskOrdered { .. } => "task_ordered",
            BotEvent::TaskUnordered { .. } => "task_unordered",
            BotEvent::WorkerStarted { .. } => "worker_started",
            BotEvent::CaptureStored { .. } => "capture_stored",
            BotEvent::CaptureFiled { .. } => "capture_filed",
            BotEvent::TaskNoted { .. } => "task_noted",
            BotEvent::TaskCreated { .. } => "task_created",
            BotEvent::TaskHandedOff { .. } => "task_handed_off",
            BotEvent::TaskReceived { .. } => "task_received",
            BotEvent::HandedOffEnded { .. } => "handed_off_ended",
        },
        Event::Thread { event, .. } => match event {
            ThreadEvent::ThreadCreated { .. } => "thread_created",
            ThreadEvent::ThreadRenamed { .. } => "thread_renamed",
            ThreadEvent::ThreadArchived => "thread_archived",
            ThreadEvent::ThreadUnarchived => "thread_unarchived",
            ThreadEvent::PermissionModeSet { .. } => "permission_mode_set",
            ThreadEvent::ModelSet { .. } => "model_set",
            ThreadEvent::NativeThreadBound { .. } => "native_thread_bound",
            ThreadEvent::InboxQueued { .. } => "inbox_queued",
            ThreadEvent::InboxDropped { .. } => "inbox_dropped",
            ThreadEvent::DecisionRaised { .. } => "decision_raised",
            ThreadEvent::DecisionAnswered { .. } => "decision_answered",
            ThreadEvent::DecisionWithdrawn { .. } => "decision_withdrawn",
            ThreadEvent::TurnQueued { .. } => "turn_queued",
            ThreadEvent::TurnCancelled { .. } => "turn_cancelled",
            ThreadEvent::TurnStarting { .. } => "turn_starting",
            ThreadEvent::TurnPrimed { .. } => "turn_primed",
            ThreadEvent::TurnRunning { .. } => "turn_running",
            ThreadEvent::InterruptRequested { .. } => "interrupt_requested",
            ThreadEvent::ItemRecorded { .. } => "item_recorded",
            ThreadEvent::ItemClosed { .. } => "item_closed",
            ThreadEvent::RequestOpened { .. } => "request_opened",
            ThreadEvent::RequestResolved { .. } => "request_resolved",
            ThreadEvent::UsageRecorded { .. } => "usage_recorded",
            ThreadEvent::PromptDropped { .. } => "prompt_dropped",
            ThreadEvent::TurnFinishing { .. } => "turn_finishing",
            ThreadEvent::TurnSettled { .. } => "turn_settled",
        },
    }
}

/// Every enum variant and optional field the samples could reach, and those they did.
#[derive(Default)]
struct Vocab {
    all: BTreeSet<&'static str>,
    seen: BTreeSet<&'static str>,
}

/// Records which variant `$value` is. The arms are the only list of
/// variants: the match has no wildcard, so a new variant does not compile
/// until it is listed, and once listed it is part of `all` and needs a sample.
macro_rules! tag {
    ($vocab:expr, $value:expr, $ty:ident { $($variant:ident),* $(,)? }) => {{
        $vocab.all.extend([$(concat!(stringify!($ty), "::", stringify!($variant))),*]);
        let name = match $value {
            $($ty::$variant { .. } => concat!(stringify!($ty), "::", stringify!($variant))),*
        };
        $vocab.seen.insert(name);
    }};
}

impl Vocab {
    /// Records an optional field or a flag, which some sample must set.
    fn field(&mut self, name: &'static str, set: bool) {
        self.all.insert(name);
        if set {
            self.seen.insert(name);
        }
    }

    fn event(&mut self, event: &Event) {
        tag!(
            self,
            event,
            Event {
                Project,
                Thread,
                Bot
            }
        );
        match event {
            Event::Project { event, .. } => tag!(
                self,
                event,
                ProjectEvent {
                    ProjectCreated,
                    ProjectRenamed,
                    ProjectTrusted,
                    ProjectUntrusted,
                    ProjectRemoved
                }
            ),
            Event::Thread { event, .. } => self.thread_event(event),
            Event::Bot { event, .. } => tag!(
                self,
                event,
                BotEvent {
                    BotRegistered,
                    BotRenamed,
                    BotDescribed,
                    BotRevived,
                    BotRemoved,
                    StandingThreadOpened,
                    TaskSubmitted,
                    TaskStarted,
                    TaskReported,
                    TaskFinished,
                    TaskCancelled,
                    SubtaskCreated,
                    TaskOrdered,
                    TaskUnordered,
                    WorkerStarted,
                    CaptureStored,
                    CaptureFiled,
                    TaskNoted,
                    TaskCreated,
                    TaskHandedOff,
                    TaskReceived,
                    HandedOffEnded
                }
            ),
        }
        match event {
            Event::Bot {
                event: BotEvent::TaskSubmitted { project, .. },
                ..
            } => self.field("TaskSubmitted.project", project.is_some()),
            Event::Bot {
                event: BotEvent::TaskCreated { project, .. },
                ..
            } => self.field("TaskCreated.project", project.is_some()),
            Event::Bot {
                event: BotEvent::CaptureStored { project, .. },
                ..
            } => self.field("CaptureStored.project", project.is_some()),
            Event::Bot {
                event: BotEvent::CaptureFiled { filed, .. },
                ..
            } => tag!(
                self,
                filed,
                Filed {
                    Note,
                    Subtask,
                    Task
                }
            ),
            Event::Bot {
                event: BotEvent::TaskFinished { outcome, .. },
                ..
            } => tag!(self, outcome, TaskOutcome { Done, Failed }),
            Event::Bot {
                event: BotEvent::TaskOrdered { kind, .. },
                ..
            } => tag!(
                self,
                kind,
                OrderKind {
                    StartAfter,
                    FinishAfter
                }
            ),
            Event::Bot {
                event: BotEvent::WorkerStarted { spec, .. },
                ..
            } => self.created(&spec.tools, spec.origin, ThreadRole::Session),
            _ => {}
        }
    }

    fn created(&mut self, tools: &Tools, origin: ThreadOrigin, role: ThreadRole) {
        tag!(self, origin, ThreadOrigin { Session, Ask });
        tag!(
            self,
            role,
            ThreadRole {
                Session,
                Standing,
                Worker,
                Unknown
            }
        );
        for kind in tools.iter() {
            tag!(
                self,
                kind,
                ToolKind {
                    Web,
                    Read,
                    Edit,
                    Shell
                }
            );
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one line for each variant, so that a new one fails to compile here"
    )]
    fn thread_event(&mut self, event: &ThreadEvent) {
        tag!(
            self,
            event,
            ThreadEvent {
                ThreadCreated,
                ThreadRenamed,
                ThreadArchived,
                ThreadUnarchived,
                PermissionModeSet,
                ModelSet,
                NativeThreadBound,
                InboxQueued,
                InboxDropped,
                DecisionRaised,
                DecisionAnswered,
                DecisionWithdrawn,
                TurnQueued,
                TurnCancelled,
                TurnStarting,
                TurnPrimed,
                TurnRunning,
                InterruptRequested,
                ItemRecorded,
                ItemClosed,
                RequestOpened,
                RequestResolved,
                UsageRecorded,
                PromptDropped,
                TurnFinishing,
                TurnSettled,
            }
        );
        if let ThreadEvent::ThreadCreated { spec, role } = event {
            self.created(&spec.tools, spec.origin, *role);
        }
        match event {
            ThreadEvent::ThreadCreated {
                spec:
                    ThreadSpec {
                        model,
                        permission_mode,
                        ..
                    },
                ..
            }
            | ThreadEvent::TurnStarting {
                model,
                permission_mode,
                ..
            } => {
                self.field("ModelSelection.options", !model.options.is_empty());
                self.permission_mode(*permission_mode);
            }
            ThreadEvent::PermissionModeSet { mode } => self.permission_mode(*mode),
            ThreadEvent::ModelSet { model } => {
                self.field("ModelSelection.options", !model.options.is_empty());
            }
            ThreadEvent::TurnQueued {
                message,
                carries,
                hops,
                ..
            } => {
                self.field("UserMessage.attachments", !message.attachments.is_empty());
                self.field("TurnQueued.carries", carries.is_some());
                self.field("TurnQueued.hops", !hops.is_zero());
            }
            ThreadEvent::InboxQueued { source, hops, .. } => {
                self.field("InboxQueued.hops", !hops.is_zero());
                tag!(
                    self,
                    source,
                    InboxSource {
                        Task,
                        WorkerResult,
                        Message,
                        BotMessage,
                        Escalation,
                        HandedOff,
                        TaskOrder,
                        Capture,
                        Answer,
                        Restart
                    }
                );
            }
            ThreadEvent::DecisionRaised {
                kind,
                task,
                options,
                ..
            } => {
                tag!(
                    self,
                    kind,
                    DecisionKind {
                        Question,
                        Approval,
                        Attention
                    }
                );
                if let Some(cause) = kind.attention() {
                    tag!(
                        self,
                        cause,
                        Attention {
                            MemoryUnreachable,
                            CaptureUnfiled,
                            HopLimit
                        }
                    );
                }
                self.field("DecisionRaised.task", task.is_some());
                self.field("DecisionRaised.options", !options.is_empty());
            }
            ThreadEvent::DecisionAnswered { answer, .. } => {
                tag!(self, answer, DecisionAnswer { Choose, Text });
            }
            ThreadEvent::ItemRecorded {
                content, outcome, ..
            } => {
                self.content(content);
                self.field("ItemRecorded.outcome", outcome.is_some());
                self.field("ItemRecorded in progress", outcome.is_none());
                if let Some(outcome) = outcome {
                    self.outcome(outcome);
                }
            }
            ThreadEvent::ItemClosed { outcome, .. } => self.outcome(outcome),
            ThreadEvent::RequestOpened { details, .. } => self.details(details),
            ThreadEvent::RequestResolved { resolution, .. } => self.resolution(resolution),
            ThreadEvent::TurnFinishing { outcome, .. } => tag!(
                self,
                outcome,
                TurnOutcome {
                    Completed,
                    Interrupted,
                    Failed
                }
            ),
            ThreadEvent::TurnSettled { checkpoint, .. } => tag!(
                self,
                checkpoint,
                TurnCheckpoint {
                    Captured,
                    Failed,
                    NotCaptured
                }
            ),
            ThreadEvent::ThreadRenamed { .. }
            | ThreadEvent::ThreadArchived
            | ThreadEvent::ThreadUnarchived
            | ThreadEvent::TurnCancelled { .. }
            | ThreadEvent::InboxDropped { .. }
            | ThreadEvent::DecisionWithdrawn { .. }
            | ThreadEvent::TurnPrimed { .. }
            | ThreadEvent::TurnRunning { .. }
            | ThreadEvent::InterruptRequested { .. }
            | ThreadEvent::UsageRecorded { .. }
            | ThreadEvent::NativeThreadBound { .. }
            | ThreadEvent::PromptDropped { .. } => {}
        }
    }

    fn permission_mode(&mut self, mode: PermissionMode) {
        tag!(
            self,
            mode,
            PermissionMode {
                ApprovalRequired,
                AutoAcceptEdits,
                Auto,
                FullAccess
            }
        );
    }

    fn outcome(&mut self, outcome: &ItemOutcome) {
        tag!(
            self,
            outcome.status,
            ClosedStatus {
                Completed,
                Failed,
                Interrupted
            }
        );
        self.field("ItemOutcome.result", outcome.result.is_some());
        self.field("ItemOutcome without a result", outcome.result.is_none());
        if let Some(result) = &outcome.result {
            self.result(result);
        }
    }

    fn content(&mut self, content: &HarnessContent) {
        tag!(
            self,
            content,
            HarnessContent {
                AssistantMessage,
                Reasoning,
                Command,
                FileChange,
                Tool,
                Plan
            }
        );
        if let HarnessContent::FileChange { files } = content {
            for file in files {
                tag!(
                    self,
                    file.change,
                    FileChangeKind {
                        Add,
                        Modify,
                        Delete
                    }
                );
            }
        }
    }

    fn result(&mut self, result: &ItemResult) {
        tag!(self, result, ItemResult { Command, Tool });
        match result {
            ItemResult::Command { exit_code, .. } => {
                self.field("ItemResult::Command.exit_code", exit_code.is_some());
            }
            ItemResult::Tool { is_error, .. } => {
                self.field("ItemResult::Tool.is_error", *is_error);
                self.field("ItemResult::Tool without is_error", !*is_error);
            }
        }
    }

    fn details(&mut self, details: &RequestDetails) {
        tag!(self, details, RequestDetails { Approval, Question });
        match details {
            RequestDetails::Approval {
                action, options, ..
            } => {
                tag!(
                    self,
                    action,
                    ApprovalAction {
                        Command,
                        FileChange,
                        FileRead,
                        Tool,
                        Other
                    }
                );
                self.options(options);
            }
            RequestDetails::Question { questions } => {
                for q in questions {
                    self.field("Question.options", !q.options.is_empty());
                    self.field("Question.multi_select", q.multi_select);
                    self.field("Question.free_text", q.free_text);
                    self.options(&q.options);
                }
            }
        }
    }

    fn options(&mut self, options: &[RequestOption]) {
        for o in options {
            self.field("RequestOption.description", o.description.is_some());
        }
    }

    fn resolution(&mut self, resolution: &RequestResolution) {
        tag!(
            self,
            resolution,
            RequestResolution {
                Answered,
                Withdrawn,
                Expired
            }
        );
        if let RequestResolution::Answered { answer } = resolution {
            tag!(self, answer, RequestAnswer { Choose, Answers });
            if let RequestAnswer::Answers { answers } = answer {
                for a in answers.values() {
                    self.field("QuestionAnswer.selected", !a.selected.is_empty());
                    self.field("QuestionAnswer.text", a.text.is_some());
                }
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one line for each variant, so that a new one fails to compile here"
    )]
    fn rejection(&mut self, rejection: &Rejection) {
        tag!(
            self,
            rejection,
            Rejection {
                NotCreated,
                AlreadyExists,
                Removed,
                TurnNotFound,
                RequestNotFound,
                WrongPhase,
                AnotherTurnUnsettled,
                NotNextInQueue,
                RequestNotOpen,
                AnswerDoesNotFit,
                ItemNotFound,
                ItemConflict,
                ResultMissing,
                ProgressNotStored,
                EmptyMessage,
                ProfileNotConfigured,
                HarnessLacks,
                NoSuchTask,
                TaskNotOpen,
                OpenSubtasks,
                HandedOffOpen,
                TaskWaiting,
                OrderLoop,
                TooManyLinks,
                ControlCharacter,
                TooLong,
                TooManyWorkers,
                WorkersTooDeep,
                NoStandingThread,
                InboxItemNotFound,
                InboxItemNotPending,
                NotNextInInbox,
                NoSuchDecision,
                DecisionNotOpen,
                DecisionNotAnswerable,
                OptionNotOffered,
                TooManyOptions,
                TooManyDecisions,
                NoSuchCapture,
                CaptureFiled,
            }
        );
        if let Rejection::DecisionNotOpen { ended, .. } = rejection {
            tag!(
                self,
                ended,
                DecisionEnd {
                    Answered,
                    Withdrawn
                }
            );
        }
        if let Rejection::CaptureFiled { filed, .. } = rejection {
            tag!(
                self,
                filed,
                Filed {
                    Note,
                    Subtask,
                    Task
                }
            );
        }
        if let Rejection::TooLong { field, .. } = rejection {
            tag!(
                self,
                field,
                TextField {
                    Title,
                    StatusLine,
                    Brief,
                    Prompt,
                    Summary,
                    Reason,
                    Message,
                    Question,
                    Approval,
                    Option,
                    Answer,
                    Capture,
                    Note,
                    SettingKey,
                    Setting,
                    Soul,
                    Path
                }
            );
        }
        if let Rejection::TaskNotOpen { phase, .. } = rejection {
            tag!(
                self,
                phase,
                TaskPhase {
                    Queued,
                    Working,
                    Done,
                    Failed,
                    Cancelled
                }
            );
        }
        if let Rejection::HarnessLacks { capability, .. } = rejection {
            tag!(
                self,
                capability,
                Capability {
                    Feature,
                    PermissionMode
                }
            );
        }
        if let Rejection::WrongPhase { phase, .. } = rejection {
            tag!(
                self,
                phase,
                TurnPhase {
                    Queued,
                    Starting,
                    Running,
                    WaitingOnUser,
                    Finishing,
                    Completed,
                    Interrupted,
                    Failed,
                    Cancelled
                }
            );
        }
    }
}

fn project(event: ProjectEvent) -> Event {
    Event::Project {
        project: PROJECT,
        event,
    }
}

/// A thread started by `botd ask`, sampled from version 2 on.
const ASK: botd_domain::ThreadId = botd_domain::ThreadId::from_u128(0xa5);

/// A bot's standing thread, sampled from version 3 on.
const STANDING: botd_domain::ThreadId = botd_domain::ThreadId::from_u128(0xb1);

/// A bot's worker thread, and the task it serves, sampled from version 3 on.
const WORKER: botd_domain::ThreadId = botd_domain::ThreadId::from_u128(0xb2);

/// A thread whose role this build does not know.
const FUTURE: botd_domain::ThreadId = botd_domain::ThreadId::from_u128(0xb3);
const TASK: TaskId = TaskId::from_u128(0x7a);
const INBOX: InboxId = InboxId::from_u128(0x1b0);
const CAPTURE: InboxId = InboxId::from_u128(0xca);
const DECISION: DecisionId = DecisionId::from_u128(0xd1);

fn bot(event: BotEvent) -> Event {
    Event::Bot { bot: BOT, event }
}

fn thread(event: ThreadEvent) -> Event {
    Event::Thread {
        thread: THREAD,
        event,
    }
}

fn item_recorded(content: HarnessContent, outcome: Option<ItemOutcome>) -> Event {
    thread(ThreadEvent::ItemRecorded {
        turn: turn(0),
        item: item(1),
        content,
        outcome,
    })
}

fn ended(status: ClosedStatus, result: Option<ItemResult>) -> ItemOutcome {
    ItemOutcome { status, result }
}

fn option(id: &str, description: Option<&str>) -> RequestOption {
    RequestOption {
        id: id.to_owned(),
        label: id.to_uppercase(),
        description: description.map(str::to_owned),
    }
}

fn approval_opened(
    n: u8,
    action: ApprovalAction,
    summary: &str,
    options: Vec<RequestOption>,
) -> Event {
    thread(ThreadEvent::RequestOpened {
        turn: turn(0),
        request: request(n),
        details: RequestDetails::Approval {
            action,
            summary: summary.to_owned(),
            options,
        },
    })
}

fn item_closed(status: ClosedStatus, result: Option<ItemResult>) -> Event {
    thread(ThreadEvent::ItemClosed {
        turn: turn(0),
        item: item(1),
        outcome: ItemOutcome { status, result },
    })
}

/// The SHA-256 of `hello`.
const HELLO_SHA256: &str =
    "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

fn answered(n: u8, answer: RequestAnswer) -> Event {
    thread(ThreadEvent::RequestResolved {
        turn: turn(0),
        request: request(n),
        resolution: RequestResolution::Answered { answer },
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "a data table with one sample per variant"
)]
fn samples() -> Vec<Event> {
    let mut opus = model("opus");
    opus.options = BTreeMap::from([("effort".to_owned(), "high".to_owned())]);
    let claude = ProfileId("claude".to_owned());
    let allow_deny = || vec![option("allow", None), option("deny", None)];
    vec![
        project(ProjectEvent::ProjectCreated {
            title: "botd".to_owned(),
            root: "/home/me/botd".to_owned(),
        }),
        project(ProjectEvent::ProjectRenamed {
            title: "botd rust".to_owned(),
        }),
        project(ProjectEvent::ProjectTrusted),
        project(ProjectEvent::ProjectUntrusted),
        project(ProjectEvent::ProjectRemoved),
        thread(ThreadEvent::ThreadCreated {
            spec: ThreadSpec {
                project: PROJECT,
                title: "fix the parser".to_owned(),
                profile: claude.clone(),
                model: opus.clone(),
                permission_mode: PermissionMode::ApprovalRequired,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ..ThreadSpec::for_test()
            },
            role: ThreadRole::Session,
        }),
        Event::Thread {
            thread: STANDING,
            event: ThreadEvent::ThreadCreated {
                spec: ThreadSpec {
                    project: PROJECT,
                    title: "chief".to_owned(),
                    profile: claude.clone(),
                    model: opus.clone(),
                    permission_mode: PermissionMode::Auto,
                    tools: Tools::all(),
                    origin: ThreadOrigin::Session,
                    ..ThreadSpec::for_test()
                },
                role: ThreadRole::Standing { bot: BOT },
            },
        },
        bot(BotEvent::BotRegistered {
            name: "chief".parse().unwrap(),
        }),
        bot(BotEvent::BotRenamed {
            name: "boss".parse().unwrap(),
        }),
        bot(BotEvent::BotDescribed {
            description: "Your first bot.".to_owned(),
        }),
        bot(BotEvent::StandingThreadOpened {
            thread: STANDING,
            spec: ThreadSpec {
                project: PROJECT,
                title: "chief".to_owned(),
                profile: claude.clone(),
                model: opus.clone(),
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ..ThreadSpec::for_test()
            },
        }),
        bot(BotEvent::BotRemoved),
        bot(BotEvent::BotRevived),
        Event::Thread {
            thread: ASK,
            event: ThreadEvent::ThreadCreated {
                spec: ThreadSpec {
                    project: PROJECT,
                    title: "what does git rerere do".to_owned(),
                    profile: claude.clone(),
                    model: opus.clone(),
                    permission_mode: PermissionMode::Auto,
                    tools: [ToolKind::Web, ToolKind::Read].into_iter().collect(),
                    origin: ThreadOrigin::Ask,
                    ..ThreadSpec::for_test()
                },
                role: ThreadRole::Session,
            },
        },
        thread(ThreadEvent::ThreadRenamed {
            title: "parser".to_owned(),
        }),
        thread(ThreadEvent::ThreadArchived),
        thread(ThreadEvent::ThreadUnarchived),
        thread(ThreadEvent::PermissionModeSet {
            mode: PermissionMode::AutoAcceptEdits,
        }),
        thread(ThreadEvent::PermissionModeSet {
            mode: PermissionMode::Auto,
        }),
        thread(ThreadEvent::PermissionModeSet {
            mode: PermissionMode::FullAccess,
        }),
        thread(ThreadEvent::ModelSet {
            model: model("sonnet"),
        }),
        thread(ThreadEvent::TurnQueued {
            turn: turn(0),
            item: item(0),
            message: UserMessage {
                text: "make the tests pass".to_owned(),
                attachments: vec![Attachment {
                    hash: HELLO_SHA256.parse().unwrap(),
                    name: "log.txt".to_owned(),
                    media_type: "text/plain".to_owned(),
                }],
            },
            carries: None,
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::TurnQueued {
            turn: turn(1),
            item: item(2),
            message: message("and then commit"),
            carries: None,
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::TurnCancelled { turn: turn(1) }),
        thread(ThreadEvent::TurnStarting {
            turn: turn(0),
            profile: claude.clone(),
            model: opus.clone(),
            permission_mode: PermissionMode::ApprovalRequired,
        }),
        thread(ThreadEvent::TurnPrimed {
            turn: turn(0),
            priming: Priming {
                decision_id: "01934f6a-0000-7000-8000-000000000000".to_owned(),
                refs: vec!["0193a1b2".to_owned()],
            },
        }),
        thread(ThreadEvent::TurnRunning { turn: turn(0) }),
        thread(ThreadEvent::InterruptRequested { turn: turn(0) }),
        item_recorded(
            HarnessContent::AssistantMessage {
                text: "Done.".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, None)),
        ),
        item_recorded(
            HarnessContent::Reasoning {
                text: "Look at the lexer.".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, None)),
        ),
        item_recorded(
            HarnessContent::Command {
                command: "cargo test".to_owned(),
            },
            None,
        ),
        item_recorded(
            HarnessContent::Command {
                command: "cargo fmt --check".to_owned(),
            },
            Some(ended(
                ClosedStatus::Completed,
                Some(ItemResult::Command {
                    output: String::new(),
                    exit_code: Some(0),
                }),
            )),
        ),
        item_recorded(
            HarnessContent::Command {
                command: "cargo build".to_owned(),
            },
            Some(ended(
                ClosedStatus::Failed,
                Some(ItemResult::Command {
                    output: "error[E0425]: cannot find value `x`".to_owned(),
                    exit_code: Some(101),
                }),
            )),
        ),
        item_recorded(
            HarnessContent::Command {
                command: "rm -rf target".to_owned(),
            },
            Some(ended(ClosedStatus::Failed, None)),
        ),
        item_recorded(
            HarnessContent::FileChange {
                files: vec![
                    FileChange {
                        path: "src/lexer.rs".to_owned(),
                        change: FileChangeKind::Modify,
                    },
                    FileChange {
                        path: "src/new.rs".to_owned(),
                        change: FileChangeKind::Add,
                    },
                    FileChange {
                        path: "src/old.rs".to_owned(),
                        change: FileChangeKind::Delete,
                    },
                ],
            },
            None,
        ),
        item_recorded(
            HarnessContent::Tool {
                name: "mcp__search".to_owned(),
                input: json!({"query": "lexer"}),
            },
            Some(ended(ClosedStatus::Interrupted, None)),
        ),
        item_recorded(
            HarnessContent::Plan {
                text: "1. read\n2. fix".to_owned(),
            },
            Some(ended(ClosedStatus::Completed, None)),
        ),
        item_closed(ClosedStatus::Interrupted, None),
        item_closed(
            ClosedStatus::Completed,
            Some(ItemResult::Command {
                output: "test result: ok".to_owned(),
                exit_code: Some(0),
            }),
        ),
        item_closed(
            ClosedStatus::Failed,
            Some(ItemResult::Command {
                output: "Killed".to_owned(),
                exit_code: None,
            }),
        ),
        item_closed(ClosedStatus::Failed, None),
        item_closed(
            ClosedStatus::Completed,
            Some(ItemResult::Tool {
                output: json!(["src/lexer.rs"]),
                is_error: false,
            }),
        ),
        item_closed(
            ClosedStatus::Failed,
            Some(ItemResult::Tool {
                output: json!("search index unavailable"),
                is_error: true,
            }),
        ),
        approval_opened(0, ApprovalAction::Command, "run cargo test", allow_deny()),
        approval_opened(
            2,
            ApprovalAction::FileChange,
            "edit src/lexer.rs",
            vec![
                option("allow", Some("Apply this edit")),
                option("always", Some("Apply edits like this without asking")),
            ],
        ),
        approval_opened(
            3,
            ApprovalAction::FileRead,
            "read ../secrets.env",
            allow_deny(),
        ),
        approval_opened(4, ApprovalAction::Tool, "call mcp__search", allow_deny()),
        approval_opened(
            5,
            ApprovalAction::Other,
            "fetch https://docs.rs",
            allow_deny(),
        ),
        thread(ThreadEvent::RequestOpened {
            turn: turn(0),
            request: request(1),
            details: RequestDetails::Question {
                questions: vec![
                    Question {
                        id: "branch".to_owned(),
                        prompt: "Which branch?".to_owned(),
                        options: vec![option("main", Some("the default")), option("dev", None)],
                        multi_select: false,
                        free_text: true,
                    },
                    Question {
                        id: "checks".to_owned(),
                        prompt: "Which checks?".to_owned(),
                        options: vec![option("fmt", None), option("clippy", None)],
                        multi_select: true,
                        free_text: false,
                    },
                    Question {
                        id: "why".to_owned(),
                        prompt: "Why?".to_owned(),
                        options: vec![],
                        multi_select: false,
                        free_text: true,
                    },
                ],
            },
        }),
        answered(0, choose("allow")),
        answered(
            1,
            RequestAnswer::Answers {
                answers: BTreeMap::from([
                    (
                        "branch".to_owned(),
                        QuestionAnswer {
                            selected: vec!["main".to_owned()],
                            text: None,
                        },
                    ),
                    (
                        "checks".to_owned(),
                        QuestionAnswer {
                            selected: vec!["fmt".to_owned(), "clippy".to_owned()],
                            text: None,
                        },
                    ),
                    (
                        "why".to_owned(),
                        QuestionAnswer {
                            selected: vec![],
                            text: Some("release".to_owned()),
                        },
                    ),
                ]),
            },
        ),
        thread(ThreadEvent::RequestResolved {
            turn: turn(0),
            request: request(1),
            resolution: RequestResolution::Withdrawn,
        }),
        thread(ThreadEvent::RequestResolved {
            turn: turn(0),
            request: request(1),
            resolution: RequestResolution::Expired,
        }),
        thread(ThreadEvent::UsageRecorded {
            turn: turn(0),
            usage: Usage {
                input_tokens: 1200,
                cache_read_tokens: 900,
                cache_write_tokens: 200,
                output_tokens: 340,
            },
        }),
        thread(ThreadEvent::TurnFinishing {
            turn: turn(0),
            outcome: TurnOutcome::Completed,
        }),
        thread(ThreadEvent::TurnFinishing {
            turn: turn(0),
            outcome: TurnOutcome::Interrupted,
        }),
        thread(ThreadEvent::TurnFinishing {
            turn: turn(0),
            outcome: TurnOutcome::Failed {
                message: "rate limited".to_owned(),
            },
        }),
        thread(ThreadEvent::TurnSettled {
            turn: turn(0),
            checkpoint: TurnCheckpoint::Captured {
                commit: "9fceb02d0ae598e95dc970b74767f19372d61af8".to_owned(),
            },
        }),
        thread(ThreadEvent::TurnSettled {
            turn: turn(0),
            checkpoint: TurnCheckpoint::Failed {
                reason: "timeout".to_owned(),
            },
        }),
        thread(ThreadEvent::TurnSettled {
            turn: turn(0),
            checkpoint: TurnCheckpoint::NotCaptured,
        }),
        thread(ThreadEvent::NativeThreadBound {
            profile: ProfileId("claude-work".to_owned()),
            native: NativeThreadRef("9b2c4d1e-session".to_owned()),
        }),
        thread(ThreadEvent::PromptDropped { turn: turn(0) }),
        // Tasks, workers and the inbox: version 3 too, before its release.
        Event::Thread {
            thread: WORKER,
            event: ThreadEvent::ThreadCreated {
                spec: ThreadSpec {
                    project: PROJECT,
                    title: "port the lexer".to_owned(),
                    profile: claude.clone(),
                    model: opus.clone(),
                    permission_mode: PermissionMode::Auto,
                    tools: Tools::all(),
                    origin: ThreadOrigin::Session,
                    ..ThreadSpec::for_test()
                },
                role: ThreadRole::Worker {
                    bot: BOT,
                    task: TASK,
                    parent: STANDING,
                },
            },
        },
        Event::Thread {
            thread: FUTURE,
            event: ThreadEvent::ThreadCreated {
                spec: ThreadSpec {
                    project: PROJECT,
                    title: "from a newer botd".to_owned(),
                    profile: claude.clone(),
                    model: opus.clone(),
                    permission_mode: PermissionMode::Auto,
                    tools: Tools::all(),
                    origin: ThreadOrigin::Session,
                    ..ThreadSpec::for_test()
                },
                role: ThreadRole::Unknown,
            },
        },
        thread(ThreadEvent::InboxQueued {
            item: INBOX,
            source: InboxSource::Task { task: TASK },
            text: "New task: port the lexer".to_owned(),
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b1),
            source: InboxSource::WorkerResult {
                task: TASK,
                thread: WORKER,
            },
            text: "The worker finished.".to_owned(),
            hops: Hops::new(1),
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b2),
            source: InboxSource::Message { from: WORKER },
            text: "Which branch?".to_owned(),
            hops: Hops::new(2),
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b5),
            source: InboxSource::BotMessage {
                from: BotId::from_u128(0xb2),
            },
            text: "Message from bot writer.".to_owned(),
            hops: Hops::new(1),
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b6),
            source: InboxSource::Escalation {
                from: BotId::from_u128(0xb2),
            },
            text: "Escalation from bot writer.".to_owned(),
            hops: Hops::new(2),
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b7),
            source: InboxSource::HandedOff {
                handed: TaskId::from_u128(0x7e),
            },
            text: "The task you handed over ended.".to_owned(),
            hops: Hops::new(1),
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b8),
            source: InboxSource::TaskOrder { task: TASK },
            text: "Task 2 (docs) can start now: task 1 (tidy) is done.".to_owned(),
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b3),
            source: InboxSource::Restart,
            text: "You were restarted.".to_owned(),
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::InboxQueued {
            item: InboxId::from_u128(0x1b4),
            source: InboxSource::Capture {
                capture: InboxId::from_u128(0xca),
            },
            text: "The person handed you a thought.".to_owned(),
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::InboxQueued {
            item: DECISION.answer_item(),
            source: InboxSource::Answer { decision: DECISION },
            text: "The person answered your decision.".to_owned(),
            hops: Hops::ZERO,
        }),
        thread(ThreadEvent::InboxDropped {
            item: InboxId::from_u128(0x1b2),
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DECISION,
            kind: DecisionKind::Question,
            task: Some(TASK),
            question: "Which branch?".to_owned(),
            options: vec!["main".to_owned(), "dev".to_owned()],
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DecisionId::from_u128(0xd5),
            kind: DecisionKind::Approval {
                gate: Gate {
                    tool: GatedTool::MessageBot,
                    arguments: serde_json::json!({"bot": "writer", "text": "Please draft it."}),
                    hops: Hops::new(2),
                },
            },
            task: Some(TASK),
            question: "Message to bot `writer`:\n\nPlease draft it.".to_owned(),
            options: vec![],
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DecisionId::from_u128(0xd2),
            kind: DecisionKind::Question,
            task: None,
            question: "Why is the build red?".to_owned(),
            options: vec![],
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DecisionId::from_u128(0xd3),
            kind: DecisionKind::Attention {
                cause: Attention::MemoryUnreachable,
            },
            task: None,
            question: "The memory server could not be reached.".to_owned(),
            options: vec![],
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DecisionId::from_u128(0xd6),
            kind: DecisionKind::Attention {
                cause: Attention::HopLimit { bot: BOT },
            },
            task: None,
            question: "A chain of steps between bots reached the limit.".to_owned(),
            options: vec!["ok".to_owned()],
        }),
        thread(ThreadEvent::DecisionRaised {
            decision: DecisionId::from_u128(0xd4),
            kind: DecisionKind::Attention {
                cause: Attention::CaptureUnfiled {
                    capture: InboxId::from_u128(0xca),
                },
            },
            task: None,
            question: "A thought you handed the bot is not filed.".to_owned(),
            options: vec![],
        }),
        thread(ThreadEvent::DecisionAnswered {
            decision: DECISION,
            answer: DecisionAnswer::Choose {
                option: "main".to_owned(),
            },
        }),
        thread(ThreadEvent::DecisionAnswered {
            decision: DecisionId::from_u128(0xd2),
            answer: DecisionAnswer::Text {
                text: "A flaky test.".to_owned(),
            },
        }),
        thread(ThreadEvent::DecisionWithdrawn {
            decision: DecisionId::from_u128(0xd3),
        }),
        thread(ThreadEvent::TurnQueued {
            turn: turn(2),
            item: item(3),
            message: message("New task: port the lexer"),
            carries: Some(INBOX),
            hops: Hops::new(1),
        }),
        bot(BotEvent::TaskSubmitted {
            task: TASK,
            title: "port the lexer".to_owned(),
            brief: "Port the lexer to the new token type.".to_owned(),
            project: Some(PROJECT),
        }),
        bot(BotEvent::TaskSubmitted {
            task: TaskId::from_u128(0x7b),
            title: "tidy".to_owned(),
            brief: "Tidy up.".to_owned(),
            project: None,
        }),
        bot(BotEvent::TaskStarted { task: TASK }),
        bot(BotEvent::TaskReported {
            task: TASK,
            line: "reading the lexer".to_owned(),
        }),
        bot(BotEvent::SubtaskCreated {
            task: TaskId::from_u128(0x7c),
            parent: TASK,
            title: "tests".to_owned(),
            brief: "Port the lexer's tests.".to_owned(),
        }),
        bot(BotEvent::TaskOrdered {
            task: TaskId::from_u128(0x7c),
            after: TASK,
            kind: OrderKind::StartAfter,
        }),
        bot(BotEvent::TaskOrdered {
            task: TaskId::from_u128(0x7c),
            after: TASK,
            kind: OrderKind::FinishAfter,
        }),
        bot(BotEvent::TaskUnordered {
            task: TaskId::from_u128(0x7c),
            after: TASK,
        }),
        bot(BotEvent::WorkerStarted {
            task: TASK,
            thread: WORKER,
            parent: STANDING,
            spec: ThreadSpec {
                project: PROJECT,
                title: "port the lexer".to_owned(),
                profile: claude.clone(),
                model: opus.clone(),
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ..ThreadSpec::for_test()
            },
            first: FirstTurn {
                turn: turn(0),
                item: item(0),
                message: message("Port the lexer."),
                hops: Hops::new(1),
            },
        }),
        bot(BotEvent::TaskHandedOff {
            handed: TaskId::from_u128(0x7e),
            spec: HandOffSpec {
                to: BotId::from_u128(0xb2),
                task: Some(TASK),
                title: "check the facts".to_owned(),
                brief: "Check the facts in the post.".to_owned(),
                hops: Hops::new(1),
                chain: vec![BOT],
            },
        }),
        bot(BotEvent::TaskReceived {
            task: TaskId::from_u128(0x7e),
            handed_from: HandedFrom {
                bot: BotId::from_u128(0xb1),
                chain: vec![BotId::from_u128(0xb1)],
            },
            title: "check the facts".to_owned(),
            brief: "Check the facts in the post.".to_owned(),
            hops: Hops::new(1),
        }),
        bot(BotEvent::HandedOffEnded {
            handed: TaskId::from_u128(0x7e),
            outcome: "done: all true".to_owned(),
        }),
        bot(BotEvent::TaskFinished {
            task: TASK,
            outcome: TaskOutcome::Done {
                summary: "ported".to_owned(),
            },
        }),
        bot(BotEvent::TaskFinished {
            task: TASK,
            outcome: TaskOutcome::Failed {
                reason: "the lexer is gone".to_owned(),
            },
        }),
        bot(BotEvent::TaskCancelled { task: TASK }),
        bot(BotEvent::CaptureStored {
            capture: CAPTURE,
            text: "remember to port the lexer's tests".to_owned(),
            project: Some(PROJECT),
        }),
        bot(BotEvent::CaptureStored {
            capture: InboxId::from_u128(0xcb),
            text: "buy milk".to_owned(),
            project: None,
        }),
        bot(BotEvent::CaptureFiled {
            capture: CAPTURE,
            filed: Filed::Note { task: TASK },
        }),
        bot(BotEvent::CaptureFiled {
            capture: InboxId::from_u128(0xcb),
            filed: Filed::Subtask {
                task: TaskId::from_u128(0x7c),
            },
        }),
        bot(BotEvent::CaptureFiled {
            capture: InboxId::from_u128(0xcc),
            filed: Filed::Task {
                task: TaskId::from_u128(0x7d),
            },
        }),
        bot(BotEvent::TaskNoted {
            task: TASK,
            note: "the person wants the tests ported too".to_owned(),
        }),
        bot(BotEvent::TaskCreated {
            task: TaskId::from_u128(0x7d),
            title: "buy milk".to_owned(),
            brief: "Buy milk.".to_owned(),
            project: Some(PROJECT),
        }),
        bot(BotEvent::TaskCreated {
            task: TaskId::from_u128(0x7e),
            title: "tidy the desk".to_owned(),
            brief: "Tidy the desk.".to_owned(),
            project: None,
        }),
    ]
}

#[expect(
    clippy::too_many_lines,
    reason = "a data table with one sample per variant"
)]
fn rejection_samples() -> Vec<Rejection> {
    let phases = [
        TurnPhase::Queued,
        TurnPhase::Starting,
        TurnPhase::Running,
        TurnPhase::WaitingOnUser,
        TurnPhase::Finishing,
        TurnPhase::Completed,
        TurnPhase::Interrupted,
        TurnPhase::Failed,
        TurnPhase::Cancelled,
    ];
    let mut samples = vec![
        Rejection::NotCreated,
        Rejection::AlreadyExists,
        Rejection::Removed,
        Rejection::TurnNotFound { turn: turn(0) },
        Rejection::RequestNotFound {
            request: request(0),
        },
        Rejection::AnotherTurnUnsettled { turn: turn(0) },
        Rejection::NotNextInQueue { turn: turn(1) },
        Rejection::RequestNotOpen {
            request: request(0),
        },
        Rejection::AnswerDoesNotFit {
            request: request(0),
        },
        Rejection::ItemNotFound { item: item(1) },
        Rejection::ItemConflict { item: item(1) },
        Rejection::ResultMissing { item: item(1) },
        Rejection::ProgressNotStored { item: item(1) },
        Rejection::EmptyMessage,
        Rejection::ControlCharacter {
            field: TextField::Path,
        },
        Rejection::ProfileNotConfigured {
            profile: ProfileId("claude-personal".to_owned()),
        },
        Rejection::HarnessLacks {
            profile: ProfileId("codex".to_owned()),
            capability: Capability::Feature {
                feature: Feature::Interrupt,
            },
        },
        Rejection::HarnessLacks {
            profile: ProfileId("codex".to_owned()),
            capability: Capability::PermissionMode {
                mode: PermissionMode::AutoAcceptEdits,
            },
        },
    ];
    samples.extend(phases.into_iter().map(|phase| Rejection::WrongPhase {
        turn: turn(0),
        phase,
    }));
    samples.extend(
        [
            TaskPhase::Queued,
            TaskPhase::Working,
            TaskPhase::Done,
            TaskPhase::Failed,
            TaskPhase::Cancelled,
        ]
        .into_iter()
        .map(|phase| Rejection::TaskNotOpen { task: TASK, phase }),
    );
    samples.extend(
        [
            (TextField::Title, 120),
            (TextField::StatusLine, 500),
            (TextField::Brief, 20_000),
            (TextField::Prompt, 20_000),
            (TextField::Summary, 20_000),
            (TextField::Reason, 20_000),
            (TextField::Message, 22_000),
            (TextField::Question, 1_000),
            (TextField::Approval, 22_000),
            (TextField::Option, 120),
            (TextField::Answer, 20_000),
            (TextField::Capture, 20_000),
            (TextField::Note, 20_000),
            (TextField::SettingKey, 200),
            (TextField::Setting, 8_000),
            (TextField::Soul, 16_000),
            (TextField::Path, 200),
        ]
        .into_iter()
        .map(|(field, limit)| Rejection::TooLong { field, limit }),
    );
    samples.extend([
        Rejection::NoSuchTask { task: TASK },
        Rejection::OpenSubtasks {
            task: TASK,
            open: vec![TaskId::from_u128(0x7c)],
        },
        Rejection::HandedOffOpen {
            task: TASK,
            open: vec![TaskId::from_u128(0x7e)],
        },
        Rejection::TooManyWorkers {
            task: TASK,
            limit: 32,
        },
        Rejection::TaskWaiting {
            task: TASK,
            waiting_on: vec![TaskId::from_u128(0x7c)],
        },
        Rejection::OrderLoop {
            task: TASK,
            after: TaskId::from_u128(0x7c),
        },
        Rejection::TooManyLinks {
            task: TASK,
            limit: 16,
        },
        Rejection::WorkersTooDeep { limit: 3 },
        Rejection::NoStandingThread,
        Rejection::InboxItemNotFound { item: INBOX },
        Rejection::InboxItemNotPending { item: INBOX },
        Rejection::NotNextInInbox { item: INBOX },
        Rejection::NoSuchDecision { decision: DECISION },
        Rejection::DecisionNotOpen {
            decision: DECISION,
            ended: DecisionEnd::Answered,
        },
        Rejection::DecisionNotOpen {
            decision: DECISION,
            ended: DecisionEnd::Withdrawn,
        },
        Rejection::DecisionNotAnswerable { decision: DECISION },
        Rejection::OptionNotOffered {
            decision: DECISION,
            option: "stable".to_owned(),
        },
        Rejection::TooManyOptions { limit: 8 },
        Rejection::TooManyDecisions { limit: 16 },
        Rejection::NoSuchCapture { capture: CAPTURE },
        Rejection::CaptureFiled {
            capture: CAPTURE,
            filed: Filed::Note { task: TASK },
        },
        Rejection::CaptureFiled {
            capture: CAPTURE,
            filed: Filed::Subtask {
                task: TaskId::from_u128(0x7c),
            },
        },
        Rejection::CaptureFiled {
            capture: CAPTURE,
            filed: Filed::Task {
                task: TaskId::from_u128(0x7d),
            },
        },
    ]);
    samples
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}"))
}

/// Compares `actual` with a golden file, or rewrites it when asked to.
fn assert_golden(name: &str, actual: &Value) {
    let actual = serde_json::to_string_pretty(actual).unwrap() + "\n";
    if std::env::var_os("BOTD_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path(name), &actual).unwrap();
    }
    let expected = std::fs::read_to_string(golden_path(name)).unwrap();
    assert!(
        actual == expected,
        "the stored form in {name} changed; see this file's header"
    );
}

fn read_golden(name: &str) -> Vec<Value> {
    let golden: Value =
        serde_json::from_str(&std::fs::read_to_string(golden_path(name)).unwrap()).unwrap();
    golden.as_array().unwrap().clone()
}

/// What the store keeps for each sample: stream, schema version and payload.
fn stored(events: &[Event]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|e| {
                json!({
                    "stream": e.stream().to_string(),
                    "schema_version": EVENT_SCHEMA_VERSION,
                    "payload": e.encode().unwrap(),
                })
            })
            .collect(),
    )
}

#[test]
fn the_samples_reach_all_stored_vocabulary() {
    let mut vocab = Vocab::default();
    for event in samples() {
        vocab.event(&event);
    }
    for rejection in rejection_samples() {
        vocab.rejection(&rejection);
    }
    let missing: Vec<_> = vocab.all.difference(&vocab.seen).collect();
    assert!(missing.is_empty(), "no sample reaches {missing:?}");
}

#[test]
fn every_payload_names_its_type() {
    for event in samples() {
        assert_eq!(event.encode().unwrap()["type"], variant(&event));
    }
}

#[test]
fn the_stored_form_matches_the_golden_file() {
    assert_golden("events-v4.json", &stored(&samples()));
}

fn decode_golden(name: &str) -> Vec<Event> {
    read_golden(name)
        .iter()
        .map(|row| {
            Event::decode(
                row["stream"].as_str().unwrap().parse().unwrap(),
                u32::try_from(row["schema_version"].as_u64().unwrap()).unwrap(),
                row["payload"].clone(),
            )
            .unwrap()
        })
        .collect()
}

#[test]
fn the_golden_file_decodes_to_the_samples() {
    assert_eq!(decode_golden("events-v4.json"), samples());
}

/// Version 4 named the harness and the profile where version 3 said
/// provider. Nothing else changed, so every sample reads back the same.
#[test]
fn version_3_events_decode_with_profiles_and_harnesses() {
    assert_eq!(decode_golden("events-v3.json"), samples());
}

/// Version 3 added the priming of a turn, the inbox, the turn that
/// delivers an item of it and the decisions a thread raises.
fn not_primed(event: &Event) -> bool {
    !matches!(
        event,
        Event::Thread {
            event: ThreadEvent::TurnPrimed { .. }
                | ThreadEvent::InboxQueued { .. }
                | ThreadEvent::InboxDropped { .. }
                | ThreadEvent::DecisionRaised { .. }
                | ThreadEvent::DecisionAnswered { .. }
                | ThreadEvent::DecisionWithdrawn { .. }
                | ThreadEvent::TurnQueued {
                    carries: Some(_),
                    ..
                },
            ..
        }
    )
}

/// Version 1 had no tool kinds or origin on a new thread. Its threads
/// read as sessions that may use every kind of tool. Trust came after it.
#[test]
fn version_1_events_decode_as_sessions_with_every_tool() {
    let as_v1 = samples()
        .into_iter()
        .filter(|e| e.stream() != StreamId::Thread(ASK))
        .filter(|e| e.stream() != StreamId::Thread(STANDING))
        .filter(|e| e.stream() != StreamId::Thread(WORKER))
        .filter(|e| e.stream() != StreamId::Thread(FUTURE))
        .filter(|e| !matches!(e, Event::Bot { .. }))
        .filter(not_primed)
        .filter(|e| {
            !matches!(
                e,
                Event::Project {
                    event: ProjectEvent::ProjectTrusted | ProjectEvent::ProjectUntrusted,
                    ..
                }
            )
        })
        .map(|mut event| {
            if let Event::Thread {
                event: ThreadEvent::ThreadCreated { spec, .. },
                ..
            } = &mut event
            {
                spec.tools = Tools::all();
                spec.origin = ThreadOrigin::Session;
            }
            event
        });
    assert_eq!(decode_golden("events-v1.json"), as_v1.collect::<Vec<_>>());
}

/// Version 2 had no bots. Its threads read as sessions.
#[test]
fn version_2_events_decode_as_sessions() {
    let as_v2 = samples()
        .into_iter()
        .filter(|e| e.stream() != StreamId::Thread(STANDING))
        .filter(|e| e.stream() != StreamId::Thread(WORKER))
        .filter(|e| e.stream() != StreamId::Thread(FUTURE))
        .filter(|e| !matches!(e, Event::Bot { .. }))
        .filter(not_primed);
    assert_eq!(decode_golden("events-v2.json"), as_v2.collect::<Vec<_>>());
}

#[test]
fn the_stored_form_of_rejections_matches_its_golden_file() {
    let rejections = rejection_samples();
    assert_golden(
        "rejections-v2.json",
        &serde_json::to_value(&rejections).unwrap(),
    );
    // Receipts are kept forever and carry no version, so a rejection
    // written before harnesses were named reads back the same.
    for name in ["rejections-v1.json", "rejections-v2.json"] {
        let decoded: Vec<Rejection> = read_golden(name)
            .into_iter()
            .map(|row| serde_json::from_value(row).unwrap())
            .collect();
        assert_eq!(decoded, rejections, "{name}");
    }
}

#[test]
fn usage_without_cache_counts_reads_them_as_zero() {
    let usage: Usage =
        serde_json::from_value(json!({"input_tokens": 5, "output_tokens": 2})).unwrap();
    assert_eq!(
        usage,
        Usage {
            input_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            output_tokens: 2,
        }
    );
}

#[test]
fn a_close_cannot_say_the_item_is_still_open() {
    let payload = json!({
        "type": "item_closed",
        "turn": turn(0),
        "item": item(1),
        "status": "in_progress",
    });
    assert!(matches!(
        Event::decode(StreamId::Thread(THREAD), EVENT_SCHEMA_VERSION, payload),
        Err(DecodeError::Malformed(_))
    ));
}

#[test]
fn a_record_cannot_say_the_item_is_in_progress_and_ended() {
    let payload = json!({
        "type": "item_recorded",
        "turn": turn(0),
        "item": item(1),
        "content": {"kind": "command", "command": "ls"},
        "outcome": {"status": "in_progress"},
    });
    assert!(matches!(
        Event::decode(StreamId::Thread(THREAD), EVENT_SCHEMA_VERSION, payload),
        Err(DecodeError::Malformed(_))
    ));
}

/// A tool result says whether it is an error, and the flag survives a round
/// trip. A result that does not say is refused rather than read as a success.
#[test]
fn a_tool_result_keeps_whether_it_is_an_error() {
    let failed = json!({"kind": "tool", "output": "boom", "is_error": true});
    let result: ItemResult = serde_json::from_value(failed.clone()).unwrap();
    assert_eq!(
        result,
        ItemResult::Tool {
            output: json!("boom"),
            is_error: true
        }
    );
    assert_eq!(serde_json::to_value(&result).unwrap(), failed);
    let unsaid = json!({"kind": "tool", "output": "boom"});
    assert!(serde_json::from_value::<ItemResult>(unsaid).is_err());
}

#[test]
fn a_content_hash_is_sha256_and_64_lowercase_hex_digits() {
    let hash: ContentHash = HELLO_SHA256.parse().unwrap();
    assert_eq!(hash.to_string(), HELLO_SHA256);
    assert_eq!(hash.hex(), &HELLO_SHA256["sha256:".len()..]);
    assert_eq!(ContentHash::from_sha256(*hash.sha256()), hash);
    assert_eq!(serde_json::to_value(hash).unwrap(), json!(HELLO_SHA256));
    let hex = &HELLO_SHA256["sha256:".len()..];
    for bad in [
        hex.to_owned(),
        "sha256:ab12".to_owned(),
        format!("sha256:{}", hex.to_uppercase()),
        format!("sha512:{hex}"),
        format!("sha256:{hex}0"),
        format!("sha256:{}g", &hex[1..]),
        format!("SHA256:{hex}"),
        "sha256:../../botd.db".to_owned(),
        String::new(),
    ] {
        assert!(bad.parse::<ContentHash>().is_err(), "{bad}");
        let payload = json!({
            "type": "turn_queued",
            "turn": turn(0),
            "item": item(0),
            "message": {
                "text": "see attached",
                "attachments": [{"hash": bad, "name": "a", "media_type": "text/plain"}],
            },
        });
        assert!(
            matches!(
                Event::decode(StreamId::Thread(THREAD), EVENT_SCHEMA_VERSION, payload),
                Err(DecodeError::Malformed(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn a_payload_from_a_newer_schema_is_refused() {
    let payload = thread(ThreadEvent::ThreadArchived).encode().unwrap();
    let stream = StreamId::Thread(THREAD);
    assert!(matches!(
        Event::decode(stream, EVENT_SCHEMA_VERSION + 1, payload.clone()),
        Err(DecodeError::UnknownVersion(_))
    ));
    assert!(matches!(
        Event::decode(stream, 0, payload),
        Err(DecodeError::UnknownVersion(0))
    ));
}

#[test]
fn a_payload_on_the_wrong_stream_kind_is_refused() {
    let payload = thread(ThreadEvent::ThreadArchived).encode().unwrap();
    assert!(matches!(
        Event::decode(StreamId::Project(PROJECT), EVENT_SCHEMA_VERSION, payload),
        Err(DecodeError::Malformed(_))
    ));
}

#[test]
fn stream_ids_round_trip_through_their_string_form() {
    for stream in [
        StreamId::Project(PROJECT),
        StreamId::Thread(THREAD),
        StreamId::Bot(BOT),
    ] {
        let text = stream.to_string();
        assert_eq!(text.parse::<StreamId>().unwrap(), stream);
        let json = serde_json::to_string(&stream).unwrap();
        assert_eq!(serde_json::from_str::<StreamId>(&json).unwrap(), stream);
    }
    assert_eq!(
        StreamId::Thread(THREAD).to_string(),
        "thread:00000000-0000-0000-0000-000000000007"
    );
    assert_eq!(
        StreamId::Bot(BOT).to_string(),
        "bot:00000000-0000-0000-0000-0000000000b0"
    );
    assert!(
        "task:00000000-0000-0000-0000-000000000007"
            .parse::<StreamId>()
            .is_err()
    );
    assert!("thread:nope".parse::<StreamId>().is_err());
}

/// The wire protocol carries a log id and a turn's settings as they serialize here.
#[test]
fn log_ids_and_turn_settings_have_a_plain_json_form() {
    let id = botd_domain::LogId::from_u128(0x7);
    let json = serde_json::to_value(id).unwrap();
    assert_eq!(json, json!("00000000-0000-0000-0000-000000000007"));
    assert_eq!(
        serde_json::from_value::<botd_domain::LogId>(json).unwrap(),
        id
    );
    assert_eq!(id.to_string().parse::<botd_domain::LogId>().unwrap(), id);

    let settings = botd_domain::TurnSettings {
        profile: ProfileId("claude".to_owned()),
        model: model("opus"),
        permission_mode: PermissionMode::Auto,
    };
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        json,
        json!({"profile": "claude", "model": {"model": "opus"}, "permission_mode": "auto"})
    );
    assert_eq!(
        serde_json::from_value::<botd_domain::TurnSettings>(json).unwrap(),
        settings
    );
}
