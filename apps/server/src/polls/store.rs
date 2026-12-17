//! Polls as stored: written with their message, read with it, changed by edits, and each
//! reader's own picks.

use std::collections::HashMap;

use serde::Deserialize;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    MessageBody, MessageId, PollChoice, PollDuration, PollOptionId, PollOptions, PollQuestion,
    UserId,
};
use yapp_protocol::http::MessageDto;
use yapp_protocol::polls::{NewPoll, PollDto, PollOptionDto};

use crate::error::AppError;

/// The `poll` column of `select_messages!`: the poll of the message `m` as JSON, or NULL.
/// Counts and `closed` are as of the reading transaction. A macro so queries stay
/// `&'static str` literals.
macro_rules! poll_column {
    () => {
        "(SELECT json_build_object('choice', p.choice, \
             'ends_at_ms', (extract(epoch FROM p.ends_at) * 1000)::bigint, \
             'closed', coalesce(p.ends_at <= now(), false), \
             'voters', (SELECT count(DISTINCT v.user_id) FROM poll_votes v \
                 WHERE v.message_id = p.message_id), \
             'options', coalesce((SELECT json_agg(json_build_object('id', o.id, 'text', o.text, \
                 'votes', (SELECT count(*) FROM poll_votes v WHERE v.option_id = o.id)) \
                 ORDER BY o.position) FROM poll_options o WHERE o.message_id = p.message_id), '[]')) \
         FROM polls p WHERE p.message_id = m.id) AS poll"
    };
}
pub(crate) use poll_column;

/// A poll as [`poll_column`] reads it.
#[derive(Debug, Deserialize)]
pub(crate) struct StoredPoll {
    choice: String,
    ends_at_ms: Option<i64>,
    closed: bool,
    voters: i64,
    options: Vec<StoredOption>,
}

#[derive(Debug, Deserialize)]
struct StoredOption {
    id: Uuid,
    text: String,
    votes: i64,
}

impl StoredPoll {
    /// As everyone sees it: without `mine`.
    pub(crate) fn into_dto(self) -> Result<PollDto, AppError> {
        let choice = PollChoice::parse(&self.choice)
            .ok_or_else(|| AppError::Internal(anyhow::anyhow!("stored poll choice")))?;
        let ends_at = self
            .ends_at_ms
            .map(|ms| OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000))
            .transpose()
            .map_err(|e| AppError::Internal(e.into()))?;
        Ok(PollDto {
            options: self
                .options
                .into_iter()
                .map(|o| PollOptionDto {
                    id: PollOptionId::from_uuid(o.id),
                    text: o.text,
                    votes: count(o.votes),
                })
                .collect(),
            choice,
            ends_at,
            closed: self.closed,
            voters: count(self.voters),
            mine: None,
        })
    }
}

fn count(n: i64) -> u32 {
    u32::try_from(n.max(0)).unwrap_or(u32::MAX)
}

/// A poll to post, checked: its question becomes the message's text.
#[derive(Debug, Clone)]
pub struct CheckedPoll {
    pub question: PollQuestion,
    pub options: PollOptions,
    pub choice: PollChoice,
    pub duration: Option<PollDuration>,
}

impl CheckedPoll {
    pub fn parse(poll: &NewPoll) -> Result<CheckedPoll, AppError> {
        let invalid = |e: yapp_domain::PollError| AppError::InvalidRequest(e.to_string());
        Ok(CheckedPoll {
            question: PollQuestion::parse(&poll.question).map_err(invalid)?,
            options: PollOptions::parse(&poll.options).map_err(invalid)?,
            choice: poll.choice,
            duration: poll
                .ends_in_secs
                .map(PollDuration::from_secs)
                .transpose()
                .map_err(invalid)?,
        })
    }
}

