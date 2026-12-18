//! The bodies the memory protocol's calls take. Each field that can be
//! wrong is a type whose every fault is one sentence for a person, as the
//! protocol's errors are.

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::ApiError;
use crate::memory::{Kind, SourceType};
use crate::times;

/// A body as `T`. A fault in a field answers with that field's sentence;
/// any other, such as a missing field, with serde's words in one.
pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::bad_request("The body is not JSON."))?;
    if !value.is_object() {
        return Err(ApiError::bad_request("The body must be a JSON object."));
    }
    serde_json::from_value(value).map_err(|e| {
        let message = e.to_string();
        ApiError::bad_request(if message.ends_with('.') {
            message
        } else {
            format!("The body does not fit this call: {message}.")
        })
    })
}

/// A field read as `$raw`, kept when `$check` passes, and refused with
/// `$wrong` otherwise.
macro_rules! field {
    ($(#[$doc:meta])* $name:ident($inner:ty), $raw:ty, $wrong:literal, $check:expr) => {
        $(#[$doc])*
        #[derive(Debug)]
        pub struct $name(pub $inner);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let check: fn($raw) -> Option<$inner> = $check;
                <$raw>::deserialize(deserializer)
                    .ok()
                    .and_then(check)
                    .map(Self)
                    .ok_or_else(|| D::Error::custom($wrong))
            }
        }
    };
}

const MAX_TEXT: usize = 20_000;

fn text(s: String) -> Option<String> {
    (1..=MAX_TEXT).contains(&s.chars().count()).then_some(s)
}

field!(
    Content(String),
    String,
    "`content` must be a string of 1 to 20000 characters.",
    text
);
field!(
    EventText(String),
    String,
    "`event.text` must be a string of 1 to 20000 characters.",
    text
);
field!(
    Subjects(Vec<Uuid>),
    Vec<Uuid>,
    "`subject_ids` must be a list of up to 50 UUIDs.",
    |ids| (ids.len() <= 50).then_some(ids)
);
field!(Channel(Uuid), Uuid, "`channel_id` must be a UUID.", Some);
field!(
    ValidTo(OffsetDateTime),
    String,
    "`valid_to` must be an ISO 8601 time with an offset, or null.",
    |s| times::parse(&s)
);
field!(
    KindWord(Kind),
    Kind,
    "`kind` must be episode, fact, intent or trait.",
    Some
);
field!(
    SourceWord(SourceType),
    SourceType,
    "`source_type` is not a source this server knows.",
    Some
);
field!(
    Payload(Map<String, Value>),
    Map<String, Value>,
    "`payload` must be an object with no null in it and no integer outside the signed 64-bit range.",
    |map| map.values().all(toml_holds).then_some(map)
);
field!(
    /// One layer's budget, in tokens.
    LayerBudget(usize),
    u16,
    "Each layer of `budget` must be a whole number from 0 to 20000.",
    |n| (n <= 20_000).then_some(usize::from(n))
);
field!(
    StandingHash(String),
    String,
    "`standing_hash` must be a string of at most 100 characters.",
    |s| (s.chars().count() <= 100).then_some(s)
);
field!(
    EventKind(()),
    String,
    "`event.kind` must be message, routine or event.",
    |s| matches!(s.as_str(), "message" | "routine" | "event").then_some(())
);
field!(
    Files(Vec<File>),
    Vec<File>,
    "`files` must be a list of files, each with a string `path` and `content`.",
    Some
);

/// Whether TOML can hold this JSON exactly, as a memory's `payload` must:
/// no `null` anywhere, and no integer outside the signed 64-bit range.
pub fn toml_holds(json: &Value) -> bool {
    match json {
        Value::Null => false,
        Value::Bool(_) | Value::String(_) => true,
        Value::Number(n) => n.is_i64() || n.is_f64(),
        Value::Array(items) => items.iter().all(toml_holds),
        Value::Object(map) => map.values().all(toml_holds),
    }
}

/// `POST /v1/prime`: Priming's request.
#[derive(Debug, Deserialize)]
pub struct PrimeBody {
    pub channel_id: Option<Channel>,
    pub event: Event,
    pub budget: Option<Budget>,
    pub standing_hash: Option<StandingHash>,
}

#[derive(Debug, Deserialize)]
pub struct Event {
    pub text: EventText,
    /// Checked, and otherwise unused.
    #[serde(rename = "kind")]
    _kind: Option<EventKind>,
    pub subject_ids: Option<Subjects>,
}

/// Each layer's budget. A layer left out takes Priming's default.
#[derive(Debug, Default, Deserialize)]
pub struct Budget {
    pub standing: Option<LayerBudget>,
    pub cued: Option<LayerBudget>,
    pub recent: Option<LayerBudget>,
}

/// `POST /v1/memories`: Priming's `remember`.
#[derive(Debug, Deserialize)]
pub struct RememberBody {
    pub content: Content,
    pub kind: KindWord,
    pub channel_id: Option<Channel>,
    pub subject_ids: Option<Subjects>,
    pub valid_to: Option<ValidTo>,
    pub source_type: Option<SourceWord>,
    pub payload: Option<Payload>,
}

/// `PATCH /v1/memories/{id}`: only the fields to change. `valid_to` may be
/// `null`, to clear it; the others may not.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditBody {
    #[serde(default, deserialize_with = "some")]
    pub content: Option<Content>,
    #[serde(default, deserialize_with = "some")]
    pub kind: Option<KindWord>,
    #[serde(default, deserialize_with = "some")]
    pub subject_ids: Option<Subjects>,
    /// `Some(None)` when the body sets it to `null`, to clear it.
    #[serde(default, deserialize_with = "present")]
    pub valid_to: Option<Option<ValidTo>>,
}

/// `POST /v1/import`.
#[derive(Debug, Deserialize)]
pub struct ImportBody {
    pub files: Files,
}

/// One file of an import, as an export writes it.
#[derive(Debug, Deserialize)]
pub struct File {
    pub path: String,
    pub content: String,
}

/// A field that, when present, must hold a value, never `null`.
fn some<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A field that is present, even as `null`.
#[expect(
    clippy::option_option,
    reason = "PATCH tells a field left out from one set to null"
)]
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
