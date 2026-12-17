//! The JSON Schema of every frame, generated from the types.
//!
//! The published copies live in this crate's `schema/` folder. A test fails
//! when they differ from what [`files`] generates; run it with
//! `BOTD_PROTOCOL_BLESS=1` to rewrite them after a deliberate change.

use schemars::Schema;

use crate::frames::{ClientFrame, ServerFrame};

/// The schema of every frame a client sends.
pub fn client() -> Schema {
    schemars::schema_for!(ClientFrame)
}

/// The schema of every frame a server sends.
pub fn server() -> Schema {
    schemars::schema_for!(ServerFrame)
}

/// The published schema files: their names under `schema/` and contents.
///
/// # Panics
///
/// Never: a generated schema is plain JSON.
pub fn files() -> Vec<(&'static str, String)> {
    let pretty = |schema: Schema| {
        let mut text = serde_json::to_string_pretty(&schema).expect("a schema serializes");
        text.push('\n');
        text
    };
    vec![
        ("client-frame.json", pretty(client())),
        ("server-frame.json", pretty(server())),
    ]
}
