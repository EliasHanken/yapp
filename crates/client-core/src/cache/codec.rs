//! Conversions between domain types and SQLite values.

use rusqlite::Row;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{Role, Standing};
use yapp_protocol::roles::StandingDto;

use crate::error::{ClientError, Result};

pub(crate) fn blob(u: Uuid) -> Vec<u8> {
    u.as_bytes().to_vec()
}

pub(crate) fn uuid_at(row: &Row<'_>, idx: usize) -> rusqlite::Result<Uuid> {
    let bytes: Vec<u8> = row.get(idx)?;
    Uuid::from_slice(&bytes).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Blob, Box::new(e))
    })
}

pub(crate) fn opt_uuid_at(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<Uuid>> {
    let bytes: Option<Vec<u8>> = row.get(idx)?;
    bytes
        .map(|b| {
            Uuid::from_slice(&b).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    idx,
                    rusqlite::types::Type::Blob,
                    Box::new(e),
                )
            })
        })
        .transpose()
}

pub(crate) fn unix_ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/// Your standing in a workspace, from its row: your built-in role, and what the server
/// said of all your roles, if it did ([`standing_text`]).
pub(crate) fn standing(role: &str, said: Option<String>) -> Standing {
    let role = Role::parse(role).unwrap_or(Role::Member);
    let said: Option<StandingDto> = said.and_then(|s| serde_json::from_str(&s).ok());
    yapp_protocol::roles::standing(role, said.as_ref())
}

pub(crate) fn standing_text(said: Option<&StandingDto>) -> Result<Option<String>> {
    said.map(serde_json::to_string)
        .transpose()
        .map_err(|e| ClientError::Corrupt(e.to_string()))
}
