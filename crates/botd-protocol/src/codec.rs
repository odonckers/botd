//! Framing: a 4-byte big-endian length, then that many bytes of one JSON
//! object whose `type` field names the frame.

use std::fmt;
use std::io;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::MAX_FRAME;
use crate::frames::{CallId, ClientFrame, ErrorCode, ServerFrame};

/// A direction's frame type, with the `type` values this build knows.
pub trait Frame: Serialize + DeserializeOwned {
    /// Every `type` value of the direction. A test pins it to the schema.
    const TYPES: &'static [&'static str];
}

impl Frame for ClientFrame {
    const TYPES: &'static [&'static str] = &["hello", "request", "credit", "heartbeat"];
}

impl Frame for ServerFrame {
    const TYPES: &'static [&'static str] = &[
        "hello",
        "response",
        "error",
        "snapshot",
        "event",
        "delta",
        "resync",
        "notification",
        "heartbeat",
    ];
}

/// The `method` of every request this build knows. A test pins it to the
/// schema.
pub const METHODS: &[&str] = &[
    "subscribe",
    "subscribe_management",
    "unsubscribe",
    "read_bot_settings",
    "preview_bot_model",
    "save_bot_settings",
    "review_peer_worker",
    "confirm_peer_worker",
    "review_peer_restage",
    "restage_peer_task",
    "review_peer_send",
    "send_peer_task",
    "revoke_peer_link",
    "read_peer_decision",
    "review_peer_task",
    "decide_peer_task",
    "list_contacts",
    "resolve_contact",
    "describe_server",
    "inspect_turn",
    "thread_command",
    "project_command",
    "item_output",
    "curate_memory",
    "query_activity",
    "prune_activity",
    "configure",
    "agent_command",
    "bot_command",
    "submit_task",
    "read_task",
    "capture",
    "report_presence",
    "register_notifier",
    "unregister_notifier",
    "run_proposal",
    "release_proposal",
    "read_proposal_answer",
    "grant_proposal",
    "read_proposal",
    "revoke_proposal",
    "propose_task",
    "create_guest_code",
    "create_pairing_code",
    "list_devices",
    "revoke_device",
];

/// A frame read off the stream.
#[derive(Clone, PartialEq, Debug)]
pub enum Decoded<T> {
    Frame(T),
    /// A frame whose `type` this build does not know, from a newer peer.
    /// The receiver skips it.
    Unknown(String),
    /// A request with an id that this build cannot take: its method is
    /// unknown (`code` is [`ErrorCode::UnknownMethod`]) or its fields do not
    /// fit ([`ErrorCode::Malformed`]). The receiver answers it with an error
    /// under `id` and reads on.
    BadRequest {
        id: CallId,
        code: ErrorCode,
        message: String,
    },
}

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    /// A length over the limit, [`MAX_FRAME`] unless the reader set a lower
    /// one. The stream cannot be resynchronized.
    TooLarge(u32),
    /// Not a JSON object, no `type`, or a known type whose fields do not fit.
    Malformed(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::TooLarge(n) => write!(f, "a frame of {n} bytes is over the limit"),
            Self::Malformed(e) => write!(f, "malformed frame: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// One frame, length prefix included.
pub fn encode<T: Serialize>(frame: &T) -> Result<Vec<u8>, FrameError> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, frame).map_err(|e| FrameError::Malformed(e.to_string()))?;
    let len = u32::try_from(bytes.len() - 4)
        .ok()
        .filter(|n| *n <= MAX_FRAME)
        .ok_or(FrameError::TooLarge(u32::MAX))?;
    bytes[..4].copy_from_slice(&len.to_be_bytes());
    Ok(bytes)
}

/// Parses one frame's JSON.
pub fn decode<T: Frame>(json: &[u8]) -> Result<Decoded<T>, FrameError> {
    let value: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| FrameError::Malformed(e.to_string()))?;
    let kind = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| FrameError::Malformed("no `type` field".to_owned()))?
        .to_owned();
    if !T::TYPES.contains(&kind.as_str()) {
        return Ok(Decoded::Unknown(kind));
    }
    let request = (kind == "request")
        .then(|| {
            let id = value.get("id")?.as_u64()?;
            let method = value
                .pointer("/body/method")
                .and_then(serde_json::Value::as_str);
            Some((CallId(id), method.map(str::to_owned)))
        })
        .flatten();
    match serde_json::from_value(value) {
        Ok(frame) => Ok(Decoded::Frame(frame)),
        Err(e) => match request {
            Some((id, Some(method))) if !METHODS.contains(&method.as_str()) => {
                Ok(Decoded::BadRequest {
                    id,
                    code: ErrorCode::UnknownMethod,
                    message: format!("this server does not know the method `{method}`"),
                })
            }
            Some((id, _)) => Ok(Decoded::BadRequest {
                id,
                code: ErrorCode::Malformed,
                message: format!("malformed request: {e}"),
            }),
            None => Err(FrameError::Malformed(format!("`{kind}`: {e}"))),
        },
    }
}

/// Reads one frame. `None` when the stream ended cleanly between frames;
/// an end inside a frame, its length included, is an error.
pub async fn read<T: Frame>(
    reader: &mut (impl AsyncRead + Unpin),
) -> Result<Option<Decoded<T>>, FrameError> {
    read_limited(reader, MAX_FRAME).await
}

/// Reads one frame of at most `limit` bytes, as [`read`] does. A server
/// reads a hello that has not authenticated with a small limit, so a peer
/// it does not know cannot make it set aside [`MAX_FRAME`] bytes.
pub async fn read_limited<T: Frame>(
    reader: &mut (impl AsyncRead + Unpin),
    limit: u32,
) -> Result<Option<Decoded<T>>, FrameError> {
    let mut len = [0; 4];
    if reader.read(&mut len[..1]).await? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut len[1..]).await?;
    let len = u32::from_be_bytes(len);
    if len > limit.min(MAX_FRAME) {
        return Err(FrameError::TooLarge(len));
    }
    let mut json = vec![0; len as usize];
    reader.read_exact(&mut json).await?;
    decode(&json).map(Some)
}

/// Writes one frame and flushes it.
pub async fn write<T: Serialize>(
    writer: &mut (impl AsyncWrite + Unpin),
    frame: &T,
) -> Result<(), FrameError> {
    writer.write_all(&encode(frame)?).await?;
    writer.flush().await?;
    Ok(())
}
