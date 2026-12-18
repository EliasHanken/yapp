//! Which due reminders this device has told of (Remind me, beta slice 9), so each
//! coming-due is told once here, across restarts. Nothing else of a reminder is kept:
//! the list itself is the server's.

use std::collections::HashSet;

use rusqlite::params;
use yapp_domain::MessageId;

use super::Cache;
use super::codec::{blob, uuid_at};
use crate::error::Result;

impl Cache {
    /// The reminders due now are `due` (each its message and its time, Unix ms): keep
    /// these as told of, forget the rest, and answer those not told of before.
    pub(crate) async fn claim_reminder_notices(
        &self,
        due: Vec<(MessageId, i64)>,
    ) -> Result<HashSet<(MessageId, i64)>> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let told: HashSet<(MessageId, i64)> = {
                    let mut stmt =
                        tx.prepare("SELECT message_id, remind_at_ms FROM reminder_notices")?;
                    let rows = stmt.query_map([], |r| {
                        Ok((MessageId::from_uuid(uuid_at(r, 0)?), r.get::<_, i64>(1)?))
                    })?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                tx.execute("DELETE FROM reminder_notices", [])?;
                let mut fresh = HashSet::new();
                {
                    let mut insert = tx.prepare(
                        "INSERT OR IGNORE INTO reminder_notices (message_id, remind_at_ms) \
                         VALUES (?1, ?2)",
                    )?;
                    for key in due {
                        insert.execute(params![blob(key.0.as_uuid()), key.1])?;
                        if !told.contains(&key) {
                            fresh.insert(key);
                        }
                    }
                }
                tx.commit()?;
                Ok(fresh)
            })
            .await
    }
}
