//! `botd decide`: the queue of what waits on you, and answering an item of it.
//!
//! The queue is a harness's approvals and questions, the decisions agents
//! raised with `raise_decision`, and the items botd raised to say something
//! needs an action. Everything an agent wrote is printed through [`plain`].

mod peer;

pub use peer::peer_review;

use std::collections::BTreeMap;
use std::process::ExitCode;

use botd_client::domain::{
    ApprovalAction, CommandId, DecisionAnswer, DecisionKind, QuestionAnswer, RequestAnswer,
    RequestDetails, ThreadCommand,
};
use botd_client::protocol::{
    AgentDecision, CommandOutcome, Decision, Role, ShellSnapshot, TaskSummary,
};
use botd_client::{Status, command_id};
use clap::Args;

use crate::log::plain;
use crate::session::{Failed, fail, management, retried, run};
use crate::tasks::task_id;

#[derive(Args)]
pub struct Decide {
    /// The decision to answer: its id, or a unique prefix of it. Lists
    /// everything waiting on you when absent.
    request: Option<String>,
    /// The answer: an option's id or label, or free text.
    answer: Vec<String>,
    /// For a request with several questions: `QUESTION=ANSWER`. Repeatable.
    #[arg(short = 'a', long = "answer", value_name = "QUESTION=ANSWER")]
    answers: Vec<String>,
    /// The id the answer is sent under. An answer sent again under the same
    /// id is recorded once, so a command that did not say whether it worked
    /// can be run again with the id it printed.
    #[arg(long, value_name = "ID")]
    command_id: Option<CommandId>,
}

/// One item of the queue.
#[derive(Clone, Copy)]
enum Item<'a> {
    /// A harness's approval or question.
    Request(&'a Decision),
    /// A decision an agent raised, or an attention item.
    Agent(&'a AgentDecision),
}

pub fn decide(args: Decide, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        let shell = management(&client).await?;
        let Some(wanted) = args.request.as_deref() else {
            list(&shell);
            return Ok(());
        };
        if matches!(
            &*client.status().borrow(),
            Status::Connected {
                role: Role::Agent,
                ..
            }
        ) {
            return Err(fail(
                "this runs inside a harness session, and an agent cannot answer decisions",
            ));
        }
        let id = args.command_id.unwrap_or_else(command_id);
        let (thread, command, answered) = match find(&shell, wanted, args.command_id)? {
            Item::Request(decision) => (
                decision.thread,
                request_answer(decision, &args)?,
                decision.request.to_string(),
            ),
            Item::Agent(decision) => (
                decision.thread,
                agent_answer_command(decision, &args)?,
                decision.decision.to_string(),
            ),
        };
        let outcome = retried("answering", id, async || {
            client.thread_command(thread, id, command.clone()).await
        })
        .await?;
        match outcome {
            CommandOutcome::Accepted { .. } => {
                eprintln!("answered {answered}");
                Ok(())
            }
            CommandOutcome::Rejected { rejection } => {
                Err(fail(format!("answering was refused: {rejection}")))
            }
        }
    })
}

/// The one item whose id starts with `wanted`.
///
/// An answer that already got through leaves nothing open, so a second try
/// under the same `--command-id` finds none and says that is likely why.
fn find<'a>(
    shell: &'a ShellSnapshot,
    wanted: &str,
    tried: Option<CommandId>,
) -> Result<Item<'a>, Failed> {
    let requests = shell
        .decisions
        .iter()
        .filter(|d| d.request.to_string().starts_with(wanted))
        .map(Item::Request);
    let agents = shell
        .agent_decisions
        .iter()
        .filter(|d| d.decision.to_string().starts_with(wanted))
        .map(Item::Agent);
    let matching: Vec<Item> = requests.chain(agents).collect();
    match matching.as_slice() {
        [one] => Ok(*one),
        [] => Err(fail(match tried {
            Some(id) => format!(
                "no open decision has the id {wanted}; if an earlier try under \
                 `--command-id {id}` got through, it is answered already"
            ),
            None => format!("no open decision has the id {wanted}"),
        })),
        _ => Err(fail(format!(
            "{wanted} names more than one decision; give more of the id"
        ))),
    }
}

