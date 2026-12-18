//! The fields `priming/answer.schema.json` requires, checked by hand.

use std::collections::HashMap;

use serde_json::Value;

use super::{LAYERS, Problems};

const WHY: [&str; 11] = [
    "trait",
    "adaptation",
    "narrative",
    "skill",
    "pinned",
    "matches_event",
    "about_these_people",
    "open_promise",
    "associated",
    "skill_instructions",
    "recent",
];

pub(super) fn answer(answer: &Value, problems: &mut Problems) {
    for field in [
        "standing",
        "cued",
        "recent",
        "left_out",
        "token_estimate",
        "decision_id",
        "context_hash",
        "policy_version",
    ] {
        if answer.get(field).is_none() {
            problems.push(format!("`{field}` is missing"));
        }
    }
    if answer["token_estimate"] != "characters / 4, rounded up" {
        problems.push("`token_estimate` is not \"characters / 4, rounded up\"");
    }
    for field in ["decision_id", "policy_version"] {
        if !answer[field].is_string() {
            problems.push(format!("`{field}` is not a string"));
        }
    }
    hex64(&answer["context_hash"], "context_hash", problems);
    for layer in LAYERS {
        if !answer["left_out"][layer].is_u64() {
            problems.push(format!("`left_out.{layer}` is not a count"));
        }
    }
    let standing = &answer["standing"];
    hex64(&standing["hash"], "standing.hash", problems);
    let mut refs = HashMap::new();
    match standing["unchanged"].as_bool() {
        Some(true) => {}
        Some(false) => layer(standing, "standing", &mut refs, problems),
        None => problems.push("`standing.unchanged` is not true or false"),
    }
    for name in ["cued", "recent"] {
        layer(&answer[name], name, &mut refs, problems);
    }
}

fn layer(layer: &Value, name: &str, refs: &mut HashMap<String, String>, problems: &mut Problems) {
    if !layer["text"].is_string() {
        problems.push(format!("`{name}.text` is not a string"));
    }
    let Some(items) = layer["items"].as_array() else {
        problems.push(format!("`{name}.items` is not a list"));
        return;
    };
    for (n, item) in items.iter().enumerate() {
        self::item(item, &format!("{name}.items[{n}]"), refs, problems);
    }
}

fn item(item: &Value, at: &str, refs: &mut HashMap<String, String>, problems: &mut Problems) {
    for field in ["id", "ref", "kind", "content", "why"] {
        if !item[field].is_string() {
            problems.push(format!("`{at}.{field}` is not a string"));
        }
    }
    let id = item["id"].as_str().unwrap_or_default();
    let reference = item["ref"].as_str().unwrap_or_default();
    if uuid::Uuid::parse_str(id).is_err() {
        problems.push(format!("`{at}.id` is not a UUID"));
    }
    let hex = id.replace('-', "").to_ascii_lowercase();
    let well_formed = (8..=32).contains(&reference.len())
        && reference
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !well_formed || !hex.starts_with(reference) {
        problems.push(format!(
            "`{at}.ref` {reference:?} is not the start of its id's hex digits"
        ));
    }
    match refs.insert(reference.to_owned(), hex.clone()) {
        Some(other) if other != hex => {
            problems.push(format!(
                "`{at}.ref` {reference:?} is shared by two memories"
            ));
        }
        _ => {}
    }
    if !item["why"].as_str().is_some_and(|w| WHY.contains(&w)) {
        problems.push(format!(
            "`{at}.why` is {}, which Priming does not name",
            item["why"]
        ));
    }
    let source = &item["source"];
    for field in ["source_type", "source_trust"] {
        if !source[field].is_string() {
            problems.push(format!("`{at}.source.{field}` is not a string"));
        }
    }
    if !source["recorded_at"].as_str().is_some_and(utc) {
        problems.push(format!("`{at}.source.recorded_at` is not a UTC time"));
    }
    if !matches!(source["written_by"].as_str(), Some("person" | "agent")) {
        problems.push(format!("`{at}.source.written_by` is not person or agent"));
    }
    match item.get("valid_to") {
        None => problems.push(format!("`{at}.valid_to` is missing")),
        Some(Value::Null) => {}
        Some(time) if time.as_str().is_some_and(utc) => {}
        Some(_) => problems.push(format!("`{at}.valid_to` is not a UTC time or null")),
    }
    if !item["overdue"].is_boolean() {
        problems.push(format!("`{at}.overdue` is not true or false"));
    }
    if !item["tokens"].is_u64() {
        problems.push(format!("`{at}.tokens` is not a count"));
    }
}

fn hex64(value: &Value, at: &str, problems: &mut Problems) {
    let ok = value.as_str().is_some_and(|s| {
        s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    if !ok {
        problems.push(format!("`{at}` is not 64 lower-case hex digits"));
    }
}

/// An ISO 8601 time in UTC, as the schema's pattern has it: a date, a
/// `T`, a time, and `Z`.
fn utc(time: &str) -> bool {
    let b = time.as_bytes();
    b.len() >= 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && time.ends_with('Z')
}
