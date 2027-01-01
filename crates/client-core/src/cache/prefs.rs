//! This device's preferences for the account (M1.5): small values the app keeps between
//! runs, such as recently used emoji. Never synced, never secret. Those of the whole app are
//! in its own file ([`crate::app_settings`]), and here as well, for an older YAPP.

use rusqlite::{OptionalExtension, params};

use super::Cache;
use crate::app_settings::{AppSettings, Change, is_for_the_app, may_hold};
use crate::error::Result;

impl Cache {
    /// The same, with the settings of the whole app in `app_settings`.
    pub(crate) fn with_app_settings(self, app_settings: AppSettings) -> Cache {
        Cache {
            app_settings: Some(app_settings),
            ..self
        }
    }

    /// The preference `key`, if set.
    pub fn pref(&self, key: &str) -> Result<Option<String>> {
        let account = self.account_pref(key)?;
        let Some(app) = self.app_settings.as_ref().filter(|_| is_for_the_app(key)) else {
            return Ok(account);
        };
        if (account.as_deref()).is_some_and(|value| !may_hold(key, value)) {
            return Ok(account);
        }
        Ok(app.get(key).unwrap_or(account))
    }

    /// What the account's own data has for `key`, also for a setting of the whole app.
    pub(crate) fn account_pref(&self, key: &str) -> Result<Option<String>> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .query_row("SELECT value FROM prefs WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?)
        })
    }

    /// What setting `key` changes for the whole app, if it does.
    fn app_change(&self, key: &str) -> Option<Change> {
        let app = self.app_settings.as_ref()?;
        is_for_the_app(key).then(|| app.change())
    }

    /// Set the preference `key` to `value`.
    pub async fn set_pref(&self, key: &str, value: &str) -> Result<()> {
        let change = self.app_change(key);
        let (key, value) = (key.to_owned(), value.to_owned());
        self.inner
            .writer
            .run(move |conn| write_pref(conn, change, key, value))
            .await
    }

    /// Set the preference `key` to `value` without waiting for it to be written: for a
    /// setter that can't wait. Writes stay in order, so a later [`Cache::set_pref`] of
    /// the same key wins; a read straight after may still see the old value.
    pub(crate) fn queue_pref(&self, key: &str, value: &str) -> Result<()> {
        let change = self.app_change(key);
        let (key, value) = (key.to_owned(), value.to_owned());
        self.inner
            .writer
            .queue(move |conn| write_pref(conn, change, key, value))
    }

    /// Forget the preference `key`, as [`Cache::queue_pref`] sets one.
    pub(crate) fn queue_no_pref(&self, key: &str) -> Result<()> {
        let change = self.app_change(key);
        let key = key.to_owned();
        self.inner.writer.queue(move |conn| {
            conn.execute("DELETE FROM prefs WHERE key = ?1", [&key])?;
            if let Some(change) = change {
                change.made(key, None);
            }
            Ok(())
        })
    }
}

/// Writes it to the account's data, and to the app's file if `change` says so. From 0.0.18 on,
/// a setting of the whole app only goes to the file: then what the account has of it goes here,
/// or its own picture behind the camera ([`may_hold`]) would stay chosen.
fn write_pref(
    conn: &mut rusqlite::Connection,
    change: Option<Change>,
    key: String,
    value: String,
) -> Result<()> {
    conn.execute(
        "INSERT INTO prefs (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    if let Some(change) = change {
        change.made(key, Some(value));
    }
    Ok(())
}
