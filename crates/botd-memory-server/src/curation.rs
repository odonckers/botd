//! What the curation calls take and answer, besides bodies and memories.

use serde::Serialize;

use crate::memory::{Kind, Memory};

/// The curation calls, which a server may leave out. `prime` and
/// `remember` are not here: every server offers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Call {
    List,
    Read,
    Edit,
    /// Pin and unpin.
    Pin,
    Forget,
    Export,
    Import,
}

impl Call {
    /// Every curation call, in the order capabilities list them.
    pub const ALL: [Self; 7] = [
        Self::List,
        Self::Read,
        Self::Edit,
        Self::Pin,
        Self::Forget,
        Self::Export,
        Self::Import,
    ];

    /// Its name in `GET /v1/capabilities`.
    pub fn name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Pin => "pin",
            Self::Forget => "forget",
            Self::Export => "export",
            Self::Import => "import",
        }
    }
}

/// The query of `GET /v1/memories`, checked.
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    /// Only these kinds; every kind when empty.
    pub kinds: Vec<Kind>,
    pub pinned_only: bool,
    /// Words to search for.
    pub q: Option<String>,
    /// From 1 to 500; 50 when the query names none.
    pub limit: usize,
    /// A `next` this server gave in an earlier page. A server answers a
    /// cursor it did not give with [`ApiError::bad_request`].
    ///
    /// [`ApiError::bad_request`]: crate::ApiError::bad_request
    pub cursor: Option<String>,
}

/// What `GET /v1/memories` answers.
#[derive(Debug, Serialize)]
pub struct Page {
    pub memories: Vec<Memory>,
    /// The cursor of the next page, if there is one.
    pub next: Option<String>,
}

/// What `GET /v1/export` answers.
#[derive(Debug, Serialize)]
pub struct Exported {
    pub files: Vec<ExportedFile>,
}

#[derive(Debug, Serialize)]
pub struct ExportedFile {
    pub path: String,
    pub content: String,
}

/// What `POST /v1/import` answers.
#[derive(Debug, Serialize)]
pub struct Imported {
    pub imported: usize,
    pub refused: Vec<Refused>,
}

/// A file an import left out, and why.
#[derive(Debug, Serialize)]
pub struct Refused {
    pub path: String,
    pub message: String,
}
