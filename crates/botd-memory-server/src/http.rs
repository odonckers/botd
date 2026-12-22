//! The memory protocol's routes over HTTP/1.1, answered by a [`Server`].

use std::convert::Infallible;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::Serialize;
use uuid::Uuid;

use crate::access::{self, Permit, Proof};
use crate::body::{self, PrimeBody};
use crate::curation::{Call, ListQuery};
use crate::error::{ApiError, Code};
use crate::memory::{Kind, Mind, from_word};
use crate::priming::{Budget, PrimeAnswer, PrimeRequest};
use crate::{Server, ServerInfo};

/// The largest body a server reads, for an import.
const MAX_BODY: usize = 64 * 1024 * 1024;

/// What `GET /v1/capabilities` answers.
#[derive(Serialize)]
struct Capabilities {
    protocol: &'static str,
    priming: &'static str,
    server: Named,
    calls: Vec<&'static str>,
}

#[derive(Serialize)]
struct Named {
    name: &'static str,
    version: &'static str,
}

/// The capabilities of a server, as JSON: `prime` and `remember`, then the
/// curation calls it offers.
pub fn capabilities<S: Server>(info: &ServerInfo) -> Vec<u8> {
    let calls = ["prime", "remember"]
        .into_iter()
        .chain(
            Call::ALL
                .into_iter()
                .filter(|c| offers::<S>(*c))
                .map(Call::name),
        )
        .collect();
    json(&Capabilities {
        protocol: crate::PROTOCOL_VERSION,
        priming: crate::PRIMING_VERSION,
        server: Named {
            name: info.name,
            version: info.version,
        },
        calls,
    })
}

fn offers<S: Server>(call: Call) -> bool {
    S::CALLS.contains(&call)
}

/// What `POST /v1/memories` answers.
#[derive(Serialize)]
struct Created {
    id: Uuid,
}

/// What a route answers: a status and a JSON body, or none for `204`.
type Answer = Result<(StatusCode, Option<Vec<u8>>), ApiError>;

/// What every connection shares.
pub struct Shared<S> {
    pub server: S,
    pub info: ServerInfo,
    pub capabilities: Vec<u8>,
    pub policy: Option<std::path::PathBuf>,
}

pub async fn handle<S: Server>(
    shared: Arc<Shared<S>>,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let public = parts.method == Method::GET
        && parts.uri.path().trim_start_matches('/') == "v1/capabilities";
    let proof = if let Some(policy) = shared.policy.clone().filter(|_| !public) {
        let proof = Proof::parse(&parts.headers);
        let Some(valid) = tokio::task::spawn_blocking(move || {
            let proof = proof?;
            proof.authenticate(&policy)?;
            Some(proof)
        })
        .await
        .ok()
        .flatten() else {
            eprintln!("memory authentication denied");
            return Ok(respond(shared.info.name, Err(access::denied())));
        };
        Some(valid)
    } else {
        None
    };
    let body = match Limited::new(body, MAX_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return Ok(respond(
                shared.info.name,
                Err(ApiError::bad_request(
                    "The body could not be read, or is larger than 64 MiB.",
                )),
            ));
        }
    };
    let agent = parts
        .headers
        .get("memory-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let name = shared.info.name;
    let answer = tokio::task::spawn_blocking(move || {
        let permit = match (&shared.policy, proof) {
            (Some(path), Some(proof)) => Some(proof.authenticate(path).ok_or_else(|| {
                eprintln!("memory authorization expired or withdrawn");
                access::denied()
            })?),
            (Some(_), None) if !public => return Err(access::denied()),
            _ => None,
        };
        route(
            &shared,
            permit.as_ref(),
            &parts.method,
            parts.uri.path(),
            parts.uri.query().unwrap_or(""),
            agent.as_deref(),
            &body,
        )
    })
    .await
    .unwrap_or_else(|_| {
        Err(ApiError::new(
            Code::Internal,
            format!("{name} failed while answering."),
        ))
    });
    Ok(respond(name, answer))
}

