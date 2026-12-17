//! The memory protocol's errors.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    BadRequest,
    Forbidden,
    NotFound,
    Conflict,
    /// Not the protocol's: the server failed, as when a disk write fails.
    Internal,
}

impl Code {
    pub fn status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::Conflict => 409,
            Self::Internal => 500,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "bad_request",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::Internal => "internal",
        }
    }
}

/// An error answer: a code and one sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    pub fn not_found() -> Self {
        Self::new(Code::NotFound, "No memory has that id in this mind.")
    }
}

impl From<io::Error> for ApiError {
    fn from(e: io::Error) -> Self {
        eprintln!("botmemd: {e}");
        Self::new(Code::Internal, format!("botmemd failed: {e}."))
    }
}
