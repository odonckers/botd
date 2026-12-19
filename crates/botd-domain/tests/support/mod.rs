#![allow(dead_code)]

use std::collections::BTreeMap;

use botd_domain::{
    ApprovalAction, EngineCommand, ItemId, ModelId, ModelSelection, PermissionMode, ProfileId,
    ProjectId, Question, QuestionAnswer, Rejection, RequestAnswer, RequestDetails, RequestId,
    RequestOption, StreamVersion, ThreadCommand, ThreadEvent, ThreadId, ThreadStream, Timestamp,
    TurnId, UserMessage,
};

pub const THREAD: ThreadId = ThreadId::from_u128(0x7);
pub const PROJECT: ProjectId = ProjectId::from_u128(0x9);

pub fn turn(n: u8) -> TurnId {
    TurnId::from_u128(0x100 + u128::from(n))
}

pub fn item(n: u8) -> ItemId {
    ItemId::from_u128(0x200 + u128::from(n))
}

pub fn request(n: u8) -> RequestId {
    RequestId::from_u128(0x300 + u128::from(n))
}

pub fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

pub fn create() -> ThreadCommand {
    ThreadCommand::Create {
        spec: botd_domain::ThreadSpec {
            project: PROJECT,
            title: "fix the parser".to_owned(),
            profile: ProfileId("claude".to_owned()),
            model: model("opus"),
            permission_mode: PermissionMode::ApprovalRequired,
            tools: botd_domain::Tools::all(),
            origin: botd_domain::ThreadOrigin::Session,
            ..botd_domain::ThreadSpec::for_test()
        },
    }
}

pub fn message(text: &str) -> UserMessage {
    UserMessage {
        text: text.to_owned(),
        attachments: vec![],
    }
}

pub fn send(t: u8, i: u8) -> ThreadCommand {
    ThreadCommand::SendMessage {
        turn: turn(t),
        item: item(i),
        message: message(&format!("message {i}")),
    }
}

/// When these tests record the event that takes a stream to `version`.
pub fn at(version: StreamVersion) -> Timestamp {
    Timestamp(i64::try_from(version.0).unwrap() * 1_000)
}

/// Applies an event `decide` produced, which must fit.
pub fn apply(stream: &mut ThreadStream, event: &ThreadEvent) {
    let at = at(stream.version().next());
    if let Err(ignored) = stream.apply(event, at) {
        panic!("{event:?} was decided but ignored: {ignored}");
    }
    stream.assert_consistent();
}

pub fn approval() -> RequestDetails {
    RequestDetails::Approval {
        action: ApprovalAction::Command,
        summary: "run cargo test".to_owned(),
        options: vec![
            RequestOption {
                id: "allow".to_owned(),
                label: "Allow".to_owned(),
                description: None,
            },
            RequestOption {
                id: "deny".to_owned(),
                label: "Deny".to_owned(),
                description: None,
            },
        ],
    }
}

pub fn question() -> RequestDetails {
    RequestDetails::Question {
        questions: vec![Question {
            id: "q".to_owned(),
            prompt: "Which branch?".to_owned(),
            options: vec![RequestOption {
                id: "main".to_owned(),
                label: "main".to_owned(),
                description: None,
            }],
            multi_select: false,
            free_text: true,
        }],
    }
}

pub fn choose(option: &str) -> RequestAnswer {
    RequestAnswer::Choose {
        option: option.to_owned(),
    }
}

pub fn answer_main() -> RequestAnswer {
    RequestAnswer::Answers {
        answers: BTreeMap::from([(
            "q".to_owned(),
            QuestionAnswer {
                selected: vec!["main".to_owned()],
                text: None,
            },
        )]),
    }
}

/// A command from either side, so tests can drive one stream with both.
#[derive(Clone, Debug)]
pub enum Cmd {
    Client(ThreadCommand),
    Engine(EngineCommand),
}

pub fn decide(stream: &ThreadStream, cmd: &Cmd) -> Result<Vec<ThreadEvent>, Rejection> {
    match cmd {
        Cmd::Client(c) => stream.decide(c),
        Cmd::Engine(c) => stream.decide_engine(c),
    }
}

/// Decides and applies, returning the events.
pub fn dispatch(stream: &mut ThreadStream, cmd: &Cmd) -> Result<Vec<ThreadEvent>, Rejection> {
    let events = decide(stream, cmd)?;
    for event in &events {
        apply(stream, event);
    }
    Ok(events)
}

pub fn client(
    stream: &mut ThreadStream,
    cmd: ThreadCommand,
) -> Result<Vec<ThreadEvent>, Rejection> {
    dispatch(stream, &Cmd::Client(cmd))
}

pub fn engine(
    stream: &mut ThreadStream,
    cmd: EngineCommand,
) -> Result<Vec<ThreadEvent>, Rejection> {
    dispatch(stream, &Cmd::Engine(cmd))
}
