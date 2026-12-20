//! Recent use (`access_token_calls`, migration 0060): every tool call made with a
//! personal AI token, for its owner alone, kept 7 days (after revoking too), and the
//! daily caps counted from it so a restart doesn't reset them (ADR-0020 §5, §6).
//!
//! A call is written before it runs, holding as many messages as it may return, under a
//! lock per person and workspace, then settled to what it did. So concurrent calls can't
//! together pass the 2,000-message cap, and a crash mid-call still counts it.

use std::collections::HashMap;

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AccessTokenId, ChannelId, UserId};
use yapp_protocol::ai_tokens::{AiTokenActivityResponse, AiTokenCallDto, AiTool};

use super::DailyCaps;
use crate::ai_tokens::AiTokenCaller;
use crate::error::AppError;

/// How long calls are kept.
pub const KEEP_DAYS: i32 = 7;

/// The tools whose results are messages, as stored: the daily message cap counts these.
macro_rules! message_tools {
    () => {
        "('search_messages', 'read_channel', 'read_thread')"
    };
}

/// A daily cap the call would pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Capped {
    Calls { retry_after_s: u64 },
    Messages { retry_after_s: u64 },
}

/// A call written and not yet settled. `granted` is how many messages it may return.
#[derive(Debug)]
pub(super) struct Reservation {
    id: Uuid,
    pub granted: u32,
}

/// What a finished call did, for its row.
#[derive(Debug, Default)]
pub(super) struct Settled {
    pub ok: bool,
    pub result_count: u32,
    pub channel: Option<ChannelId>,
    pub search: Option<String>,
}

/// Today's use, as `about` tells it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Today {
    pub calls_left: i64,
    pub messages_left: i64,
}

/// Seconds until the oldest counted row is a day old: when room opens again.
macro_rules! retry_after {
    () => {
        "coalesce(greatest(1, ceil(extract(epoch FROM min(c.at) + interval '1 day' - now()))), 1)::bigint"
    };
}

/// Write a call of `tool` by `caller`'s token that may return up to `wants` messages,
/// if the daily caps have room: `granted` is `wants` cut to what's left today.
pub(super) async fn reserve(
    pool: &PgPool,
    caps: DailyCaps,
    caller: &AiTokenCaller,
    tool: AiTool,
    wants: u32,
) -> Result<Result<Reservation, Capped>, AppError> {
    let mut tx = pool.begin().await?;
    // One person's calls in one workspace, one at a time while they're counted.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended($1::text || '/' || $2::text, 20601))",
    )
    .bind(caller.user_id().as_uuid())
    .bind(caller.workspace.as_uuid())
    .execute(&mut *tx)
    .await?;
    let (calls, retry): (i64, i64) = sqlx::query_as(concat!(
        "SELECT count(*), ",
        retry_after!(),
        " FROM access_token_calls c WHERE c.token_id = $1 AND c.at > now() - interval '1 day'"
    ))
    .bind(caller.token.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if calls >= caps.calls_per_token {
        return Ok(Err(Capped::Calls {
            retry_after_s: retry.max(1) as u64,
        }));
    }
    let mut granted = 0;
    if tool.returns_messages() {
        let (used, retry): (i64, i64) = sqlx::query_as(concat!(
            "SELECT coalesce(sum(c.result_count), 0)::bigint, ",
            retry_after!(),
            " FROM access_token_calls c JOIN access_tokens t ON t.id = c.token_id \
             WHERE t.user_id = $1 AND t.workspace_id = $2 AND c.tool IN ",
            message_tools!(),
            " AND c.at > now() - interval '1 day'"
        ))
        .bind(caller.user_id().as_uuid())
        .bind(caller.workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
        let left = (caps.messages_per_person - used).max(0);
        if left == 0 {
            return Ok(Err(Capped::Messages {
                retry_after_s: retry.max(1) as u64,
            }));
        }
        granted = u32::try_from(left).unwrap_or(u32::MAX).min(wants);
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO access_token_calls (id, token_id, tool, result_count) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(caller.token.as_uuid())
    .bind(tool.as_str())
    .bind(i32::try_from(granted).unwrap_or(i32::MAX))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(Reservation { id, granted }))
}

/// Record what the reserved call did; what it returned replaces what it held.
pub(super) async fn settle(
    pool: &PgPool,
    reservation: Reservation,
    settled: Settled,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE access_token_calls SET ok = $2, result_count = $3, channel_id = $4, search = $5 \
         WHERE id = $1",
    )
    .bind(reservation.id)
    .bind(settled.ok)
    .bind(i32::try_from(settled.result_count).unwrap_or(i32::MAX))
    .bind(settled.channel.map(|c| c.as_uuid()))
    .bind(settled.search)
    .execute(pool)
    .await?;
    Ok(())
}

