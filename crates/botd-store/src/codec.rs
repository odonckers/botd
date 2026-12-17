//! How values become column values and back.

use std::borrow::Cow;
use std::str::FromStr;

use botd_domain::{ItemContent, ProviderContent, UserMessage};
use postgres::Row;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::StoreError;

/// An item's content as the `rm_items.content` column holds it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "source", content = "content", rename_all = "snake_case")]
pub(crate) enum StoredContent {
    User(UserMessage),
    Provider(ProviderContent),
}

impl From<StoredContent> for ItemContent {
    fn from(c: StoredContent) -> Self {
        match c {
            StoredContent::User(m) => Self::UserMessage(m),
            StoredContent::Provider(p) => Self::Provider(p),
        }
    }
}

/// Text for a read model's `text` column. PostgreSQL cannot keep a NUL there,
/// so each one becomes U+FFFD, the character for text that cannot be shown.
/// New events with a NUL in such a field are refused at commit; an event
/// that botd's SQLite store wrote before then may hold one, and the log keeps
/// it exactly. A commit and a rebuild both write rows through this, so they
/// agree.
pub(crate) fn nul_free(text: &str) -> Cow<'_, str> {
    if text.contains('\0') {
        Cow::Owned(text.replace('\0', "\u{FFFD}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// A list of query parameters, as the client takes them.
macro_rules! params {
    ($($value:expr),* $(,)?) => {
        &[$(&$value as &(dyn postgres::types::ToSql + Sync)),*]
    };
}
pub(crate) use params;

pub(crate) fn json<T: Serialize + ?Sized>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|e| StoreError::other(e.to_string()))
}

/// The name a unit enum variant serializes to, such as `waiting_on_user`.
pub(crate) fn tag<T: Serialize>(value: &T) -> Result<String, StoreError> {
    match serde_json::to_value(value).map_err(|e| StoreError::other(e.to_string()))? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(StoreError::other(format!("{other} is not a unit variant"))),
    }
}

/// A count or position as a `bigint`.
pub(crate) fn int<T: TryInto<i64>>(value: T) -> Result<i64, StoreError>
where
    T::Error: std::fmt::Display,
{
    value
        .try_into()
        .map_err(|e| StoreError::other(format!("a number does not fit a bigint: {e}")))
}

/// A small count as an `integer`.
pub(crate) fn int4<T: TryInto<i32>>(value: T) -> Result<i32, StoreError>
where
    T::Error: std::fmt::Display,
{
    value
        .try_into()
        .map_err(|e| StoreError::other(format!("a number does not fit an integer: {e}")))
}

/// Reads a `bigint` column that holds a `u64`: every value this crate stores
/// is non-negative.
pub(crate) fn u64_at(row: &Row, idx: usize) -> Result<u64, StoreError> {
    let n: i64 = row.try_get(idx)?;
    u64::try_from(n).map_err(|_| StoreError::corrupt(format!("column {idx} is negative: {n}")))
}

/// Reads a nullable `bigint` column that holds a `u64`.
pub(crate) fn opt_u64_at(row: &Row, idx: usize) -> Result<Option<u64>, StoreError> {
    let n: Option<i64> = row.try_get(idx)?;
    n.map(|n| {
        u64::try_from(n).map_err(|_| StoreError::corrupt(format!("column {idx} is negative: {n}")))
    })
    .transpose()
}

/// Reads an `integer` column that holds a `u32`.
pub(crate) fn u32_at(row: &Row, idx: usize) -> Result<u32, StoreError> {
    let n: i32 = row.try_get(idx)?;
    u32::try_from(n).map_err(|_| StoreError::corrupt(format!("column {idx} is negative: {n}")))
}

/// Reads column `idx` as text and parses it.
pub(crate) fn parse<T>(row: &Row, idx: usize) -> Result<T, StoreError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    let text: String = row.try_get(idx)?;
    text.parse()
        .map_err(|e| StoreError::corrupt(format!("column {idx} `{text}`: {e}")))
}

/// Reads column `idx` as JSON text.
pub(crate) fn from_json<T: DeserializeOwned>(row: &Row, idx: usize) -> Result<T, StoreError> {
    let text: String = row.try_get(idx)?;
    Ok(serde_json::from_str(&text)?)
}

/// Reads nullable column `idx` as JSON text.
pub(crate) fn from_opt_json<T: DeserializeOwned>(
    row: &Row,
    idx: usize,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.try_get(idx)?;
    Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
}

/// Reads column `idx` as a unit variant's name.
pub(crate) fn untag<T: DeserializeOwned>(row: &Row, idx: usize) -> Result<T, StoreError> {
    let text: String = row.try_get(idx)?;
    Ok(serde_json::from_value(serde_json::Value::String(text))?)
}