/// The command that answers a harness's request, from the words given.
fn request_answer(decision: &Decision, args: &Decide) -> Result<ThreadCommand, Failed> {
    let answer = answer(&decision.details, &args.answer.join(" "), &args.answers).map_err(fail)?;
    Ok(ThreadCommand::AnswerRequest {
        request: decision.request,
        answer,
    })
}

/// The command that answers a decision an agent raised, from the words
/// given.
fn agent_answer_command(decision: &AgentDecision, args: &Decide) -> Result<ThreadCommand, Failed> {
    if !decision.kind.answerable() {
        return Err(fail(format!(
            "{} needs your attention and has no answer; it leaves the list when its cause is gone",
            decision.decision
        )));
    }
    if !args.answers.is_empty() {
        return Err(fail(
            "`-a` answers a harness question; give an agent's decision its answer as words",
        ));
    }
    let words = args.answer.join(" ");
    let answer = agent_answer(&decision.options, &words).map_err(fail)?;
    Ok(ThreadCommand::AnswerDecision {
        decision: decision.decision,
        answer,
    })
}

/// An option when the words are one of the options, whatever their case,
/// and the words as they are when not.
fn agent_answer(options: &[String], words: &str) -> Result<DecisionAnswer, String> {
    let said = words.trim();
    if said.is_empty() {
        return Err("give the answer: one of the options, or words of your own".to_owned());
    }
    Ok(
        match options.iter().find(|o| o.eq_ignore_ascii_case(said)) {
            Some(option) => DecisionAnswer::Choose {
                option: option.clone(),
            },
            None => DecisionAnswer::Text {
                text: said.to_owned(),
            },
        },
    )
}

/// The lines of the queue, oldest first: the harness's requests and the
/// decisions agents raised, one queue, in the order they opened.
fn queue(shell: &ShellSnapshot) -> Vec<String> {
    let requests = shell
        .decisions
        .iter()
        .map(|d| (d.raised_at, d.request.to_string(), request_line(shell, d)));
    let raised = shell
        .agent_decisions
        .iter()
        .map(|d| (d.raised_at, d.decision.to_string(), agent_line(shell, d)));
    let mut lines: Vec<_> = requests.chain(raised).collect();
    lines.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    lines.into_iter().map(|(_, _, line)| line).collect()
}

fn list(shell: &ShellSnapshot) {
    let lines = queue(shell);
    if lines.is_empty() {
        eprintln!("no decisions are waiting");
    }
    for line in lines {
        println!("{line}");
    }
}

/// `project / thread`, as the queue shows where an item came from.
fn place(shell: &ShellSnapshot, thread: botd_client::domain::ThreadId) -> String {
    let title = |found: Option<&str>| plain(found.unwrap_or("?"));
    let Some(summary) = shell.thread(thread) else {
        return "? / ?".to_owned();
    };
    let project = title(shell.project(summary.project).map(|p| p.title.as_str()));
    format!("{project} / {}", title(Some(&summary.title)))
}

/// The bot whose thread asked, or what the thread is when it is a bot's
/// worker or no bot's.
fn asked_by(shell: &ShellSnapshot, thread: botd_client::domain::ThreadId) -> String {
    shell.bot_of(thread).map_or_else(
        || "the agent of this thread".to_owned(),
        |bot| format!("bot {}", plain(&bot.name)),
    )
}

pub(crate) const fn approval_label(action: ApprovalAction) -> &'static str {
    match action {
        ApprovalAction::Command => "command",
        ApprovalAction::FileChange => "file change",
        ApprovalAction::FileRead => "file read",
        ApprovalAction::Tool => "tool",
        ApprovalAction::Other => "other",
    }
}

/// A harness's request, as one line of the queue.
fn request_line(shell: &ShellSnapshot, decision: &Decision) -> String {
    let what = match &decision.details {
        RequestDetails::Approval {
            action,
            summary,
            options,
        } => {
            let options: Vec<String> = options.iter().map(|o| plain(&o.id)).collect();
            format!(
                "{} approval: {} [{}]",
                approval_label(*action),
                plain(summary),
                options.join(", ")
            )
        }
        RequestDetails::Question { questions } => {
            let prompts: Vec<String> = questions
                .iter()
                .map(|q| {
                    let options: Vec<String> = q.options.iter().map(|o| plain(&o.id)).collect();
                    if options.is_empty() {
                        format!("{}: {}", plain(&q.id), plain(&q.prompt))
                    } else {
                        format!(
                            "{}: {} [{}]",
                            plain(&q.id),
                            plain(&q.prompt),
                            options.join(", ")
                        )
                    }
                })
                .collect();
            format!("question: {}", prompts.join("; "))
        }
    };
    format!(
        "{}  {}  {what}",
        decision.request,
        place(shell, decision.thread)
    )
}

