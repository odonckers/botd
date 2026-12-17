//! The published schema matches the types, and the codec's list of frame
//! types matches the schema.

use std::path::Path;

use botd_protocol::codec::Frame;
use botd_protocol::{ClientFrame, ServerFrame, schema};

#[test]
fn the_published_schema_matches_the_types() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema");
    let bless = std::env::var_os("BOTD_PROTOCOL_BLESS").is_some();
    for (name, generated) in schema::files() {
        let path = dir.join(name);
        if bless {
            std::fs::write(&path, &generated).unwrap();
            continue;
        }
        let published = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            published == generated,
            "{} differs from the types; if the change is deliberate, rerun with BOTD_PROTOCOL_BLESS=1",
            path.display()
        );
    }
}

/// The `type` constants of a direction's schema, from its `oneOf`.
fn tags(schema: &schemars::Schema) -> Vec<String> {
    let mut tags: Vec<String> = schema
        .get("oneOf")
        .and_then(|v| v.as_array())
        .expect("a oneOf of frames")
        .iter()
        .map(|variant| {
            let ty = variant
                .pointer("/properties/type")
                .expect("a type property");
            ty.get("const")
                .or_else(|| ty.pointer("/enum/0"))
                .and_then(|v| v.as_str())
                .expect("a type constant")
                .to_owned()
        })
        .collect();
    tags.sort();
    tags
}

fn sorted(types: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = types.iter().map(|s| (*s).to_owned()).collect();
    v.sort();
    v
}

#[test]
fn the_codec_knows_every_request_method() {
    let client = serde_json::to_value(schema::client()).unwrap();
    let body = client
        .pointer("/$defs/RequestBody/oneOf")
        .and_then(|v| v.as_array())
        .expect("a oneOf of request bodies");
    let mut methods: Vec<String> = body
        .iter()
        .map(|variant| {
            let m = variant.pointer("/properties/method").expect("a method");
            m.get("const")
                .or_else(|| m.pointer("/enum/0"))
                .and_then(|v| v.as_str())
                .expect("a method constant")
                .to_owned()
        })
        .collect();
    methods.sort();
    assert_eq!(methods, sorted(botd_protocol::codec::METHODS));
}

#[test]
fn the_codec_knows_every_frame_type() {
    assert_eq!(tags(&schema::client()), sorted(ClientFrame::TYPES));
    assert_eq!(tags(&schema::server()), sorted(ServerFrame::TYPES));
}
