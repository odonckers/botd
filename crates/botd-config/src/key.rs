//! A key named by a person or an agent, found in the schema.
//!
//! A key is written in TOML's own syntax, so `threads."permission_mode"`,
//! `threads.permission_mode` and `threads . permission_mode` are one key.
//! Everything that decides what a key may do reads it here, once, as the
//! schema's definition, and never compares the text a caller typed.

use crate::error::{Diagnostic, Error, Origin};
use crate::load::{FileKind, KeyPath, dotted, parse_key, resolve};
use crate::policy::AgentPolicy;
use crate::schema::KeyDef;

/// A key of a kind of file, resolved against its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedKey {
    kind: FileKind,
    path: String,
    segments: KeyPath,
    def: &'static KeyDef,
}

impl ResolvedKey {
    /// The key `text`, a dotted key as TOML writes it, in a file of `kind`.
    pub fn new(kind: FileKind, text: &str) -> Result<Self, Error> {
        let segments = parse_key(text).map_err(|d| Error::Invalid(vec![d]))?;
        let def = resolve(kind.schema(), &segments).map_err(|problem| {
            Error::Invalid(vec![Diagnostic {
                origin: Origin::Argument,
                key: Some(text.to_owned()),
                problem,
            }])
        })?;
        Ok(Self {
            kind,
            path: dotted(&segments),
            segments,
            def,
        })
    }

    /// The key's normal dotted path: one text for one key, which is what is
    /// logged and shown.
    pub fn path(&self) -> &str {
        &self.path
    }

    pub(crate) const fn segments(&self) -> &KeyPath {
        &self.segments
    }

    /// The kind of file the key was resolved in.
    pub const fn kind(&self) -> FileKind {
        self.kind
    }

    /// The definition of the key in the schema.
    pub const fn def(&self) -> &'static KeyDef {
        self.def
    }

    /// What an agent may do with the key.
    pub const fn agent(&self) -> AgentPolicy {
        self.def.agent
    }

    /// Whether the key's values are secret, so no diff, log or answer may
    /// show them, whether they are written or removed.
    pub fn secret(&self) -> bool {
        self.def.kind.holds_secrets()
    }
}
