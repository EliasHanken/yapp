//! Keeping someone out of one channel (`channel.bans.v1`, T100): set by those with
//! `BanFromChannel` on someone they outrank, in a channel they can read themselves;
//! lifted by them too, or over on its own.
//!
//! The rule itself is a line of [`authz::readable_predicate!`], so everything that asks
//! who may read a channel holds to it. A ban leaves the person's place in a private
//! channel alone: that counts again once the ban ends.
//!
//! It covers the bots that act for them too: those whose token they were handed, of the
//! apps they develop, and webhooks whose address they were handed. That's looked up each
//! time (`bot_keepers`), so it holds whichever came first, and ends when someone else makes
//! a new token or address.
//!
//! [`authz::readable_predicate!`]: crate::authz

pub mod http;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::channel_bans::{
    ChannelBanDto, KEEP_OUT_MAX_MINUTES, KEEP_OUT_MIN_MINUTES, KeepOutRequest, KeptOutDto,
    MAX_KEEP_OUT_REASON_CHARS,
};
use yapp_protocol::http::AuditAction;

use crate::app::AppState;
use crate::apps::panels::Whose;
use crate::apps::panels::jobs;
use crate::authz;
use crate::channel_access::reach::Moved;
use crate::error::AppError;
use crate::moderation::{maybe_user, name_in_log, record_in_channel};
use crate::profiles::user_dto;
use crate::standing::{self, Standing};
use crate::{inbox, rooms, webhooks};

