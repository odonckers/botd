//! How values become column values and back.

use std::str::FromStr;

use botd_domain::{ItemContent, ProviderContent, UserMessage};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef};
use rusqlite::{Row, ToSql};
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

fn to_sql_error(e: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

pub(crate) fn json<T: Serialize + ?Sized>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(to_sql_error)
}

/// The name a unit enum variant serializes to, such as `waiting_on_user`.
pub(crate) fn tag<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    match serde_json::to_value(value).map_err(to_sql_error)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(rusqlite::Error::ToSqlConversionFailure(
            format!("{other} is not a unit variant").into(),
        )),
    }
}

/// A count or position as an SQLite integer.
pub(crate) fn int<T: TryInto<i64>>(value: T) -> rusqlite::Result<i64>
where
    T::Error: std::error::Error + Send + Sync + 'static,
{
    value.try_into().map_err(to_sql_error)
}

/// A `u64` column value: SQLite integers are signed, and every value this
/// crate stores is non-negative.
pub(crate) struct U64(pub u64);

impl ToSql for U64 {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(int(self.0)?))
    }
}

impl FromSql for U64 {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let n = i64::column_result(value)?;
        u64::try_from(n)
            .map(U64)
            .map_err(|_| FromSqlError::OutOfRange(n))
    }
}

/// Reads column `idx` as text and parses it.
pub(crate) fn parse<T>(row: &Row<'_>, idx: usize) -> Result<T, StoreError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    let text: String = row.get(idx)?;
    text.parse()
        .map_err(|e| StoreError::corrupt(format!("column {idx} `{text}`: {e}")))
}

/// Reads column `idx` as JSON text.
pub(crate) fn from_json<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> Result<T, StoreError> {
    let text: String = row.get(idx)?;
    Ok(serde_json::from_str(&text)?)
}

/// Reads nullable column `idx` as JSON text.
pub(crate) fn from_opt_json<T: DeserializeOwned>(
    row: &Row<'_>,
    idx: usize,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(idx)?;
    Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
}

/// Reads column `idx` as a unit variant's name.
pub(crate) fn untag<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> Result<T, StoreError> {
    let text: String = row.get(idx)?;
    Ok(serde_json::from_value(serde_json::Value::String(text))?)
}
