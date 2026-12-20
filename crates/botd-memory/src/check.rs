//! `botd memory check`: whether a memory server keeps the memory protocol
//! and the promises of Priming a client can see from outside.
//!
//! Every rule is a [`Rule`], run in the order of [`Rule::ALL`], and each
//! ends as a [`Finding`]: passed, failed, or skipped with the reason it
//! could not be checked. The check writes only as its own agent,
//! [`AGENT`], never as a real bot or into the person's mind, and forgets
//! what it wrote when the server offers `forget`.

mod block;
mod calls;
mod priming;
mod schema;

use std::time::Duration;

use botd_domain::{BotName, MemoryId};
use hyper::{Method, StatusCode};
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::priming::{Budget, EventKind, Item, PrimeAnswer, PrimeEvent, PrimeRequest};
use crate::transport::{self, Call, Caller, Reply, Route};
use crate::{Target, Tokens};

/// The agent the check acts as. Its mind holds only what the check wrote.
pub const AGENT: &str = "botd-check";
/// The memory protocol version this check knows.
pub const PROTOCOL: &str = "0.1";
/// The Priming version this check knows.
pub const PRIMING: &str = "0.6-draft";
/// The curation calls, in the order capabilities list them.
const CURATION: [&str; 7] = ["list", "read", "edit", "pin", "forget", "export", "import"];
const LAYERS: [&str; 3] = ["standing", "cued", "recent"];

/// The rules, in the order they run. Each one's name, what it holds a
/// server to, and its check are all here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rule {
    Capabilities,
    PrimeAndRemember,
    AnswerSchema,
    MemoryBlock,
    Budget,
    Hashes,
    DecisionId,
    RememberedIsFound,
    AgentRequired,
    PersonRefused,
    BadBody,
    ListedCalls,
    UnlistedCalls,
}

impl Rule {
    pub const ALL: [Self; 13] = [
        Self::Capabilities,
        Self::PrimeAndRemember,
        Self::AnswerSchema,
        Self::MemoryBlock,
        Self::Budget,
        Self::Hashes,
        Self::DecisionId,
        Self::RememberedIsFound,
        Self::AgentRequired,
        Self::PersonRefused,
        Self::BadBody,
        Self::ListedCalls,
        Self::UnlistedCalls,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::PrimeAndRemember => "prime-and-remember",
            Self::AnswerSchema => "answer-schema",
            Self::MemoryBlock => "memory-block",
            Self::Budget => "budget",
            Self::Hashes => "hashes",
            Self::DecisionId => "decision-id",
            Self::RememberedIsFound => "remembered-is-found",
            Self::AgentRequired => "agent-required",
            Self::PersonRefused => "person-refused",
            Self::BadBody => "bad-body",
            Self::ListedCalls => "listed-calls",
            Self::UnlistedCalls => "unlisted-calls",
        }
    }

    /// What the rule holds a server to, in one line.
    pub fn says(self) -> &'static str {
        match self {
            Self::Capabilities => {
                "GET /v1/capabilities names the protocol and Priming versions, the server, and only known calls."
            }
            Self::PrimeAndRemember => {
                "Capabilities list prime and remember; remember answers 201 with an id and prime answers 200."
            }
            Self::AnswerSchema => {
                "A priming has every field answer.schema.json requires, and each ref is the start of its id."
            }
            Self::MemoryBlock => {
                "Each layer's text is its items rendered by the memory block rules, and each item's tokens is right."
            }
            Self::Budget => {
                "Each layer's items fit the budget sent; a memory that does not fit is left out whole and counted."
            }
            Self::Hashes => {
                "standing.hash and context_hash are the SHA-256 Priming names; the current hash gives `unchanged` alone."
            }
            Self::DecisionId => "Every priming has a decision id of its own.",
            Self::RememberedIsFound => {
                "A remembered episode comes back in a later priming, or in list where the server offers it."
            }
            Self::AgentRequired => {
                "A call with no agent, or a name that breaks the rule, gets 400 (on TCP, no token gets 401)."
            }
            Self::PersonRefused => "prime and remember as the person get 403.",
            Self::BadBody => {
                "A body that breaks the protocol gets 400 with the protocol's error body."
            }
            Self::ListedCalls => {
                "Every curation call the server lists answers good input and refuses bad input."
            }
            Self::UnlistedCalls => {
                "Every curation call the server leaves out answers 501 `unsupported`."
            }
        }
    }

    async fn check(self, probe: &mut Probe) -> Verdict {
        match self {
            Self::Capabilities => probe.capabilities(),
            Self::PrimeAndRemember => probe.prime_and_remember().await,
            Self::AnswerSchema => probe.answer_schema(),
            Self::MemoryBlock => probe.memory_block(),
            Self::Budget => probe.budget().await,
            Self::Hashes => probe.hashes().await,
            Self::DecisionId => probe.decision_ids(),
            Self::RememberedIsFound => probe.remembered_is_found().await,
            Self::AgentRequired => probe.agent_required().await,
            Self::PersonRefused => probe.person_refused().await,
            Self::BadBody => probe.bad_body().await,
            Self::ListedCalls => probe.listed_calls().await,
            Self::UnlistedCalls => probe.unlisted_calls().await,
        }
    }
}

impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    /// The rule does not apply to this server, or could not be checked.
    Skip,
}

/// How one rule ended, and why, in one line.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Finding {
    pub rule: Rule,
    pub outcome: Outcome,
    pub why: String,
}

/// What the check left in the server.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Cleanup {
    /// It wrote nothing that stayed.
    Nothing,
    /// It forgot every memory it wrote.
    Forgot { count: usize },
    /// These memories are still there, and why.
    Left { ids: Vec<MemoryId>, why: String },
}

/// A check of one server.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Report {
    /// The server's name and version, as its capabilities give them.
    pub server: Option<String>,
    /// The calls its capabilities list.
    pub offered: Vec<String>,
    pub findings: Vec<Finding>,
    pub cleanup: Cleanup,
}

impl Report {
    /// Whether no rule failed.
    pub fn passed(&self) -> bool {
        self.findings.iter().all(|f| f.outcome != Outcome::Fail)
    }

    /// The curation calls the server does not offer.
    pub fn not_offered(&self) -> Vec<&'static str> {
        CURATION
            .into_iter()
            .filter(|c| !self.offered.iter().any(|o| o == c))
            .collect()
    }
}

/// Checks the server at `target`, giving each call `deadline`. Fails only
/// when the server cannot be reached, or over TCP when there is no token
/// for [`AGENT`].
pub async fn check(target: Target, deadline: Duration) -> Result<Report, String> {
    let agent = BotName::new(AGENT)?;
    let route = match target {
        Target::Socket(path) => Route::Socket(path),
        Target::Http { url, tokens } => {
            let tokens = Tokens::new(tokens);
            if tokens.read(&agent)?.is_none() {
                return Err(format!(
                    "{} holds no token for {AGENT}: have the server make one, and store it with \
                     `botd memory login {AGENT}`",
                    tokens.path().display()
                ));
            }
            Route::http(&url, tokens)?
        }
    };
    let mut probe = Probe {
        route,
        deadline,
        agent,
        run: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
        capabilities: Err(String::new()),
        offered: Vec::new(),
        marker: None,
        first: Err("no priming was asked for".to_owned()),
        decisions: Vec::new(),
        wrote: Vec::new(),
    };
    let reply = probe
        .send(Caller::Nobody, Method::GET, "/v1/capabilities", None)
        .await?;
    probe.capabilities = json_of(Ok(reply), StatusCode::OK, "GET /v1/capabilities");
    if let Ok(caps) = &probe.capabilities
        && let Some(calls) = caps["calls"].as_array()
    {
        probe.offered = calls
            .iter()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect();
    }
    let mut findings = Vec::new();
    for rule in Rule::ALL {
        let Verdict { outcome, why } = rule.check(&mut probe).await;
        findings.push(Finding { rule, outcome, why });
    }
    let cleanup = probe.clean_up().await;
    let server = probe.capabilities.as_ref().ok().and_then(|caps| {
        let server = &caps["server"];
        Some(format!(
            "{} {}",
            server["name"].as_str()?,
            server["version"].as_str().unwrap_or("")
        ))
    });
    Ok(Report {
        server,
        offered: probe.offered,
        findings,
        cleanup,
    })
}

struct Verdict {
    outcome: Outcome,
    why: String,
}

fn pass(why: impl Into<String>) -> Verdict {
    Verdict {
        outcome: Outcome::Pass,
        why: why.into(),
    }
}

fn fail(why: impl Into<String>) -> Verdict {
    Verdict {
        outcome: Outcome::Fail,
        why: why.into(),
    }
}

fn skip(why: impl Into<String>) -> Verdict {
    Verdict {
        outcome: Outcome::Skip,
        why: why.into(),
    }
}

/// What broke a rule. Empty, the rule passed.
#[derive(Default)]
struct Problems(Vec<String>);

impl Problems {
    fn push(&mut self, problem: impl Into<String>) {
        self.0.push(problem.into());
    }

    /// The value, or `None` with the error noted.
    fn note<T>(&mut self, result: Result<T, String>) -> Option<T> {
        result.map_err(|why| self.push(why)).ok()
    }

    fn verdict(self, passed: impl Into<String>) -> Verdict {
        if self.0.is_empty() {
            pass(passed)
        } else {
            fail(self.0.join("; "))
        }
    }
}

/// A priming the check asked for, as it came and as it parsed.
struct Primed {
    raw: Value,
    answer: PrimeAnswer,
}

/// A memory the check wrote, and whether it went to the person's mind
/// because the server failed to refuse it.
struct Written {
    id: MemoryId,
    person: bool,
}