/// What's left of today's caps for `caller`'s token and person.
pub(super) async fn today(
    pool: &PgPool,
    caps: DailyCaps,
    caller: &AiTokenCaller,
) -> Result<Today, AppError> {
    let calls: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM access_token_calls WHERE token_id = $1 \
         AND at > now() - interval '1 day'",
    )
    .bind(caller.token.as_uuid())
    .fetch_one(pool)
    .await?;
    let messages: i64 = sqlx::query_scalar(concat!(
        "SELECT coalesce(sum(c.result_count), 0)::bigint FROM access_token_calls c \
         JOIN access_tokens t ON t.id = c.token_id \
         WHERE t.user_id = $1 AND t.workspace_id = $2 AND c.tool IN ",
        message_tools!(),
        " AND c.at > now() - interval '1 day'"
    ))
    .bind(caller.user_id().as_uuid())
    .bind(caller.workspace.as_uuid())
    .fetch_one(pool)
    .await?;
    Ok(Today {
        calls_left: (caps.calls_per_token - calls).max(0),
        messages_left: (caps.messages_per_person - messages).max(0),
    })
}

#[derive(FromRow)]
struct CallRow {
    token_id: Uuid,
    tool: String,
    channel_id: Option<Uuid>,
    result_count: i32,
    search: Option<String>,
    ok: bool,
    at: OffsetDateTime,
}

impl CallRow {
    fn into_dto(self) -> AiTokenCallDto {
        AiTokenCallDto {
            tool: AiTool::named(&self.tool).unwrap_or(AiTool::Unknown),
            channel_id: self.channel_id.map(ChannelId::from_uuid),
            result_count: u32::try_from(self.result_count).unwrap_or(0),
            search: self.search,
            ok: self.ok,
            at: self.at,
        }
    }
}

/// The columns of [`CallRow`], from `access_token_calls c`.
macro_rules! call_columns {
    () => {
        "c.token_id, c.tool, c.channel_id, c.result_count, c.search, c.ok, c.at"
    };
}

/// `GET /v1/account/ai-tokens/{id}/activity`: token `id`'s calls of the last 7 days,
/// newest first, for its owner `user` alone; `NotFound` for anyone else, as for a token
/// that doesn't exist. Ended tokens too, while they're kept. At most 600 calls a day
/// for 7 days: the list is bounded without pages.
pub async fn of_token(
    pool: &PgPool,
    user: UserId,
    id: AccessTokenId,
) -> Result<AiTokenActivityResponse, AppError> {
    let mine: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM access_tokens WHERE id = $1 AND user_id = $2)",
    )
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .fetch_one(pool)
    .await?;
    if !mine {
        return Err(AppError::NotFound);
    }
    let rows: Vec<CallRow> = sqlx::query_as(concat!(
        "SELECT ",
        call_columns!(),
        " FROM access_token_calls c WHERE c.token_id = $1 \
         AND c.at > now() - make_interval(days => $2) ORDER BY c.at DESC, c.id DESC"
    ))
    .bind(id.as_uuid())
    .bind(KEEP_DAYS)
    .fetch_all(pool)
    .await?;
    Ok(AiTokenActivityResponse {
        calls: rows.into_iter().map(CallRow::into_dto).collect(),
    })
}

/// Every one of `user`'s tokens' recent use, by token, oldest first: for their export.
pub(crate) async fn for_export(
    pool: &PgPool,
    user: UserId,
) -> Result<HashMap<Uuid, Vec<AiTokenCallDto>>, AppError> {
    let rows: Vec<CallRow> = sqlx::query_as(concat!(
        "SELECT ",
        call_columns!(),
        " FROM access_token_calls c JOIN access_tokens t ON t.id = c.token_id \
         WHERE t.user_id = $1 AND c.at > now() - make_interval(days => $2) \
         ORDER BY c.at, c.id"
    ))
    .bind(user.as_uuid())
    .bind(KEEP_DAYS)
    .fetch_all(pool)
    .await?;
    let mut by_token: HashMap<Uuid, Vec<AiTokenCallDto>> = HashMap::new();
    for row in rows {
        by_token
            .entry(row.token_id)
            .or_default()
            .push(row.into_dto());
    }
    Ok(by_token)
}

/// Delete calls older than 7 days. Answers how many went.
pub async fn prune(pool: &PgPool) -> Result<u64, AppError> {
    Ok(
        sqlx::query("DELETE FROM access_token_calls WHERE at < now() - make_interval(days => $1)")
            .bind(KEEP_DAYS)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}
