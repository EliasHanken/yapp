//! Muting someone for everyone (`voice.host.v1`, T84): their microphone stays off in
//! every voice room of the workspace, whatever their app does, until a time or until
//! it's lifted. Listening, sharing and typing go on. [`authz::media_rights`] reads it, so
//! it holds for the call they're in, and for the next one if they leave and come back.
//!
//! [`authz::media_rights`]: crate::authz::media_rights

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::voice_host::VOICE_MUTE_MINUTES;

use crate::error::AppError;
use crate::moderation::record;
use crate::standing;

/// When the mute of `user` in the workspace of `channel` ends, if one is going on.
pub(crate) async fn muted_until(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<OffsetDateTime>, AppError> {
    let each = muted_until_each(conn, &[(user, channel)]).await?;
    Ok(each.into_iter().next().flatten())
}

/// [`muted_until`] for each of `who`, in their order, in one query.
pub(crate) async fn muted_until_each(
    conn: &mut PgConnection,
    who: &[(UserId, ChannelId)],
) -> Result<Vec<Option<OffsetDateTime>>, AppError> {
    let (users, channels): (Vec<_>, Vec<_>) =
        (who.iter().map(|(u, c)| (u.as_uuid(), c.as_uuid()))).unzip();
    Ok(sqlx::query_scalar(
        "SELECT m.until \
         FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS s(user_id, channel_id, n) \
         LEFT JOIN channels c ON c.id = s.channel_id \
         LEFT JOIN voice_mutes m ON m.workspace_id = c.workspace_id \
             AND m.user_id = s.user_id AND m.until > now() \
         ORDER BY s.n",
    )
    .bind(users)
    .bind(channels)
    .fetch_all(conn)
    .await?)
}

/// `me` may mute `target` in `workspace` now, or lift their mute: `NotFound` for someone
/// who isn't in it, `Forbidden` on someone above them, and while they're muted by someone
/// above `me`: that's neither to lift nor to put a shorter one in its place.
async fn ensure_may_mute(
    conn: &mut PgConnection,
    me: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<(), AppError> {
    // One at a time, so a mute from above made meanwhile counts.
    let standing = standing::take_turn(&mut *conn, me, workspace, Power::MuteInVoice).await?;
    if target == me {
        return Err(AppError::InvalidRequest(
            "mute yourself in the call instead".into(),
        ));
    }
    let level = standing::level_of(&mut *conn, target, workspace).await?;
    standing.may_on(Power::MuteInVoice, Some(level.ok_or(AppError::NotFound)?))?;
    // As with a time-out: an app is uninstalled or disabled instead.
    if crate::apps::is_bot(&mut *conn, target).await? {
        return Err(AppError::UninstallApp);
    }
    let by: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT by_user FROM voice_mutes \
         WHERE workspace_id = $1 AND user_id = $2 AND until > now()",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let by = match by.flatten() {
        Some(by) => standing::level_of(conn, UserId::from_uuid(by), workspace).await?,
        None => None,
    };
    match standing.level().reaches_in_voice(by) {
        true => Ok(()),
        false => Err(AppError::Forbidden),
    }
}

/// Mute `target` in `workspace` for `minutes` from now, as `me`.
pub(super) async fn set(
    pool: &PgPool,
    me: UserId,
    workspace: WorkspaceId,
    target: UserId,
    minutes: u32,
) -> Result<(), AppError> {
    if !VOICE_MUTE_MINUTES.contains(&minutes) {
        return Err(AppError::InvalidRequest(format!(
            "a mute is one of {VOICE_MUTE_MINUTES:?} minutes"
        )));
    }
    let mut tx = pool.begin().await?;
    ensure_may_mute(&mut tx, me, workspace, target).await?;
    sqlx::query(
        "INSERT INTO voice_mutes (workspace_id, user_id, until, by_user) \
         VALUES ($1, $2, now() + make_interval(mins => $3), $4) \
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET until = EXCLUDED.until, \
             by_user = EXCLUDED.by_user, created_at = now()",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .bind(i32::try_from(minutes).unwrap_or(i32::MAX))
    .bind(me.as_uuid())
    .execute(&mut *tx)
    .await?;
    let detail = format!("{minutes} min");
    let muted = AuditAction::VoiceMuted;
    record(&mut tx, workspace, me, muted, Some(target), &detail).await?;
    tx.commit().await?;
    Ok(())
}

/// Lift `target`'s mute in `workspace` early, as `me`. Fine if there is none.
pub(super) async fn lift(
    pool: &PgPool,
    me: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    ensure_may_mute(&mut tx, me, workspace, target).await?;
    let lifted = sqlx::query(
        "DELETE FROM voice_mutes WHERE workspace_id = $1 AND user_id = $2 AND until > now()",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if lifted {
        let unmuted = AuditAction::VoiceUnmuted;
        record(&mut tx, workspace, me, unmuted, Some(target), "").await?;
    }
    tx.commit().await?;
    Ok(())
}
