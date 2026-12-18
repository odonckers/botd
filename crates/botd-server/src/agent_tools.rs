//! The agent tool endpoint: MCP over HTTP on a loopback address, one bearer
//! token per thread. `docs/protocol/agent-tools.md` is the specification.

use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use botd_domain::ThreadId;
use botd_engine::{AgentTool, Engine};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{ALLOW, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, WWW_AUTHENTICATE};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinSet;

/// The protocol version the endpoint speaks.
const PROTOCOL: &str = "2025-03-26";

/// The largest body the endpoint reads.
const MAX_BODY: usize = 1024 * 1024;

/// The path of the endpoint.
const PATH: &str = "/mcp";

/// The listener, bound before the engine starts so that its address can go
/// to the engine, which hands it to the providers.
pub(crate) struct Endpoint {
    listener: TcpListener,
    url: String,
}

impl Endpoint {
    /// Binds a port on the loopback address and nowhere else.
    pub(crate) async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let url = format!("http://{}{PATH}", listener.local_addr()?);
        Ok(Self { listener, url })
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    /// Answers requests until the task is dropped or aborted, which ends
    /// every connection too.
    pub(crate) async fn serve(self, engine: Engine) {
        let mut connections = JoinSet::new();
        loop {
            while connections.try_join_next().is_some() {}
            let (stream, _) = match self.listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::warn!(%error, "accepting a tool connection failed");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                }
            };
            let engine = engine.clone();
            connections.spawn(async move {
                let service = service_fn(move |request| handle(engine.clone(), request));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    }
}

type Reply = Response<Full<Bytes>>;

fn status(code: StatusCode) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::new()));
    *reply.status_mut() = code;
    reply
}

fn json_reply(code: StatusCode, body: &Value) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::from(body.to_string())));
    *reply.status_mut() = code;
    reply
        .headers_mut()
        .insert(CONTENT_TYPE, "application/json".parse().expect("a header"));
    reply
}

