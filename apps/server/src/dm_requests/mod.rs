//! DM safety (docs/plans/2026-12-20-dm-safety.md): who can message me, and message
//! requests.
//!
//! Everyone chooses who may start a conversation with them ([`DmFrom`]). A new
//! conversation from someone they don't already talk to waits on them while they ask
//! first: their membership is `pending`. While it waits it isn't theirs
//! ([`crate::authz`]): not in their conversations, counts or notifications, and none of
//! its events reach their devices; they may read it to decide. They accept it, or ignore
//! it for good. Whoever wrote is never told which, except under "only people I already
//! talk to", which refuses at once with a plain reason ([`AppError::DmClosed`]).
//!
//! "Already talking": there's a conversation with both people in it where the person
//! asking first is accepted. Sharing a workspace doesn't count; that's the point.
//!
//! Friends always come in, under every choice: accepting a friend request was the yes a
//! message request asks for. "Only friends and people I already talk to" refuses
//! everyone else ([`AppError::DmFriendsOnly`]).

pub mod http;

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, DmFrom, DmRequest, Known, Seq, UserId};
use yapp_protocol::dm_requests::{DmRequestDto, DmRequestPreviewDto};
use yapp_protocol::gateway::ServerFrame;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;

/// How much of a request's newest message its preview shows, in characters.
pub const PREVIEW_CHARS: usize = 140;

/// Who can message `user`.
pub async fn dm_from(pool: &PgPool, user: UserId) -> Result<DmFrom, AppError> {
    let from: String = sqlx::query_scalar("SELECT dm_from FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(pool)
        .await?;
    stored(&from)
}

/// `user` chooses who can message them. Only new conversations follow it: requests
/// waiting stay as they are.
pub async fn set_dm_from(pool: &PgPool, user: UserId, from: DmFrom) -> Result<(), AppError> {
    if !from.is_known() {
        return Err(AppError::InvalidRequest(
            "that choice isn't one this server knows".into(),
        ));
    }
    sqlx::query("UPDATE users SET dm_from = $2 WHERE id = $1")
        .bind(user.as_uuid())
        .bind(from.as_str())
        .execute(pool)
        .await?;
    Ok(())
}

/// A stored choice; a CHECK keeps out anything else.
fn stored(from: &str) -> Result<DmFrom, AppError> {
    DmFrom::parse(from)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("unknown dm_from stored: {from}")))
}

/// For `me` starting a new conversation with `others`: those of them it waits on (they
/// ask first, and neither already talk with `me` nor are `me`'s friend), or refused,
/// naming the first who takes messages only from people they already talk to (and
/// friends).
pub(crate) async fn waits_on(
    tx: &mut PgConnection,
    me: UserId,
    others: &[Uuid],
) -> Result<Vec<Uuid>, AppError> {
    let rows: Vec<(Uuid, String, String, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.dm_from, u.display_name, EXISTS ( \
             SELECT 1 FROM channel_members mine \
             JOIN channels c ON c.id = mine.channel_id AND c.kind = 'direct' \
             JOIN channel_members theirs ON theirs.channel_id = mine.channel_id \
                 AND theirs.user_id = u.id AND theirs.request IS NULL \
             WHERE mine.user_id = $1) OR ",
        crate::friends::friends!("$1", "u.id"),
        " FROM users u WHERE u.id = ANY($2) ORDER BY lower(u.username)"
    ))
    .bind(me.as_uuid())
    .bind(others)
    .fetch_all(&mut *tx)
    .await?;
    let mut waiting = Vec::new();
    for (id, from, name, welcome) in rows {
        match stored(&from)? {
            // They already talk, or are friends.
            _ if welcome => {}
            DmFrom::Workspaces => {}
            DmFrom::Existing => return Err(AppError::DmClosed(name)),
            DmFrom::Friends => return Err(AppError::DmFriendsOnly(name)),
            // Not stored (see `stored`); asking first is the careful reading.
            DmFrom::Requests | DmFrom::Unknown => waiting.push(id),
        }
    }
    Ok(waiting)
}

/// The conversations waiting on `me` that have a message, the newest message first.
/// One with nothing in it yet isn't shown: opening a conversation isn't writing.
pub async fn list(pool: &PgPool, me: UserId) -> Result<Vec<DmRequestDto>, AppError> {
    type Row = (Uuid, i64, Uuid, String, i64, OffsetDateTime);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.last_seq, m.author_id, m.body, \
             (SELECT count(*) FROM attachments a WHERE a.message_id = m.id), m.created_at \
         FROM channel_members cm \
         JOIN channels c ON c.id = cm.channel_id AND c.kind = 'direct' \
         JOIN LATERAL ( \
             SELECT id, author_id, body, created_at FROM messages \
             WHERE channel_id = c.id AND seq IS NOT NULL AND deleted_at IS NULL \
             ORDER BY seq DESC LIMIT 1) m ON true \
         WHERE cm.user_id = $1 AND cm.request = 'pending' \
         ORDER BY m.created_at DESC, c.id",
    )
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    let ids: Vec<Uuid> = rows.iter().map(|(id, ..)| *id).collect();
    let mut members = crate::direct::members_of(pool, &ids).await?;
    rows.into_iter()
        .map(|(id, last_seq, author, body, files, sent_at)| {
            Ok(DmRequestDto {
                id: ChannelId::from_uuid(id),
                members: members.remove(&id).unwrap_or_default(),
                latest_seq: Seq::try_from(last_seq).map_err(|e| AppError::Internal(e.into()))?,
                latest: DmRequestPreviewDto {
                    author_id: UserId::from_uuid(author),
                    text: preview(&body),
                    attachments: u32::try_from(files).unwrap_or(u32::MAX),
                    sent_at,
                },
            })
        })
        .collect()
}

