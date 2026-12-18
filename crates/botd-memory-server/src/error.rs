//! The memory protocol's errors.

use std::io;

use hyper::StatusCode;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    BadRequest,
    Forbidden,
    NotFound,
    Conflict,
    /// The server knows the route but does not offer the call.
    Unsupported,
    /// Not the protocol's: the server failed, as when a disk write fails.
    Internal,
}

impl Code {
    pub fn status(self) -> StatusCode {
        match self {
            Self::BadRequest => StatusCode::BAD_REQUEST,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::Unsupported => StatusCode::NOT_IMPLEMENTED,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// An error answer: a code and one sentence for a person. It serializes
/// as the body's `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiError {
    pub code: Code,
    pub message: String,
}

impl ApiError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(Code::BadRequest, message)
    }

    /// A curation call the server does not offer.
    pub fn unsupported(call: crate::Call) -> Self {
        Self::new(
            Code::Unsupported,
            format!("This server does not offer `{}`.", call.name()),
        )
    }

    pub fn not_found() -> Self {
        Self::new(Code::NotFound, "No memory has that id in this mind.")
    }
}

/// A failure of the server's own, such as a disk write. [`serve`] logs it
/// on stderr under the server's name.
///
/// [`serve`]: crate::serve
impl From<io::Error> for ApiError {
    fn from(e: io::Error) -> Self {
        Self::new(Code::Internal, format!("The server failed: {e}."))
    }
}
