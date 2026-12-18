//! Which due reminders this device has told of (Remind me, beta slice 9), so each
//! coming-due is told once here, across restarts, even if it drops out of one read. Nothing else of a reminder is kept:
//! the list itself is the server's.

use std::collections::HashSet;

use rusqlite::params;
use yapp_domain::MessageId;

use super::Cache;
use super::codec::{blob, uuid_at};
use crate::error::Result;

impl Cache {
    /// The reminders due now are `due` (each its message and its time, Unix ms): note
    /// these as told of, and answer those not told of before. One missing from `due`
    /// is remembered still (a reminder can drop out of one read and come back), until
    /// its time is before `forget_before_ms`: gone that long, it was cleared or moved.
    pub(crate) async fn claim_reminder_notices(
        &self,
        due: Vec<(MessageId, i64)>,
        forget_before_ms: i64,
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
                let mut fresh = HashSet::new();
                {
                    let mut insert = tx.prepare(
                        "INSERT OR IGNORE INTO reminder_notices (message_id, remind_at_ms) \
                         VALUES (?1, ?2)",
                    )?;
                    for key in &due {
                        insert.execute(params![blob(key.0.as_uuid()), key.1])?;
                        if !told.contains(key) {
                            fresh.insert(*key);
                        }
                    }
                }
                let due: HashSet<_> = due.into_iter().collect();
                {
                    let mut forget = tx.prepare(
                        "DELETE FROM reminder_notices WHERE message_id = ?1 AND remind_at_ms = ?2",
                    )?;
                    let gone = (told.iter()).filter(|k| k.1 < forget_before_ms && !due.contains(k));
                    for key in gone {
                        forget.execute(params![blob(key.0.as_uuid()), key.1])?;
                    }
                }
                tx.commit()?;
                Ok(fresh)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_due_reminder_is_told_once_even_if_it_drops_out_of_a_read() {
        let path = std::env::temp_dir().join(format!("yapp-notices-{}.db", uuid::Uuid::now_v7()));
        let cache = Cache::open(&path).unwrap();
        let due = (MessageId::new(), 1_000);
        let told = |keys: &[(MessageId, i64)]| keys.iter().copied().collect::<HashSet<_>>();
        assert_eq!(
            cache.claim_reminder_notices(vec![due], 0).await.unwrap(),
            told(&[due])
        );
        // Missing from one read (the list was cut short, say), then back: not again.
        assert!(
            cache
                .claim_reminder_notices(vec![], 0)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            cache
                .claim_reminder_notices(vec![due], 0)
                .await
                .unwrap()
                .is_empty()
        );
        // Moved, it's a new coming-due.
        let moved = (due.0, 5_000);
        assert_eq!(
            cache.claim_reminder_notices(vec![moved], 0).await.unwrap(),
            told(&[moved])
        );
        // Long gone from the list, it's forgotten; one still listed is kept however old.
        let kept = cache
            .claim_reminder_notices(vec![moved], 10_000)
            .await
            .unwrap();
        assert!(kept.is_empty());
        let back = cache
            .claim_reminder_notices(vec![due, moved], 0)
            .await
            .unwrap();
        assert_eq!(back, told(&[due]), "only the forgotten one");
        drop(cache);
        let _ = std::fs::remove_file(&path);
    }
}
