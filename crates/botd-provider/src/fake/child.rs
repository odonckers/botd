//! The fake provider process: reads requests on stdin, plays its script and
//! writes events on stdout.
//!
//! It is plain blocking code with no runtime, so what it does depends only
//! on its script and the requests it reads. Every request it receives, and
//! the pid of every process it starts, is appended to the log file named by
//! [`LOG_ENV`], which tests read to see what reached the provider.

use std::fs::OpenOptions;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use botd_domain::{
    ApprovalAction, ClosedStatus, DeltaChannel, ItemOutcome, ItemResult, ProviderContent,
    RequestDetails, RequestOption, TurnOutcome, Usage,
};

use super::script::{Script, Step};
use super::wire::{Op, Out, Request};

/// Set in a process that should run as the fake provider.
pub const CHILD_ENV: &str = "BOTD_FAKE_PROVIDER";
/// The script text.
pub const SCRIPT_ENV: &str = "BOTD_FAKE_SCRIPT";
/// The file the fake appends what it received to.
pub const LOG_ENV: &str = "BOTD_FAKE_LOG";

/// Whether this process was started to be the fake provider.
pub fn is_child() -> bool {
    std::env::var_os(CHILD_ENV).is_some()
}

/// Runs the fake provider until its stdin closes or its script exits.
pub fn run_child() -> ! {
    let script = match Script::parse(&std::env::var(SCRIPT_ENV).unwrap_or_default()) {
        Ok(script) => script,
        Err(e) => {
            append(
                std::env::var_os(LOG_ENV).map(PathBuf::from).as_deref(),
                &format!("bad script: {e}"),
            );
            std::process::exit(2);
        }
    };
    let log = std::env::var_os(LOG_ENV).map(PathBuf::from);
    let (tx, inbox) = mpsc::channel();
    let reader_log = log.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str::<Request>(&line) {
                Ok(request) => {
                    if tx.send(request).is_err() {
                        break;
                    }
                }
                // The fake has no stderr: it says so in its log.
                Err(e) => append(reader_log.as_deref(), &format!("bad request {line}: {e}")),
            }
        }
    });
    let mut fake = Fake {
        script,
        log,
        inbox,
        eof: false,
        turns: 0,
        items: 0,
        requests: 0,
        ignore_interrupts: false,
        ignore_eof: false,
        answers: Answers::Take,
        open_commands: Vec::new(),
    };
    fake.log(&format!("pid {}", std::process::id()));
    send(&Out::Hello {
        pid: std::process::id(),
    });
    loop {
        let Some(request) = fake.next(None) else {
            continue;
        };
        fake.idle(request);
    }
}

struct Fake {
    script: Script,
    log: Option<PathBuf>,
    inbox: Receiver<Request>,
    /// Stdin closed while the fake ignores that.
    eof: bool,
    turns: usize,
    items: u32,
    requests: u32,
    ignore_interrupts: bool,
    ignore_eof: bool,
    answers: Answers,
    open_commands: Vec<String>,
}

/// What the fake does with an answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answers {
    Take,
    Reject,
    Swallow,
}

/// How a turn ended before its steps ran out.
type End = (TurnOutcome, Ending);

/// What a turn's end says beside its outcome.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    Plain,
    /// The prompt was dropped unread.
    Dropped,
    /// The native thread can take no other turn.
    Broken,
}

impl Fake {
    fn log(&self, line: &str) {
        append(self.log.as_deref(), line);
    }

    /// The next request, waiting until `until` (forever for `None`).
    /// Returns `None` at the deadline. When stdin closes the process exits,
    /// unless the script said to ignore that, and then nothing arrives again.
    fn next(&mut self, until: Option<Instant>) -> Option<Request> {
        if self.eof {
            match until {
                Some(t) => std::thread::sleep(t.saturating_duration_since(Instant::now())),
                None => loop {
                    std::thread::park();
                },
            }
            return None;
        }
        let got = match until {
            None => self
                .inbox
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => self
                .inbox
                .recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        match got {
            Ok(request) => Some(request),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                self.log("eof");
                if !self.ignore_eof {
                    std::process::exit(0);
                }
                self.eof = true;
                None
            }
        }
    }

    /// A request that already arrived, without waiting.
    fn pending(&mut self) -> Option<Request> {
        if self.eof {
            return None;
        }
        self.inbox.try_recv().ok()
    }