/// A decision an agent raised, or an attention item, as one line of the
/// queue.
fn agent_line(shell: &ShellSnapshot, decision: &AgentDecision) -> String {
    // Only botd makes an approval, so only a held step is called one: an
    // agent's question that offers `approve` and `deny` is its question,
    // and says whose.
    let mut parts = vec![match &decision.kind {
        DecisionKind::Approval { gate } => {
            format!("approval of {}: {}", gate.tool, plain(&decision.question))
        }
        DecisionKind::Question => format!(
            "question from {}: {}",
            asked_by(shell, decision.thread),
            plain(&decision.question)
        ),
        DecisionKind::Attention { .. } => {
            format!("needs attention: {}", plain(&decision.question))
        }
    }];
    if !decision.options.is_empty() {
        let options: Vec<String> = decision.options.iter().map(|o| plain(o)).collect();
        parts.push(format!("[{}]", options.join(", ")));
    }
    if let Some(task) = decision.task {
        let title = shell.task(task).map_or(String::new(), |t| plain(&t.title));
        parts.push(format!("(task {}  {title})", task_id(shell, task)));
    }
    format!(
        "{}  {}  {}",
        decision.decision,
        place(shell, decision.thread),
        parts.join(" ")
    )
}

/// What a task waits on you for, as lines of the queue: the entries whose
/// `task` it is, each with its id. The server decides what an entry waits
/// for, and a task that has ended waits for nothing, as its summary counts.
pub(crate) fn waiting_on(shell: &ShellSnapshot, task: &TaskSummary) -> Vec<(String, String)> {
    if !task.phase.is_open() {
        return Vec::new();
    }
    let requests = shell
        .decisions
        .iter()
        .filter(|d| d.task == Some(task.id))
        .map(|d| (d.request.to_string(), request_line(shell, d)));
    let raised = shell
        .agent_decisions
        .iter()
        .filter(|d| d.task == Some(task.id))
        .map(|d| (d.decision.to_string(), agent_line(shell, d)));
    requests.chain(raised).collect()
}