fn respond(name: &str, answer: Answer) -> Response<Full<Bytes>> {
    #[derive(Serialize)]
    struct ErrorBody {
        error: ApiError,
    }
    let (status, body) = match answer {
        Ok(ok) => ok,
        Err(error) => {
            if error.code == Code::Internal {
                eprintln!("{name}: {}", error.message);
            }
            (error.code.status(), Some(json(&ErrorBody { error })))
        }
    };
    let mut response = Response::builder().status(status);
    let body = match body {
        Some(bytes) => {
            response = response.header("content-type", "application/json");
            Full::new(Bytes::from(bytes))
        }
        None => Full::new(Bytes::new()),
    };
    response
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

fn route<S: Server>(
    shared: &Shared<S>,
    permit: Option<&Permit>,
    method: &Method,
    path: &str,
    query: &str,
    agent: Option<&str>,
    body: &[u8],
) -> Answer {
    let server = &shared.server;
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if let (&Method::GET, ["v1", "capabilities"]) = (method, segments.as_slice()) {
        return Ok((StatusCode::OK, Some(shared.capabilities.clone())));
    }
    let agent = agent.and_then(Mind::parse).ok_or_else(|| {
        ApiError::bad_request(
            "The Memory-Agent header must name an agent: 1 to 64 lowercase letters, digits and -.",
        )
    })?;
    let query = parse_query(query);
    let authorize = |name: &str| {
        if let Some(grant) = permit {
            grant.check(name, &query)?;
        }
        Ok::<(), ApiError>(())
    };
    let call = |call: Call| {
        authorize(call.name())?;
        if offers::<S>(call) {
            mind(&agent, &query)
        } else {
            Err(ApiError::unsupported(call))
        }
    };
    match (method, segments.as_slice()) {
        (&Method::POST, ["v1", "prime"]) => {
            authorize("prime_with_person")?;
            let request = prime_request(body::parse(body)?);
            if agent.is_person() {
                return Err(ApiError::new(
                    Code::Forbidden,
                    "A priming is only for an agent, not for the person.",
                ));
            }
            let layers = server.prime(&agent, &request)?;
            ok(&PrimeAnswer::new(
                &request,
                layers,
                shared.info.policy_version,
            ))
        }
        (&Method::POST, ["v1", "memories"]) => {
            authorize("remember")?;
            let body = body::parse(body)?;
            if agent.is_person() {
                return Err(ApiError::new(
                    Code::Forbidden,
                    "The person's memory is written by editing or importing, not by remember.",
                ));
            }
            let id = server.remember(&agent, body)?;
            Ok((StatusCode::CREATED, Some(json(&Created { id }))))
        }
        (&Method::GET, ["v1", "memories"]) => {
            let mind = call(Call::List)?;
            ok(&server.list(&mind, &list_query(&query)?)?)
        }
        (&Method::GET, ["v1", "memories", id]) => {
            let mind = call(Call::Read)?;
            ok(&server.read(&mind, memory_id(id)?)?)
        }
        (&Method::PATCH, ["v1", "memories", id]) => {
            let mind = call(Call::Edit)?;
            ok(&server.edit(&mind, memory_id(id)?, body::parse(body)?)?)
        }
        (&Method::DELETE, ["v1", "memories", id]) => {
            let mind = call(Call::Forget)?;
            server.forget(&mind, memory_id(id)?)?;
            Ok((StatusCode::NO_CONTENT, None))
        }
        (&Method::PUT | &Method::DELETE, ["v1", "memories", id, "pin"]) => {
            let mind = call(Call::Pin)?;
            ok(&server.pin(&mind, memory_id(id)?, method == Method::PUT)?)
        }
        (&Method::GET, ["v1", "export"]) => ok(&server.export(&call(Call::Export)?)?),
        (&Method::POST, ["v1", "import"]) => {
            let mind = call(Call::Import)?;
            ok(&server.import(&mind, body::parse(body)?)?)
        }
        _ => Err(ApiError::new(Code::NotFound, "No such route.")),
    }
}

/// A checked priming body, with Priming's default budgets and a new
/// decision id.
fn prime_request(body: PrimeBody) -> PrimeRequest {
    let given = body.budget.unwrap_or_default();
    let layer = |b: Option<body::LayerBudget>, default| b.map_or(default, |b| b.0);
    PrimeRequest {
        decision_id: Uuid::now_v7(),
        channel_id: body.channel_id.map(|c| c.0),
        text: body.event.text.0,
        subject_ids: body.event.subject_ids.map(|s| s.0).unwrap_or_default(),
        budget: Budget {
            standing: layer(given.standing, Budget::DEFAULT.standing),
            cued: layer(given.cued, Budget::DEFAULT.cued),
            recent: layer(given.recent, Budget::DEFAULT.recent),
        },
        standing_hash: body.standing_hash.map(|h| h.0),
    }
}

#[expect(clippy::unnecessary_wraps, reason = "every route answers an Answer")]
fn ok(value: &impl Serialize) -> Answer {
    Ok((StatusCode::OK, Some(json(value))))
}

fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("answers serialize")
}

fn memory_id(segment: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(segment).map_err(|_| ApiError::bad_request("A memory id must be a UUID."))
}

/// The mind a curation call acts on: the agent's own, or with
/// `mind=person` the person's.
fn mind(agent: &Mind, query: &[(String, String)]) -> Result<Mind, ApiError> {
    match query.iter().rev().find(|(k, _)| k == "mind") {
        None => Ok(agent.clone()),
        Some((_, name)) if name == "person" => Ok(Mind::person()),
        Some((_, name)) if name == agent.as_str() => Ok(agent.clone()),
        Some(_) => Err(ApiError::new(
            Code::Forbidden,
            "An agent may reach only its own mind and the person's.",
        )),
    }
}

fn list_query(query: &[(String, String)]) -> Result<ListQuery, ApiError> {
    let mut list = ListQuery {
        limit: 50,
        ..ListQuery::default()
    };
    for (key, value) in query {
        match key.as_str() {
            "kind" => list.kinds.push(from_word::<Kind>(value).ok_or_else(|| {
                ApiError::bad_request("`kind` must be episode, fact, intent or trait.")
            })?),
            "pinned" => {
                list.pinned_only = match value.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(ApiError::bad_request("`pinned` must be true or false.")),
                }
            }
            "q" => list.q = Some(value.clone()),
            "limit" => {
                list.limit = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=500).contains(n))
                    .ok_or_else(|| ApiError::bad_request("`limit` must be from 1 to 500."))?;
            }
            "cursor" => list.cursor = Some(value.clone()),
            _ => {}
        }
    }
    Ok(list)
}

/// `a=1&b=x%20y` as pairs, percent-decoded, `+` as a space.
fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect()
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