    fn idle(&mut self, request: Request) {
        match request.op {
            Op::EnsureThread { resume } => {
                self.log(&format!(
                    "ensure_thread {}",
                    resume.as_deref().unwrap_or("-")
                ));
                let native = resume.unwrap_or_else(|| format!("fake-{}", std::process::id()));
                ack(request.id, Some(native), None);
            }
            Op::StartTurn { text } => {
                self.log(&format!("start_turn {text}"));
                ack(request.id, None, None);
                let steps = self
                    .script
                    .turns
                    .get(self.turns)
                    .cloned()
                    .unwrap_or_default();
                self.turns += 1;
                let (outcome, ending) = match self.run(steps) {
                    Some(end) => end,
                    None => (TurnOutcome::Completed, Ending::Plain),
                };
                send(&Out::Ended {
                    outcome,
                    prompt_dropped: ending == Ending::Dropped,
                    broken: ending == Ending::Broken,
                });
            }
            Op::Interrupt => {
                self.log("interrupt");
                ack(request.id, None, None);
            }
            Op::Answer { request: r, option } => {
                self.log(&format!("answer {r} {option}"));
                ack(request.id, None, Some("no request is open"));
            }
        }
    }

    /// Handles a request that arrived mid-turn. Returns the turn's end when
    /// it was an interrupt the fake honours, and whether it answered
    /// `waiting`.
    fn during(&mut self, request: Request, waiting: Option<&str>) -> (Option<End>, bool) {
        match request.op {
            Op::Interrupt => {
                self.log("interrupt");
                ack(request.id, None, None);
                if self.ignore_interrupts {
                    (None, false)
                } else {
                    (Some((TurnOutcome::Interrupted, Ending::Plain)), false)
                }
            }
            Op::Answer { request: r, option } => {
                self.log(&format!("answer {r} {option}"));
                match self.answers {
                    Answers::Take => {}
                    Answers::Reject => {
                        ack(request.id, None, Some("the fake rejects answers"));
                        return (None, false);
                    }
                    Answers::Swallow => return (None, false),
                }
                let answered = waiting == Some(r.as_str());
                let error = (!answered).then_some("no such open request");
                ack(request.id, None, error);
                (None, answered)
            }
            Op::EnsureThread { resume } => {
                self.log(&format!(
                    "ensure_thread {}",
                    resume.as_deref().unwrap_or("-")
                ));
                let native = resume.unwrap_or_else(|| format!("fake-{}", std::process::id()));
                ack(request.id, Some(native), None);
                (None, false)
            }
            Op::StartTurn { text } => {
                self.log(&format!("start_turn {text}"));
                ack(request.id, None, Some("a turn is running"));
                (None, false)
            }
        }
    }

    /// Waits until `until` (forever for `None`), handling requests. Returns
    /// the turn's end if an interrupt ended it, and whether `waiting` was
    /// answered, which ends the wait.
    fn wait(&mut self, until: Option<Instant>, waiting: Option<&str>) -> (Option<End>, bool) {
        loop {
            if until.is_some_and(|t| Instant::now() >= t) {
                return (None, false);
            }
            let Some(request) = self.next(until) else {
                if until.is_some() {
                    return (None, false);
                }
                continue;
            };
            let (end, answered) = self.during(request, waiting);
            if end.is_some() || answered {
                return (end, answered);
            }
        }
    }

    fn item_id(&mut self) -> String {
        self.items += 1;
        format!("i{}", self.items)
    }

    fn done_item(&mut self, content: ProviderContent) {
        let id = self.item_id();
        send(&Out::Item {
            id,
            content,
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        });
    }

    fn run(&mut self, steps: Vec<Step>) -> Option<End> {
        for step in steps {
            // Requests that arrived while the last step ran.
            while let Some(request) = self.pending() {
                if let (Some(end), _) = self.during(request, None) {
                    return Some(end);
                }
            }
            if let Some(end) = self.step(step) {
                return Some(end);
            }
        }
        None
    }