/// Keep `target` out of `channel`, as `actor`; asked again, for this long and this reason
/// instead.
async fn keep_out(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
    req: &KeepOutRequest,
) -> Result<(), AppError> {
    if (req.minutes).is_some_and(|m| !(KEEP_OUT_MIN_MINUTES..=KEEP_OUT_MAX_MINUTES).contains(&m)) {
        return Err(AppError::InvalidRequest(format!(
            "keep someone out for {KEEP_OUT_MIN_MINUTES} to {KEEP_OUT_MAX_MINUTES} minutes, or \
             until you let them back in"
        )));
    }
    let reason = req.reason.trim();
    if reason.chars().count() > MAX_KEEP_OUT_REASON_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a reason is at most {MAX_KEEP_OUT_REASON_CHARS} characters"
        )));
    }
    let mut tx = pool.begin().await?;
    let workspace = workspace_of(&mut tx, actor, channel).await?;
    let standing = Standing::of(&mut tx, actor, workspace).await?;
    standing.may(Power::BanFromChannel)?;
    if target == actor {
        return Err(AppError::InvalidRequest(
            "you can't keep yourself out".into(),
        ));
    }
    // An account being deleted right now goes first, so no ban is left behind it.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR KEY SHARE")
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?;
    // Only someone in the workspace: anyone else is as unknown as a wrong id.
    let level = standing::level_of(&mut tx, target, workspace).await?;
    let level = level.ok_or(AppError::NotFound)?;
    standing.may_on(Power::BanFromChannel, Some(level))?;
    if rooms::is_theirs(&mut tx, target, channel).await? {
        return Err(AppError::Conflict("they made this room: end it instead"));
    }
    if webhooks::posts_into(&mut tx, target, channel).await? {
        return Err(AppError::Conflict(
            "a webhook posts here as them: delete it instead",
        ));
    }
    sqlx::query(
        "INSERT INTO channel_bans (channel_id, user_id, banned_by, reason, until) \
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5)) \
         ON CONFLICT (channel_id, user_id) DO UPDATE SET banned_by = EXCLUDED.banned_by, \
             reason = EXCLUDED.reason, until = EXCLUDED.until, created_at = now()",
    )
    .bind(channel.as_uuid())
    .bind(target.as_uuid())
    .bind(actor.as_uuid())
    .bind(reason)
    .bind(req.minutes.and_then(|m| i32::try_from(m).ok()))
    .execute(&mut *tx)
    .await?;
    jobs::left(&mut tx, &[target], &[channel]).await?;
    let mut detail = name_in_log(&mut tx, channel).await?;
    if let Some(minutes) = req.minutes {
        detail = format!("{detail} for {}", length(minutes));
    }
    if !reason.is_empty() {
        detail = format!("{detail}: {reason}");
    }
    let added = AuditAction::ChannelBanAdded;
    record_in_channel(
        &mut tx,
        workspace,
        actor,
        added,
        Some(target),
        &detail,
        channel,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Let `target` back into `channel`, as `actor`: false if nothing kept them out. They may
/// have left the workspace since.
async fn let_back_in(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    let workspace = workspace_of(&mut tx, actor, channel).await?;
    let standing = Standing::of(&mut tx, actor, workspace).await?;
    let level = standing::level_of(&mut tx, target, workspace).await?;
    standing.may_on(Power::BanFromChannel, level)?;
    let lifted = sqlx::query(
        "DELETE FROM channel_bans WHERE channel_id = $1 AND user_id = $2 \
         AND (until IS NULL OR until > now())",
    )
    .bind(channel.as_uuid())
    .bind(target.as_uuid())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if lifted {
        let place = name_in_log(&mut tx, channel).await?;
        let action = AuditAction::ChannelBanLifted;
        record_in_channel(
            &mut tx,
            workspace,
            actor,
            action,
            Some(target),
            &place,
            channel,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(lifted)
}

/// Who is kept out of `channel`, the latest first, for those who may let them back in.
async fn list(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
) -> Result<Vec<ChannelBanDto>, AppError> {
    let mut conn = pool.acquire().await?;
    let workspace = workspace_of(&mut conn, viewer, channel).await?;
    standing::ensure_may_view(&mut conn, viewer, workspace, Power::BanFromChannel).await?;
    let rows: Vec<BanRow> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot, \
         m.id AS by_id, m.username AS by_username, m.display_name AS by_name, \
         m.avatar_id AS by_avatar, m.kind = 'bot' AS by_bot, b.reason, b.created_at, b.until \
         FROM channel_bans b JOIN users u ON u.id = b.user_id \
         LEFT JOIN users m ON m.id = b.banned_by \
         WHERE b.channel_id = $1 AND (b.until IS NULL OR b.until > now()) \
         ORDER BY b.created_at DESC, u.id",
    )
    .bind(channel.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(BanRow::into_dto).collect())
}

#[derive(FromRow)]
struct BanRow {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    bot: bool,
    by_id: Option<Uuid>,
    by_username: Option<String>,
    by_name: Option<String>,
    by_avatar: Option<Uuid>,
    by_bot: Option<bool>,
    reason: String,
    created_at: OffsetDateTime,
    until: Option<OffsetDateTime>,
}

impl BanRow {
    fn into_dto(self) -> ChannelBanDto {
        ChannelBanDto {
            user: user_dto(
                self.id,
                self.username,
                self.display_name,
                self.avatar_id,
                self.bot,
            ),
            banned_by: maybe_user(
                self.by_id,
                self.by_username,
                self.by_name,
                self.by_avatar,
                self.by_bot,
            ),
            reason: self.reason,
            at: self.created_at,
            until: self.until,
        }
    }
}

/// The channels someone keeps `user` out of, by workspace: only those they could read
/// otherwise, so it tells nothing of a private channel they've left.
pub(crate) async fn kept_out_of(
    pool: &PgPool,
    user: UserId,
) -> Result<BTreeMap<WorkspaceId, Vec<KeptOutDto>>, AppError> {
    const SQL: &str = concat!(
        "SELECT c.workspace_id, c.id, b.until FROM channel_bans b \
         JOIN channels c ON c.id = b.channel_id \
         WHERE b.user_id = $1 AND (b.until IS NULL OR b.until > now()) AND ",
        authz::belongs_predicate!("$1"),
        " ORDER BY b.created_at, c.id"
    );
    let rows: Vec<(Uuid, Uuid, Option<OffsetDateTime>)> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .fetch_all(pool)
        .await?;
    let mut by_workspace: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (workspace, channel, until) in rows {
        by_workspace
            .entry(WorkspaceId::from_uuid(workspace))
            .or_default()
            .push(KeptOutDto {
                channel_id: ChannelId::from_uuid(channel),
                until,
            });
    }
    Ok(by_workspace)
}

/// Whether someone keeps `user` out of `channel` now, or of a bot, whoever holds it.
async fn is_kept_out(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM channels c WHERE c.id = $1 AND ",
        authz::kept_out_predicate!("$2"),
        ")"
    ))
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .fetch_one(conn)
    .await?)
}