/// The checks in the order the page lists them, then the message.
async fn handle(engine: Engine, request: Request<Incoming>) -> Result<Reply, Infallible> {
    let (parts, body) = request.into_parts();
    let Some(thread) = thread_of(&engine, &parts.headers) else {
        let mut reply = status(StatusCode::UNAUTHORIZED);
        reply
            .headers_mut()
            .insert(WWW_AUTHENTICATE, "Bearer".parse().expect("a header"));
        return Ok(reply);
    };
    if parts.uri.path() != PATH {
        return Ok(status(StatusCode::NOT_FOUND));
    }
    if parts.method != Method::POST {
        let mut reply = status(StatusCode::METHOD_NOT_ALLOWED);
        reply
            .headers_mut()
            .insert(ALLOW, "POST".parse().expect("a header"));
        return Ok(reply);
    }
    let announced = parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if announced.is_some_and(|n| n > MAX_BODY) {
        return Ok(status(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let bytes = match Limited::new(body, MAX_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(e) if e.is::<http_body_util::LengthLimitError>() => {
            return Ok(status(StatusCode::PAYLOAD_TOO_LARGE));
        }
        Err(_) => return Ok(status(StatusCode::BAD_REQUEST)),
    };
    Ok(answer(&engine, thread, &bytes).await)
}

/// The thread the bearer token belongs to, while its session is open.
fn thread_of(engine: &Engine, headers: &hyper::HeaderMap) -> Option<ThreadId> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    engine.tool_thread(token.trim())
}

/// JSON-RPC error codes.
mod code {
    pub(super) const PARSE: i64 = -32700;
    pub(super) const INVALID_REQUEST: i64 = -32600;
    pub(super) const NO_METHOD: i64 = -32601;
    pub(super) const INVALID_PARAMS: i64 = -32602;
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn rpc_result(id: &Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// The answer to one message from the thread.
async fn answer(engine: &Engine, thread: ThreadId, body: &[u8]) -> Reply {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        let error = rpc_error(&Value::Null, code::PARSE, "The body is not JSON.");
        return json_reply(StatusCode::BAD_REQUEST, &error);
    };
    let Value::Object(message) = message else {
        let error = rpc_error(
            &Value::Null,
            code::INVALID_REQUEST,
            "The body must be one JSON-RPC message, not a batch or a value.",
        );
        return json_reply(StatusCode::BAD_REQUEST, &error);
    };
    if message.get("jsonrpc") != Some(&json!("2.0")) {
        let error = rpc_error(
            &Value::Null,
            code::INVALID_REQUEST,
            "`jsonrpc` must be \"2.0\".",
        );
        return json_reply(StatusCode::BAD_REQUEST, &error);
    }
    // A response, or a message with no id, is a notification: nothing runs.
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id");
    let (Some(method), Some(id)) = (method, id) else {
        let answered = message.contains_key("result") || message.contains_key("error");
        return if method.is_some() || answered {
            status(StatusCode::ACCEPTED)
        } else {
            let error = rpc_error(
                &Value::Null,
                code::INVALID_REQUEST,
                "The message has no `method`.",
            );
            json_reply(StatusCode::BAD_REQUEST, &error)
        };
    };
    if !(id.is_string() || id.is_number()) {
        let error = rpc_error(
            &Value::Null,
            code::INVALID_REQUEST,
            "`id` must be a string or a number.",
        );
        return json_reply(StatusCode::BAD_REQUEST, &error);
    }
    let params = message.get("params");
    let reply = match method {
        "initialize" => rpc_result(
            id,
            &json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "botd", "version": env!("CARGO_PKG_VERSION")},
            }),
        ),
        "ping" => rpc_result(id, &json!({})),
        "tools/list" => list(engine, thread, id).await,
        "tools/call" => call(engine, thread, id, params).await,
        other if other.starts_with("notifications/") => return status(StatusCode::ACCEPTED),
        other => rpc_error(
            id,
            code::NO_METHOD,
            &format!("The endpoint has no method `{other}`."),
        ),
    };
    json_reply(StatusCode::OK, &reply)
}

/// `tools/list`: the tools this thread may call. A thread that is no longer
/// one of its bot's has none.
async fn list(engine: &Engine, thread: ThreadId, id: &Value) -> Value {
    let tools: Vec<Value> = match engine.tool_audience(thread).await {
        Ok(audience) => audience.tools().map(listing).collect(),
        Err(_) => Vec::new(),
    };
    rpc_result(id, &json!({"tools": tools}))
}

/// What `tools/list` says of a tool.
fn listing(tool: AgentTool) -> Value {
    json!({
        "name": tool.name(),
        "description": tool.description(),
        "inputSchema": tool.input_schema(),
    })
}

/// `tools/call`. A tool that refuses answers with a result that says so, so
/// the agent reads why; only a call that names no tool is a JSON-RPC error.
async fn call(engine: &Engine, thread: ThreadId, id: &Value, params: Option<&Value>) -> Value {
    let name = params.and_then(|p| p.get("name")).and_then(Value::as_str);
    let Some(name) = name else {
        return rpc_error(id, code::INVALID_PARAMS, "`params.name` must name a tool.");
    };
    let Some(tool) = AgentTool::named(name) else {
        return rpc_error(
            id,
            code::INVALID_PARAMS,
            &format!("The endpoint has no tool `{name}`."),
        );
    };
    let arguments = params.and_then(|p| p.get("arguments")).cloned();
    let result = match engine.call_tool(thread, tool, arguments).await {
        Ok(done) => json!({
            "content": [{"type": "text", "text": done.to_string()}],
            "isError": false,
        }),
        Err(refusal) => json!({
            "content": [{"type": "text", "text": refusal.to_string()}],
            "isError": true,
        }),
    };
    rpc_result(id, &result)
}