/// The check's state as its rules run.
struct Probe {
    route: Route,
    deadline: Duration,
    agent: BotName,
    /// Twelve hex digits that mark this run's memories and events.
    run: String,
    capabilities: Result<Value, String>,
    offered: Vec<String>,
    /// The episode the check remembered, with its text.
    marker: Option<(MemoryId, String)>,
    /// The first priming, asked for after the marker was remembered.
    first: Result<Primed, String>,
    /// The decision id of every priming, in order.
    decisions: Vec<String>,
    wrote: Vec<Written>,
}

impl Probe {
    fn over_tcp(&self) -> bool {
        matches!(self.route, Route::Tcp { .. })
    }

    fn offers(&self, call: &str) -> bool {
        self.offered.iter().any(|c| c == call)
    }

    async fn send(
        &self,
        caller: Caller<'_>,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Reply, String> {
        let call = Call {
            method,
            path: path.to_owned(),
            body,
            bulk: false,
        };
        match tokio::time::timeout(self.deadline, transport::send(&self.route, caller, call)).await
        {
            Err(_) => Err(format!(
                "no answer within {} s",
                self.deadline.as_secs_f32()
            )),
            Ok(sent) => sent.map_err(|e| e.to_string()),
        }
    }

    /// Sends `body` as JSON, as the check's agent.
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, String> {
        let body = body.map(|b| b.to_string().into_bytes());
        self.send(Caller::Agent(&self.agent), method, path, body)
            .await
    }

    /// `POST /v1/memories` as `caller`, keeping the id of anything the
    /// server stored so the check can forget it.
    async fn remember(&mut self, caller: Caller<'_>, body: &Value) -> Result<Reply, String> {
        let person = matches!(caller, Caller::Raw("person"));
        let reply = self
            .send(
                caller,
                Method::POST,
                "/v1/memories",
                Some(body.to_string().into_bytes()),
            )
            .await?;
        if reply.status.is_success()
            && let Some(id) = created(&reply)
        {
            self.wrote.push(Written { id, person });
        }
        Ok(reply)
    }

    /// Asks for a priming as the check's agent, and keeps its decision id.
    async fn prime(&mut self, request: &PrimeRequest) -> Result<Primed, String> {
        let body = serde_json::to_value(request).expect("a request serializes");
        let raw = json_of(
            self.call(Method::POST, "/v1/prime", Some(&body)).await,
            StatusCode::OK,
            "prime",
        )?;
        let answer: PrimeAnswer = serde_json::from_value(raw.clone())
            .map_err(|e| format!("prime's answer does not parse: {e}"))?;
        self.decisions.push(answer.decision_id.clone());
        Ok(Primed { raw, answer })
    }

    /// A priming request whose event repeats the marker's words.
    fn request(&self, budget: Budget, standing_hash: Option<String>) -> PrimeRequest {
        request(
            &format!("botd check {} orchard gate", self.run),
            budget,
            standing_hash,
        )
    }
}

/// A priming request for an event of `text`, in the agent's default
/// channel.
fn request(text: &str, budget: Budget, standing_hash: Option<String>) -> PrimeRequest {
    PrimeRequest {
        channel_id: None,
        event: PrimeEvent {
            text: text.to_owned(),
            kind: EventKind::Message,
            subject_ids: Vec::new(),
        },
        budget,
        standing_hash,
    }
}

/// The JSON body of an answer that must have `status`.
fn json_of(reply: Result<Reply, String>, status: StatusCode, what: &str) -> Result<Value, String> {
    let reply = reply.map_err(|e| format!("{what}: {e}"))?;
    if reply.status != status {
        return Err(format!(
            "{what} answered {}, not {}",
            reply.status.as_u16(),
            status.as_u16()
        ));
    }
    serde_json::from_slice(&reply.body)
        .map_err(|e| format!("{what} answered a body that is not JSON: {e}"))
}

/// Whether `reply` refuses with `status` and the protocol's error body
/// holding `code`.
fn refusal(
    reply: Result<Reply, String>,
    status: StatusCode,
    code: &str,
    what: &str,
) -> Result<(), String> {
    let reply = reply.map_err(|e| format!("{what}: {e}"))?;
    if reply.status != status {
        return Err(format!(
            "{what} answered {}, not {}",
            reply.status.as_u16(),
            status.as_u16()
        ));
    }
    let body: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    let error = &body["error"];
    if error["code"] != code || error["message"].as_str().is_none_or(str::is_empty) {
        return Err(format!(
            "{what} answered {} without the error body `{{\"error\":{{\"code\":\"{code}\",\"message\":…}}}}`",
            status.as_u16()
        ));
    }
    Ok(())
}

fn id_in(value: &Value) -> Option<MemoryId> {
    value["id"].as_str()?.parse().ok()
}

fn created(reply: &Reply) -> Option<MemoryId> {
    id_in(&serde_json::from_slice(&reply.body).ok()?)
}
