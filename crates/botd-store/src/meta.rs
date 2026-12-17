//! The `meta` table: versions of the format and the log's identity.

use botd_domain::{EVENT_SCHEMA_VERSION, LogId};
use postgres::GenericClient;

use crate::codec::params;
use crate::error::{FormatPart, OpenError, StoreError};
use crate::schema::{
    META_EVENT_SCHEMA_VERSION, META_LOG_ID, META_READ_MODEL_VERSION, META_SCHEMA_VERSION,
    READ_MODEL_VERSION, SCHEMA_VERSION,
};

/// The version of the durable tables, 0 for a database with none.
pub(crate) fn schema_version(db: &mut impl GenericClient) -> Result<u32, StoreError> {
    let has_meta: bool = db
        .query_one("SELECT to_regclass('public.meta') IS NOT NULL", &[])?
        .try_get(0)?;
    if !has_meta {
        return Ok(0);
    }
    let Some(version) = meta(db, META_SCHEMA_VERSION)? else {
        return Err(StoreError::corrupt("the meta table has no schema version"));
    };
    version
        .parse()
        .map_err(|e| StoreError::corrupt(format!("schema version `{version}`: {e}")))
}

pub(crate) fn meta(db: &mut impl GenericClient, key: &str) -> Result<Option<String>, StoreError> {
    let row = db.query_opt("SELECT value FROM meta WHERE key = $1", params![key])?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

pub(crate) fn meta_version(db: &mut impl GenericClient, key: &str) -> Result<u32, StoreError> {
    meta(db, key)?.map_or(Ok(0), |v| {
        v.parse()
            .map_err(|e| StoreError::corrupt(format!("{key} `{v}`: {e}")))
    })
}

pub(crate) fn set_meta(
    db: &mut impl GenericClient,
    key: &str,
    value: &str,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO meta (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        params![key, value],
    )?;
    Ok(())
}

/// The log id the database holds.
pub(crate) fn read_log_id(db: &mut impl GenericClient) -> Result<LogId, StoreError> {
    meta(db, META_LOG_ID)?
        .ok_or_else(|| StoreError::corrupt("no log id"))?
        .parse::<LogId>()
        .map_err(|e| StoreError::corrupt(format!("log id: {e}")))
}

/// Whether the database holds the log `expected`. A database with no `meta`
/// table at all, such as one made again empty, does not.
pub(crate) fn log_is(db: &mut impl GenericClient, expected: LogId) -> Result<bool, StoreError> {
    match meta(db, META_LOG_ID) {
        Ok(found) => Ok(found.as_deref() == Some(expected.to_string().as_str())),
        Err(e) if e.is_undefined_table() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Refuses a database any of whose versions is newer than this build's.
pub(crate) fn check_not_newer(db: &mut impl GenericClient) -> Result<(), OpenError> {
    let newer = |part, found: u32, supported: u32| {
        if found > supported {
            Err(OpenError::NewerDatabase {
                part,
                found,
                supported,
            })
        } else {
            Ok(())
        }
    };
    let schema = schema_version(db)?;
    newer(FormatPart::Schema, schema, SCHEMA_VERSION)?;
    if schema == 0 {
        return Ok(());
    }
    newer(
        FormatPart::ReadModels,
        meta_version(db, META_READ_MODEL_VERSION)?,
        READ_MODEL_VERSION,
    )?;
    newer(
        FormatPart::Events,
        meta_version(db, META_EVENT_SCHEMA_VERSION)?,
        EVENT_SCHEMA_VERSION,
    )
}