/// Store `poll` for the new `message`, in the post's transaction.
pub(crate) async fn create(
    tx: &mut PgConnection,
    message: MessageId,
    poll: &CheckedPoll,
) -> Result<(), AppError> {
    let secs = poll.duration.map(|d| d.get().as_secs() as i64);
    sqlx::query(
        "INSERT INTO polls (message_id, choice, ends_at) VALUES ($1, $2, \
         CASE WHEN $3::bigint IS NULL THEN NULL ELSE now() + $3::bigint * interval '1 second' END)",
    )
    .bind(message.as_uuid())
    .bind(poll.choice.as_str())
    .bind(secs)
    .execute(&mut *tx)
    .await?;
    insert_options(tx, message, &poll.options).await
}

async fn insert_options(
    tx: &mut PgConnection,
    message: MessageId,
    options: &PollOptions,
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = options
        .as_slice()
        .iter()
        .map(|_| PollOptionId::new().as_uuid())
        .collect();
    sqlx::query(
        "INSERT INTO poll_options (id, message_id, position, text) \
         SELECT u.id, $1, (u.ord - 1)::smallint, u.text \
         FROM unnest($2::uuid[], $3::text[]) WITH ORDINALITY AS u(id, text, ord)",
    )
    .bind(message.as_uuid())
    .bind(&ids)
    .bind(options.as_slice())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Check an edit of `message` under its channel's lock, and apply its new `options`: on a
/// poll, the text must stay a question and a GIF can't join it, and options change only
/// while nobody has voted. New options without a poll are refused.
pub(crate) async fn revise(
    tx: &mut PgConnection,
    message: MessageId,
    body: Option<&MessageBody>,
    gif_kept: bool,
    options: Option<PollOptions>,
) -> Result<(), AppError> {
    let has_poll: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM polls WHERE message_id = $1)")
            .bind(message.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if !has_poll {
        return match options {
            Some(_) => Err(AppError::NotFound),
            None => Ok(()),
        };
    }
    PollQuestion::parse(body.map_or("", MessageBody::as_str))
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    if !gif_kept {
        return Err(AppError::InvalidRequest("a poll carries no GIF".into()));
    }
    let Some(options) = options else {
        return Ok(());
    };
    let voted: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM poll_votes WHERE message_id = $1)")
            .bind(message.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if voted {
        return Err(AppError::PollLocked);
    }
    sqlx::query("DELETE FROM poll_options WHERE message_id = $1")
        .bind(message.as_uuid())
        .execute(&mut *tx)
        .await?;
    insert_options(tx, message, &options).await
}

/// Fill in `viewer`'s picks on the polls among `messages` (an empty list for none): an
/// answer to one person always says, since their device may hold picks since taken back.
pub async fn attach_mine(
    conn: &mut PgConnection,
    viewer: UserId,
    messages: &mut [MessageDto],
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = messages
        .iter()
        .filter(|m| m.poll.is_some())
        .map(|m| m.id.as_uuid())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut mine = picks(conn, viewer, &ids).await?;
    for m in messages {
        if let Some(poll) = m.poll.as_mut() {
            poll.mine = Some(mine.remove(&m.id.as_uuid()).unwrap_or_default());
        }
    }
    Ok(())
}

/// `viewer`'s picks in the polls on the messages `ids`, in each poll's order; messages
/// without picks are left out.
pub(crate) async fn picks(
    conn: &mut PgConnection,
    viewer: UserId,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<PollOptionId>>, AppError> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT v.message_id, v.option_id FROM poll_votes v \
         JOIN poll_options o ON o.id = v.option_id \
         WHERE v.message_id = ANY($1) AND v.user_id = $2 ORDER BY v.message_id, o.position",
    )
    .bind(ids)
    .bind(viewer.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let mut mine: HashMap<Uuid, Vec<PollOptionId>> = HashMap::new();
    for (message, option) in rows {
        mine.entry(message)
            .or_default()
            .push(PollOptionId::from_uuid(option));
    }
    Ok(mine)
}