/// A message as one short line: its first line with words in it, shortened to
/// [`PREVIEW_CHARS`] with an ellipsis.
fn preview(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= PREVIEW_CHARS {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(PREVIEW_CHARS).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// `me` accepts the request `channel`: it becomes one of their conversations. Anything
/// that isn't a request pending on `me` is `NotFound`.
pub async fn accept(pool: &PgPool, me: UserId, channel: ChannelId) -> Result<(), AppError> {
    answer(pool, me, channel, None).await
}

/// `me` ignores the request `channel`: it's listed nowhere from now on, and nobody is
/// told. Anything that isn't a request pending on `me` is `NotFound`.
pub async fn ignore(pool: &PgPool, me: UserId, channel: ChannelId) -> Result<(), AppError> {
    answer(pool, me, channel, Some(DmRequest::Ignored)).await
}

async fn answer(
    pool: &PgPool,
    me: UserId,
    channel: ChannelId,
    to: Option<DmRequest>,
) -> Result<(), AppError> {
    let done = sqlx::query(
        "UPDATE channel_members SET request = $3 \
         WHERE channel_id = $1 AND user_id = $2 AND request = 'pending'",
    )
    .bind(channel.as_uuid())
    .bind(me.as_uuid())
    .bind(to.map(DmRequest::as_str))
    .execute(pool)
    .await?
    .rows_affected();
    match done {
        1 => Ok(()),
        _ => Err(AppError::NotFound),
    }
}

/// `me` blocked `blocked`: every request waiting on `me` with them in it is ignored.
/// Returns whether any was.
pub async fn ignore_from(pool: &PgPool, me: UserId, blocked: UserId) -> Result<bool, AppError> {
    let done = sqlx::query(
        "UPDATE channel_members cm SET request = 'ignored' \
         WHERE cm.user_id = $1 AND cm.request = 'pending' AND EXISTS ( \
             SELECT 1 FROM channel_members them \
             WHERE them.channel_id = cm.channel_id AND them.user_id = $2)",
    )
    .bind(me.as_uuid())
    .bind(blocked.as_uuid())
    .execute(pool)
    .await?
    .rows_affected();
    Ok(done > 0)
}

/// Whom `channel` waits on as a pending request: told when a message comes, since
/// they're not subscribed to it.
pub(crate) async fn waiting_on(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<Vec<UserId>, sqlx::Error> {
    let users: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM channel_members WHERE channel_id = $1 AND request = 'pending'",
    )
    .bind(channel.as_uuid())
    .fetch_all(conn)
    .await?;
    Ok(users.into_iter().map(UserId::from_uuid).collect())
}

/// Tell `users`' devices that speak requests that their requests changed.
pub(crate) fn requests_changed(state: &AppState, users: &[UserId]) {
    for user in users {
        state
            .hub
            .send_to_user_as(*user, &ServerFrame::DmRequestsChanged, Audience::DmRequests);
    }
}

/// A request of `user`'s as their export lists it.
#[derive(Debug, serde::Serialize)]
pub(crate) struct ExportedRequest {
    pub conversation_id: ChannelId,
    pub state: &'static str,
    /// The others in it, by username.
    pub with: Vec<String>,
}

/// Every conversation waiting on `user`, pending or ignored, for their export.
pub(crate) async fn exported(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<ExportedRequest>, AppError> {
    let rows: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT cm.channel_id, cm.request, \
             array(SELECT u.username FROM channel_members o JOIN users u ON u.id = o.user_id \
                   WHERE o.channel_id = cm.channel_id AND o.user_id <> $1 \
                   ORDER BY lower(u.username)) \
         FROM channel_members cm WHERE cm.user_id = $1 AND cm.request IS NOT NULL \
         ORDER BY cm.channel_id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, request, with)| ExportedRequest {
            conversation_id: ChannelId::from_uuid(id),
            state: DmRequest::parse(&request)
                .unwrap_or(DmRequest::Ignored)
                .as_str(),
            with,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_is_the_first_line_with_words_shortened() {
        assert_eq!(preview("\n  hi there  \nsecond"), "hi there");
        assert_eq!(preview(""), "");
        let long = "word ".repeat(60);
        let cut = preview(&long);
        assert!(cut.ends_with("word…"), "{cut}");
        assert!(cut.chars().count() <= PREVIEW_CHARS + 1);
        let accents = "é".repeat(200);
        assert_eq!(preview(&accents).chars().count(), PREVIEW_CHARS + 1);
    }
}
