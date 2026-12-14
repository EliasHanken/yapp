//! This device's preferences for the account (M1.5): small values the app keeps between
//! runs, such as recently used emoji. Never synced, never secret.

use rusqlite::{OptionalExtension, params};

use super::Cache;
use crate::error::Result;

impl Cache {
    /// The preference `key`, if set.
    pub fn pref(&self, key: &str) -> Result<Option<String>> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .query_row("SELECT value FROM prefs WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?)
        })
    }

    /// Set the preference `key` to `value`.
    pub async fn set_pref(&self, key: &str, value: &str) -> Result<()> {
        let (key, value) = (key.to_owned(), value.to_owned());
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "INSERT INTO prefs (key, value) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?;
                Ok(())
            })
            .await
    }
}