    /// Opens an approval and waits for its answer, or for an interrupt.
    fn ask(&mut self, summary: String) -> Option<End> {
        self.requests += 1;
        let id = format!("r{}", self.requests);
        let option = |id: &str| RequestOption {
            id: id.to_owned(),
            label: id.to_owned(),
            description: None,
        };
        send(&Out::Request {
            id: id.clone(),
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary,
                options: vec![option("allow"), option("deny")],
            },
        });
        self.wait(None, Some(&id)).0
    }

    fn step(&mut self, step: Step) -> Option<End> {
        match step {
            Step::Started => send(&Out::Started),
            Step::Say(text) => self.done_item(ProviderContent::AssistantMessage { text }),
            Step::Think(text) => self.done_item(ProviderContent::Reasoning { text }),
            Step::Stream(text) => {
                let id = self.item_id();
                for word in text.split_inclusive(' ') {
                    send(&Out::Delta {
                        item: id.clone(),
                        channel: DeltaChannel::AssistantText,
                        text: word.to_owned(),
                    });
                }
                send(&Out::Item {
                    id,
                    content: ProviderContent::AssistantMessage { text },
                    outcome: Some(ItemOutcome {
                        status: ClosedStatus::Completed,
                        result: None,
                    }),
                });
            }
            Step::Command(command) => {
                let id = self.item_id();
                self.open_commands.push(id.clone());
                send(&Out::Item {
                    id,
                    content: ProviderContent::Command { command },
                    outcome: None,
                });
            }
            Step::Done(output) => {
                if let Some(id) = self.open_commands.pop() {
                    send(&Out::Closed {
                        id,
                        outcome: ItemOutcome {
                            status: ClosedStatus::Completed,
                            result: Some(ItemResult::Command {
                                output,
                                exit_code: Some(0),
                            }),
                        },
                    });
                }
            }
            Step::Ask(summary) => return self.ask(summary),
            Step::Usage(input_tokens, output_tokens) => send(&Out::Usage {
                usage: Usage {
                    input_tokens,
                    output_tokens,
                    ..Usage::default()
                },
            }),
            Step::Complete => return Some((TurnOutcome::Completed, Ending::Plain)),
            Step::Fail(message) => return Some((TurnOutcome::Failed { message }, Ending::Plain)),
            Step::Drop => return Some((TurnOutcome::Interrupted, Ending::Dropped)),
            Step::Broken => return Some((TurnOutcome::Completed, Ending::Broken)),
            Step::Hang => return self.wait(None, None).0,
            Step::IgnoreInterrupts => self.ignore_interrupts = true,
            Step::IgnoreEof => self.ignore_eof = true,
            Step::RejectAnswers => self.answers = Answers::Reject,
            Step::SwallowAnswers => self.answers = Answers::Swallow,
            Step::Grandchild => {
                // Left running on purpose: it stands for a helper the agent
                // CLI starts and forgets, which only its process group ties
                // back to the session.
                let sleeper = super::FakeProgram::sleeper();
                #[expect(
                    clippy::zombie_processes,
                    reason = "the grandchild must outlive the fake"
                )]
                let child = std::process::Command::new(&sleeper.program)
                    .args(&sleeper.args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("grandchild starts");
                self.log(&format!("grandchild {}", child.id()));
            }
            Step::Sleep(ms) => {
                let (end, _) = self.wait(Some(Instant::now() + Duration::from_millis(ms)), None);
                if end.is_some() {
                    return end;
                }
            }
            Step::Die(code) => {
                self.log(&format!("die {code}"));
                std::process::exit(code);
            }
            Step::Stray(text) => {
                let id = self.item_id();
                send(&Out::Stray { id, text });
            }
            Step::Vanish => {
                self.log("vanish");
                send(&Out::Vanish);
                std::process::exit(0);
            }
        }
        None
    }
}

/// Appends a line to the fake's log, if it has one.
pub(super) fn append(log: Option<&Path>, line: &str) {
    if let Some(path) = log {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("fake log opens");
        // One write per line: the session and the process both append.
        file.write_all(format!("{line}\n").as_bytes())
            .expect("fake log writes");
    }
}

fn send(out: &Out) {
    let mut stdout = std::io::stdout().lock();
    let line = serde_json::to_string(out).expect("fake output encodes");
    if writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        // Nobody reads any more.
        std::process::exit(0);
    }
}

fn ack(id: u64, native: Option<String>, error: Option<&str>) {
    send(&Out::Ack {
        id,
        native,
        error: error.map(str::to_owned),
    });
}
