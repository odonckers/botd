//! The memory protocol's routes over HTTP/1.1.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{ApiError, Code};
use crate::memory::{Kind, Mind};
use crate::store::{ListQuery, Store};

/// The largest body botmemd reads, for an import.
const MAX_BODY: usize = 64 * 1024 * 1024;

pub const CALLS: [&str; 9] = [
    "prime", "remember", "list", "read", "edit", "pin", "forget", "export", "import",
];

pub fn capabilities() -> Value {
    json!({
        "protocol": "0.1",
        "priming": "0.6-draft",
        "server": {"name": "botmemd", "version": env!("CARGO_PKG_VERSION")},
        "calls": CALLS,
    })
}

/// What a route answers: a status and a JSON body, or none for `204`.
type Answer = Result<(StatusCode, Option<Value>), ApiError>;

pub async fn handle(
    store: Arc<Mutex<Store>>,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let body = match Limited::new(body, MAX_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return Ok(respond(Err(ApiError::bad_request(
                "The body could not be read, or is larger than 64 MiB.",
            ))));
        }
    };
    let agent = parts
        .headers
        .get("memory-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let answer = tokio::task::spawn_blocking(move || {
        let mut store = store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        route(
            &mut store,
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
            "botmemd failed while answering.",
        ))
    });
    Ok(respond(answer))
}

fn respond(answer: Answer) -> Response<Full<Bytes>> {
    let (status, body) = match answer {
        Ok(ok) => ok,
        Err(e) => (
            StatusCode::from_u16(e.code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Some(json!({"error": {"code": e.code.as_str(), "message": e.message}})),
        ),
    };
    let mut response = Response::builder().status(status);
    let body = match body {
        Some(value) => {
            response = response.header("content-type", "application/json");
            Full::new(Bytes::from(value.to_string()))
        }
        None => Full::new(Bytes::new()),
    };
    response
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

fn route(
    store: &mut Store,
    method: &Method,
    path: &str,
    query: &str,
    agent: Option<&str>,
    body: &[u8],
) -> Answer {
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if let (&Method::GET, ["v1", "capabilities"]) = (method, segments.as_slice()) {
        return ok(capabilities());
    }
    let agent = agent.and_then(Mind::parse).ok_or_else(|| {
        ApiError::bad_request(
            "The Memory-Agent header must name an agent: 1 to 64 lowercase letters, digits and -.",
        )
    })?;
    let query = parse_query(query);
    let json = || -> Result<Value, ApiError> {
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request("The body is not JSON."))
    };
    match (method, segments.as_slice()) {
        (&Method::POST, ["v1", "prime"]) => ok(store.prime(&agent, &json()?)?),
        (&Method::POST, ["v1", "memories"]) => {
            let id = store.remember(&agent, &json()?)?;
            Ok((StatusCode::CREATED, Some(json!({"id": id.to_string()}))))
        }
        (&Method::GET, ["v1", "memories"]) => {
            ok(store.list(&mind(&agent, &query)?, &list_query(&query)?)?)
        }
        (&Method::GET, ["v1", "memories", id]) => {
            ok(store.read(&mind(&agent, &query)?, memory_id(id)?)?)
        }
        (&Method::PATCH, ["v1", "memories", id]) => {
            ok(store.edit(&mind(&agent, &query)?, memory_id(id)?, &json()?)?)
        }
        (&Method::DELETE, ["v1", "memories", id]) => {
            store.forget(&mind(&agent, &query)?, memory_id(id)?)?;
            Ok((StatusCode::NO_CONTENT, None))
        }
        (&Method::PUT | &Method::DELETE, ["v1", "memories", id, "pin"]) => ok(store.pin(
            &mind(&agent, &query)?,
            memory_id(id)?,
            method == Method::PUT,
        )?),
        (&Method::GET, ["v1", "export"]) => ok(store.export(&mind(&agent, &query)?)?),
        (&Method::POST, ["v1", "import"]) => ok(store.import(&mind(&agent, &query)?, &json()?)?),
        _ => Err(ApiError::new(Code::NotFound, "No such route.")),
    }
}

#[expect(clippy::unnecessary_wraps, reason = "every route answers an Answer")]
fn ok(value: Value) -> Answer {
    Ok((StatusCode::OK, Some(value)))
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
            "kind" => list.kinds.push(Kind::parse(value).ok_or_else(|| {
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
            "cursor" => {
                list.offset = value
                    .parse()
                    .map_err(|_| ApiError::bad_request("`cursor` is not one this server gave."))?;
            }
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