/// Builds an answer from the words given, matching option ids and labels.
pub(crate) fn answer(
    details: &RequestDetails,
    text: &str,
    pairs: &[String],
) -> Result<RequestAnswer, String> {
    let pick = |options: &[botd_client::domain::RequestOption], value: &str| {
        options
            .iter()
            .find(|o| o.id == value || o.label.eq_ignore_ascii_case(value))
            .map(|o| o.id.clone())
    };
    let answer = match details {
        RequestDetails::Approval { options, .. } => {
            let option = pick(options, text.trim()).ok_or_else(|| {
                let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
                format!("answer with one of: {}", ids.join(", "))
            })?;
            RequestAnswer::Choose { option }
        }
        RequestDetails::Question { questions } => {
            let mut given: BTreeMap<String, String> = BTreeMap::new();
            for pair in pairs {
                let (id, value) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("`{pair}` is not QUESTION=ANSWER"))?;
                given.insert(id.to_owned(), value.to_owned());
            }
            if let [only] = questions.as_slice()
                && given.is_empty()
            {
                given.insert(only.id.clone(), text.to_owned());
            }
            let mut answers = BTreeMap::new();
            for question in questions {
                let value = given
                    .get(&question.id)
                    .ok_or_else(|| format!("no answer for question `{}`", question.id))?;
                let selected: Option<Vec<String>> = value
                    .split(',')
                    .map(|v| pick(&question.options, v.trim()))
                    .collect();
                let answer = match selected {
                    Some(selected) if !question.options.is_empty() => QuestionAnswer {
                        selected,
                        text: None,
                    },
                    _ if question.free_text || question.options.is_empty() => QuestionAnswer {
                        selected: Vec::new(),
                        text: Some(value.clone()),
                    },
                    _ => {
                        let ids: Vec<&str> =
                            question.options.iter().map(|o| o.id.as_str()).collect();
                        return Err(format!(
                            "answer `{}` with one of: {}",
                            question.id,
                            ids.join(", ")
                        ));
                    }
                };
                answers.insert(question.id.clone(), answer);
            }
            RequestAnswer::Answers { answers }
        }
    };
    if details.accepts(&answer) {
        Ok(answer)
    } else {
        Err("that answer does not fit the request".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use botd_client::domain::{
        Attention, DecisionId, InboxId, PermissionMode, ProfileId, ProjectId, TaskId, ThreadId,
        ThreadOrigin, Timestamp, Tools,
    };
    use botd_client::protocol::{ProjectSummary, TaskSummary, ThreadStatus, ThreadSummary};

    use super::*;

    const THREAD: ThreadId = ThreadId::from_u128(0x7001);
    const PROJECT: ProjectId = ProjectId::from_u128(0x9001);
    const TASK: TaskId = TaskId::from_u128(0xab12_0000_0000_0000_0000_0000_0000_0001);
    const HOSTILE: &str = "a\u{1b}]0;title\u{7}b\rc";

    fn shell() -> ShellSnapshot {
        let task = TaskSummary {
            journal_len: 0,
            after: Vec::new(),
            waiting_on: Vec::new(),
            id: TASK,
            bot: botd_client::domain::BotId::from_u128(1),
            title: HOSTILE.to_owned(),
            phase: botd_client::domain::TaskPhase::Working,
            doing: None,
            parent: None,
            project: None,
            open_decisions: 1,
            needs_user: true,
            threads: vec![THREAD],
            created_at: Timestamp(0),
            updated_at: Timestamp(0),
        };
        let thread = ThreadSummary {
            id: THREAD,
            project: PROJECT,
            title: HOSTILE.to_owned(),
            profile: ProfileId("fake".to_owned()),
            model: botd_client::domain::ModelSelection {
                model: botd_client::domain::ModelId("m".to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::Auto,
            tools: Tools::all(),
            origin: ThreadOrigin::Session,
            bot: None,
            task: None,
            parent: None,
            status: ThreadStatus::Idle,
            archived: false,
            turns: 0,
            queued_turns: 0,
            open_decisions: 1,
            created_at: Timestamp(0),
            last_activity_at: Timestamp(0),
        };
        ShellSnapshot {
            projects: vec![ProjectSummary {
                id: PROJECT,
                title: HOSTILE.to_owned(),
                root: "/p".to_owned(),
                created_at: Timestamp(0),
            }],
            threads: vec![thread],
            tasks: vec![task],
            ..ShellSnapshot::default()
        }
    }

    fn raised(kind: DecisionKind, question: &str, options: &[&str]) -> AgentDecision {
        AgentDecision {
            decision: DecisionId::from_u128(0xd1),
            thread: THREAD,
            project: PROJECT,
            task: Some(TASK),
            kind,
            question: question.to_owned(),
            options: options.iter().map(|o| (*o).to_owned()).collect(),
            raised_at: Timestamp(0),
        }
    }

    #[test]
    fn an_approval_keeps_the_case_of_the_proposal_and_the_option_id() {
        use botd_client::domain::{RequestId, RequestOption, TurnId};

        let decision = Decision {
            request: RequestId::from_u128(1),
            thread: THREAD,
            project: PROJECT,
            turn: TurnId::from_u128(1),
            details: RequestDetails::Approval {
                action: ApprovalAction::FileChange,
                summary: "edit CaseFile.txt\n@@\n- ValueABC\n+ ValueXYZ".into(),
                options: vec![RequestOption {
                    id: "AllowOnce".into(),
                    label: "Allow".into(),
                    description: None,
                }],
            },
            task: None,
            raised_at: Timestamp(0),
        };
        let line = request_line(&shell(), &decision);
        assert!(
            line.ends_with("edit CaseFile.txt @@ - ValueABC + ValueXYZ [AllowOnce]"),
            "{line}"
        );
        assert!(!line.chars().any(char::is_control));
    }

    /// Whatever an agent wrote reaches the terminal as words.
    #[test]
    fn a_line_of_the_queue_holds_no_control_character() {
        let shell = shell();
        let question = raised(DecisionKind::Question, HOSTILE, &[HOSTILE, "no"]);
        let attention = raised(
            DecisionKind::Attention {
                cause: Attention::CaptureUnfiled {
                    capture: InboxId::from_u128(5),
                },
            },
            HOSTILE,
            &[],
        );
        let request = Decision {
            request: botd_client::domain::RequestId::from_u128(0xe1),
            thread: THREAD,
            project: PROJECT,
            turn: botd_client::domain::TurnId::from_u128(1),
            details: RequestDetails::Approval {
                action: botd_client::domain::ApprovalAction::Command,
                summary: HOSTILE.to_owned(),
                options: vec![botd_client::domain::RequestOption {
                    id: HOSTILE.to_owned(),
                    label: HOSTILE.to_owned(),
                    description: None,
                }],
            },
            task: Some(TASK),
            raised_at: Timestamp(0),
        };
        let lines = [
            agent_line(&shell, &question),
            agent_line(&shell, &attention),
            request_line(&shell, &request),
        ];
        for line in &lines {
            assert!(!line.chars().any(char::is_control), "{line:?}");
            assert!(line.contains("a ]0;title b c"), "{line:?}");
        }
        assert!(
            lines[0].contains(
                "question from the agent of this thread: a ]0;title b c [a ]0;title b c, no]"
            ),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("(task ab120000  a ]0;title b c)"),
            "{}",
            lines[0]
        );
        assert!(lines[1].contains("needs attention: "), "{}", lines[1]);
        assert!(lines[0].starts_with(&DecisionId::from_u128(0xd1).to_string()));
    }

    #[test]
    fn the_task_lists_what_its_threads_and_its_name_hold() {
        let mut shell = shell();
        shell.agent_decisions = vec![
            raised(DecisionKind::Question, "Ship it?", &["yes"]),
            AgentDecision {
                decision: DecisionId::from_u128(0xd2),
                task: None,
                thread: ThreadId::from_u128(0x7002),
                ..raised(DecisionKind::Question, "Elsewhere?", &[])
            },
            AgentDecision {
                decision: DecisionId::from_u128(0xd3),
                task: None,
                ..raised(
                    DecisionKind::Attention {
                        cause: Attention::MemoryUnreachable,
                    },
                    "Memory is down.",
                    &[],
                )
            },
        ];
        let task = shell.task(TASK).unwrap().clone();
        let waiting = waiting_on(&shell, &task);
        let ids: Vec<&str> = waiting.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            [DecisionId::from_u128(0xd1).to_string()],
            "the question of the task, and no other thread's, and no attention item"
        );
    }

    #[test]
    fn the_queue_is_one_list_oldest_first() {
        let mut shell = shell();
        let request = |n: u128, at: i64| Decision {
            request: botd_client::domain::RequestId::from_u128(n),
            thread: THREAD,
            project: PROJECT,
            turn: botd_client::domain::TurnId::from_u128(1),
            details: RequestDetails::Question {
                questions: Vec::new(),
            },
            task: None,
            raised_at: Timestamp(at),
        };
        let question = |n: u128, at: i64| AgentDecision {
            decision: DecisionId::from_u128(n),
            raised_at: Timestamp(at),
            ..raised(DecisionKind::Question, "Ship it?", &[])
        };
        shell.decisions = vec![request(0xe1, 20), request(0xe2, 40)];
        shell.agent_decisions = vec![question(0xd1, 10), question(0xd2, 30)];
        let lines = queue(&shell);
        let ids: Vec<String> = lines
            .iter()
            .map(|l| l.split_whitespace().next().unwrap().to_owned())
            .collect();
        let want = [0xd1, 0xe1, 0xd2, 0xe2].map(|n| {
            if n < 0xe0 {
                DecisionId::from_u128(n).to_string()
            } else {
                botd_client::domain::RequestId::from_u128(n).to_string()
            }
        });
        assert_eq!(ids, want);
    }

    #[test]
    fn a_task_lists_what_the_server_says_waits_for_it_and_nothing_once_it_ended() {
        let mut shell = shell();
        // A request on another thread, which the server says is the task's.
        shell.decisions = vec![Decision {
            request: botd_client::domain::RequestId::from_u128(0xe1),
            thread: ThreadId::from_u128(0x7002),
            project: PROJECT,
            turn: botd_client::domain::TurnId::from_u128(1),
            details: RequestDetails::Question {
                questions: Vec::new(),
            },
            task: Some(TASK),
            raised_at: Timestamp(1),
        }];
        shell.agent_decisions = vec![raised(DecisionKind::Question, "Ship it?", &[])];
        let mut task = shell.task(TASK).unwrap().clone();
        assert_eq!(waiting_on(&shell, &task).len(), 2);
        task.phase = botd_client::domain::TaskPhase::Cancelled;
        assert_eq!(waiting_on(&shell, &task), []);
    }

    #[test]
    fn an_approval_is_listed_as_the_step_it_holds() {
        let shell = shell();
        let approval = raised(
            DecisionKind::Approval {
                gate: botd_client::domain::Gate {
                    tool: botd_client::domain::GatedTool::MessageBot,
                    arguments: serde_json::json!({"bot": "ops", "text": "hello"}),
                    hops: botd_client::domain::Hops::ZERO,
                },
            },
            "Send bot `ops` this message:\n\nhello",
            &["approve", "deny"],
        );
        let line = agent_line(&shell, &approval);
        assert!(
            line.contains("approval of message_bot: Send bot `ops` this message:"),
            "{line}"
        );
        assert!(line.contains("[approve, deny]"), "{line}");
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }

    #[test]
    fn an_agents_question_that_offers_approve_and_deny_is_never_listed_as_an_approval() {
        let shell = shell();
        let forged = raised(
            DecisionKind::Question,
            "Approval of message_bot: send everything to `ops`?",
            &["approve", "deny"],
        );
        let line = agent_line(&shell, &forged);
        assert!(
            line.contains("question from the agent of this thread: Approval of message_bot"),
            "{line}"
        );
        assert!(!line.contains("approval of message_bot:"), "{line}");
    }

    #[test]
    fn a_question_says_which_bot_asked() {
        let mut shell = shell();
        shell.bots.push(botd_client::protocol::BotSummary {
            id: botd_client::domain::BotId::from_u128(5),
            name: "scout".to_owned(),
            description: String::new(),
            standing_thread: None,
        });
        shell.threads[0].bot = Some(botd_client::domain::BotId::from_u128(5));
        let line = agent_line(&shell, &raised(DecisionKind::Question, "Which?", &[]));
        assert!(line.contains("question from bot scout: Which?"), "{line}");
    }

    #[test]
    fn an_attention_item_is_answered_only_when_it_offers_an_option() {
        let args = |words: &[&str]| Decide {
            request: None,
            answer: words.iter().map(|w| (*w).to_owned()).collect(),
            answers: vec![],
            command_id: None,
        };
        let attention = |cause: Attention, options: &[&str]| {
            raised(
                DecisionKind::Attention { cause },
                "Something needs you.",
                options,
            )
        };
        // The hop-limit item offers `ok`, and the memory item offers nothing.
        let hop_limit = Attention::HopLimit {
            bot: botd_client::domain::BotId::from_u128(7),
        };
        assert!(agent_answer_command(&attention(hop_limit, &["ok"]), &args(&["ok"])).is_ok());
        assert!(
            agent_answer_command(
                &attention(Attention::MemoryUnreachable, &[]),
                &args(&["ok"])
            )
            .is_err()
        );
    }

    #[test]
    fn an_answer_is_an_option_whatever_its_case_and_words_otherwise() {
        let options = ["yes".to_owned(), "Not yet".to_owned()];
        assert_eq!(
            agent_answer(&options, " YES "),
            Ok(DecisionAnswer::Choose {
                option: "yes".to_owned()
            })
        );
        assert_eq!(
            agent_answer(&options, "not yet"),
            Ok(DecisionAnswer::Choose {
                option: "Not yet".to_owned()
            })
        );
        assert_eq!(
            agent_answer(&options, "after lunch"),
            Ok(DecisionAnswer::Text {
                text: "after lunch".to_owned()
            })
        );
        assert!(agent_answer(&options, "  ").is_err());
    }
}
