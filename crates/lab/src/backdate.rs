//! Gives what the API wrote just now the times it has in the story. No route may do that,
//! and none should: people could pretend to have said something last week. So this is the
//! lab's only SQL, on the lab's own database, and it touches only rows written since the
//! seeding began.

use anyhow::Result;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use yapp_domain::MessageId;

/// When a message was said in the story.
#[derive(Debug, Clone, Copy)]
pub struct Said {
    pub id: MessageId,
    pub at: OffsetDateTime,
}

/// The place was made this long before the first message.
const MADE_BEFORE: Duration = Duration::hours(2);

/// What was there before anyone spoke: moved back as one, so it keeps its order.
const MADE_FIRST: [&str; 8] = [
    "users",
    "workspaces",
    "memberships",
    "channels",
    "channel_sections",
    "workspace_roles",
    "member_roles",
    "audit_log",
];

/// The messages, `$1` their ids and `$2` their times, and what belongs to them. Reactions and
/// votes come a minute after, as far apart as they really were, so they keep their order.
const SAID: [&str; 4] = [
    "UPDATE message_reactions r \
     SET created_at = s.at + (r.created_at - m.created_at) + interval '1 minute' \
     FROM messages m, unnest($1::uuid[], $2::timestamptz[]) AS s (id, at) \
     WHERE r.message_id = m.id AND m.id = s.id",
    "UPDATE poll_votes v \
     SET created_at = s.at + (v.created_at - m.created_at) + interval '1 minute' \
     FROM messages m, unnest($1::uuid[], $2::timestamptz[]) AS s (id, at) \
     WHERE v.message_id = m.id AND m.id = s.id",
    "UPDATE channel_events e SET created_at = s.at \
     FROM unnest($1::uuid[], $2::timestamptz[]) AS s (id, at) WHERE e.message_id = s.id",
    "UPDATE messages m SET created_at = s.at \
     FROM unnest($1::uuid[], $2::timestamptz[]) AS s (id, at) WHERE m.id = s.id",
];

/// What the server keeps beside the messages `$1` because of when they were said.
const FOLLOWS: [&str; 2] = [
    "UPDATE threads t SET last_reply_at = r.at FROM \
     (SELECT thread_root, max(created_at) AS at FROM messages \
      WHERE id = ANY($1) GROUP BY thread_root) r \
     WHERE t.root_id = r.thread_root",
    "UPDATE forum_posts p SET last_activity_at = greatest(m.created_at, \
     (SELECT t.last_reply_at FROM threads t WHERE t.root_id = m.id)) \
     FROM messages m WHERE p.root_id = m.id AND m.id = ANY($1)",
];

/// The database's own clock, whose `now()` dates every row.
pub async fn clock(db: &PgPool) -> Result<OffsetDateTime> {
    Ok(sqlx::query_scalar("SELECT now()").fetch_one(db).await?)
}

/// Date a place that was made since `began`: before the first that was said in it, and that as
/// [`messages`] does.
pub async fn place(db: &PgPool, began: OffsetDateTime, said: &[Said]) -> Result<()> {
    let Some(first) = said.iter().map(|s| s.at).min() else {
        return Ok(());
    };
    let mut tx = db.begin().await?;
    for table in MADE_FIRST {
        // `table` is one of the eight above.
        let sql = format!(
            "UPDATE {table} SET created_at = created_at - ($1::timestamptz - $2::timestamptz) \
             WHERE created_at >= $1"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(began)
            .bind(first - MADE_BEFORE)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    messages(db, said).await
}

/// Date messages as `said`, and what belongs to them shortly after.
pub async fn messages(db: &PgPool, said: &[Said]) -> Result<()> {
    let mut tx = db.begin().await?;
    let ids: Vec<_> = said.iter().map(|s| s.id.as_uuid()).collect();
    let times: Vec<OffsetDateTime> = said.iter().map(|s| s.at).collect();
    for sql in SAID {
        sqlx::query(sql)
            .bind(&ids)
            .bind(&times)
            .execute(&mut *tx)
            .await?;
    }
    for sql in FOLLOWS {
        sqlx::query(sql).bind(&ids).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