/// Refuse to add `person` to `channel` while they're kept out of it. Whoever stands at `standing`
/// is told why only if they may see who is.
pub(crate) async fn ensure_not_kept_out(
    conn: &mut PgConnection,
    standing: &Standing,
    person: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    if !is_kept_out(conn, person, channel).await? {
        return Ok(());
    }
    Err(AppError::Conflict(
        match standing.who().may(Power::BanFromChannel) {
            true => "a moderator is keeping them out of this channel",
            false => "they can't be added here",
        },
    ))
}

/// The workspace of `channel`, which `actor` can read; the channel stays until the
/// transaction ends. A conversation is refused: its people can block each other instead.
async fn workspace_of(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<WorkspaceId, AppError> {
    if !authz::can_read(conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let found: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1 FOR KEY SHARE")
            .bind(channel.as_uuid())
            .fetch_optional(conn)
            .await?;
    // A temporary room may have ended since.
    let workspace = found.ok_or(AppError::NotFound)?;
    workspace
        .map(WorkspaceId::from_uuid)
        .ok_or_else(|| AppError::InvalidRequest("nobody can be kept out of a conversation".into()))
}

/// How the log says `minutes`: in days or hours when it comes out even.
fn length(minutes: u32) -> String {
    let (n, unit) = match minutes {
        m if m % (24 * 60) == 0 => (m / (24 * 60), "day"),
        m if m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural}")
}

/// `user` can't read `channel` any more: their open apps lose it now, and the call in it.
/// The bots kept out with them lose it too, and their panels stop there.
async fn lost(state: &AppState, user: UserId, channel: ChannelId) {
    state.hub.channel_lost(user, channel);
    // For one who was joining its call, or a game there, meanwhile.
    state.recheck_seats(&[user]).await;
    inbox::announce(state, &[user]);
    let moved = Moved::in_one(channel, Vec::new(), vec![user]);
    moved.for_the_others(state).await;
    crate::apps::changed(state, Whose::Keeper(user, Some(channel))).await;
}

/// Nothing keeps `user` out of `channel` any more, as of `as_of` (taken before the
/// change): their open apps get it back, if they can read it. So do the bots kept out with
/// them, whether they can or not.
async fn regained(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
    as_of: Instant,
) -> Result<(), AppError> {
    crate::apps::changed(state, Whose::Keeper(user, Some(channel))).await;
    let mut conn = state.pool.acquire().await?;
    let readable = authz::can_read(&mut conn, user, channel).await?;
    drop(conn);
    if readable {
        state.access_grew(&[user], &[channel], as_of);
        inbox::announce(state, &[user]);
    }
    // Someone who left the workspace may still hold the token of a bot that's back.
    let moved = Moved::in_one(channel, vec![user], Vec::new());
    moved.for_the_others(state).await;
    Ok(())
}

/// How often bans that ended are looked for. They don't count from the moment they end
/// ([`authz`]); this is how long an open app may wait to get its channel back.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// Forget the bans that ended, and give their channels back to open apps.
pub async fn forget_ended(state: &AppState) -> Result<(), AppError> {
    let as_of = Instant::now();
    let ended: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "DELETE FROM channel_bans WHERE until <= now() RETURNING user_id, channel_id",
    )
    .fetch_all(&state.pool)
    .await?;
    for (user, channel) in ended {
        let (user, channel) = (UserId::from_uuid(user), ChannelId::from_uuid(channel));
        if let Err(e) = regained(state, user, channel, as_of).await {
            // Their app gets it back when it next connects.
            tracing::warn!(error = %e, "giving a channel back failed");
        }
    }
    Ok(())
}

/// Look for bans that ended, now and then, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(LOOK_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = forget_ended(&state).await {
                tracing::warn!(error = %e, "looking for channel bans that ended failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::length;

    #[test]
    fn a_length_reads_as_people_say_it() {
        let said = [5, 60, 90, 120, 1440, 10_080].map(length);
        assert_eq!(
            said,
            [
                "5 minutes",
                "1 hour",
                "90 minutes",
                "2 hours",
                "1 day",
                "7 days"
            ]
        );
    }
}
