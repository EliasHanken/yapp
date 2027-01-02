//! In which voice rooms an app's bot may play: for each one, whoever manages apps says yes, and
//! takes it back. Nobody is told of a room they can't see, here or in the audit log.

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, InstallationId, Power, UserId, WorkspaceId};
use yapp_protocol::bot_voice::{AppVoiceRoomDto, AppVoiceRoomsResponse, PlaceEnded};
use yapp_protocol::http::{AuditAction, UserDto};

use super::{changed, kept_from};
use crate::app::AppState;
use crate::apps::rules;
use crate::authz;
use crate::error::AppError;
use crate::moderation::record_in_channel;
use crate::profiles::user_dto;
use crate::standing;

/// An app where it's installed.
struct Installed {
    workspace: WorkspaceId,
    bot: UserId,
    /// It may ask to play at all.
    speaks: bool,
}

async fn installed(
    conn: &mut PgConnection,
    installation: InstallationId,
) -> Result<Installed, AppError> {
    let row: Option<(Uuid, Uuid, Vec<String>, bool)> = sqlx::query_as(
        "SELECT i.workspace_id, i.bot_id, v.scopes, a.agent FROM app_installations i \
         JOIN app_versions v ON v.id = i.version_id JOIN apps a ON a.id = i.app_id \
         WHERE i.id = $1",
    )
    .bind(installation.as_uuid())
    .fetch_optional(conn)
    .await?;
    let (workspace, bot, scopes, agent) = row.ok_or(AppError::NotFound)?;
    Ok(Installed {
        workspace: WorkspaceId::from_uuid(workspace),
        bot: UserId::from_uuid(bot),
        speaks: !agent && rules::scopes_from(&scopes).contains(&Scope::VoiceSpeak),
    })
}

/// The voice rooms `me` sees where `installation` is, and what holds for it in each.
pub(super) async fn list(
    state: &AppState,
    me: UserId,
    installation: InstallationId,
) -> Result<AppVoiceRoomsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    let app = installed(&mut conn, installation).await?;
    let who = standing::ensure_may_view(&mut conn, me, app.workspace, Power::ManageApps).await?;
    // Either kind may be what keeps the bot out, and it isn't said which.
    let bans = [Power::BanFromChannel, Power::BanMember];
    let sees_bans = bans.into_iter().all(|power| who.who().may(power));
    let rooms: Vec<(Uuid, bool)> = sqlx::query_as(concat!(
        "SELECT c.id, EXISTS (SELECT 1 FROM bot_voice_rooms r \
           WHERE r.installation_id = $3 AND r.channel_id = c.id) \
         FROM channels c WHERE c.workspace_id = $2 AND c.medium = 'voice' AND ",
        authz::readable_predicate!("$1"),
        " ORDER BY c.name, c.id"
    ))
    .bind(me.as_uuid())
    .bind(app.workspace.as_uuid())
    .bind(installation.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let bot_in: Vec<_> = (rooms.iter())
        .map(|(room, _)| (app.bot, ChannelId::from_uuid(*room)))
        .collect();
    let kept = kept_from(&mut conn, &bot_in).await?;
    let rooms = rooms.into_iter().zip(kept);
    let rooms = rooms.map(|((room, allowed), kept)| AppVoiceRoomDto {
        channel_id: ChannelId::from_uuid(room),
        allowed,
        bot_can_enter: kept.why.is_none(),
        why_not: match sees_bans {
            true => kept.why,
            false => kept.without_bans(),
        },
    });
    // Beside a bot that can't play anywhere, that would say who is banned.
    let token_holder_gone = match sees_bans {
        true => token_holder_gone(&mut conn, installation).await?,
        false => None,
    };
    Ok(AppVoiceRoomsResponse {
        rooms: rooms.collect(),
        token_holder_gone,
    })
}

/// Whoever holds `installation`'s token, if they aren't in its workspace any more. Nobody does once
/// it has ended.
async fn token_holder_gone(
    conn: &mut PgConnection,
    installation: InstallationId,
) -> Result<Option<UserDto>, AppError> {
    let holder: Option<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM app_installations i JOIN users u ON u.id = i.token_holder \
         WHERE i.id = $1 \
         AND EXISTS (SELECT 1 FROM bot_tokens t WHERE t.installation_id = i.id) \
         AND NOT EXISTS (SELECT 1 FROM memberships m \
           WHERE m.workspace_id = i.workspace_id AND m.user_id = u.id)",
    )
    .bind(installation.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(holder.map(|(id, username, name, avatar, bot)| user_dto(id, username, name, avatar, bot)))
}

/// `me` allows `installation`'s bot to play in `room`, or no longer does: then it's out before
/// this returns.
pub(super) async fn set(
    state: &AppState,
    me: UserId,
    installation: InstallationId,
    room: ChannelId,
    allowed: bool,
) -> Result<(), AppError> {
    state.limit_change(me)?;
    let mut tx = state.pool.begin().await?;
    let app = installed(&mut tx, installation).await?;
    // The workspace first, as wherever something in it changes.
    standing::take_turn(&mut tx, me, app.workspace, Power::ManageApps).await?;
    let name: Option<String> = sqlx::query_scalar(concat!(
        "SELECT c.name FROM channels c \
         WHERE c.id = $2 AND c.workspace_id = $3 AND c.medium = 'voice' AND ",
        authz::readable_predicate!("$1")
    ))
    .bind(me.as_uuid())
    .bind(room.as_uuid())
    .bind(app.workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let name = name.ok_or(AppError::NotFound)?;
    if allowed && !app.speaks {
        return Err(AppError::Conflict("this app doesn't play sound"));
    }
    let (sql, action) = match allowed {
        true => (
            "INSERT INTO bot_voice_rooms (installation_id, channel_id, allowed_by) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            AuditAction::AppVoiceAllowed,
        ),
        false => (
            "DELETE FROM bot_voice_rooms WHERE installation_id = $1 AND channel_id = $2 \
             AND $3::uuid IS NOT NULL",
            AuditAction::AppVoiceStopped,
        ),
    };
    let done = sqlx::query(sql)
        .bind(installation.as_uuid())
        .bind(room.as_uuid())
        .bind(me.as_uuid())
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(());
    }
    let (workspace, bot) = (app.workspace, Some(app.bot));
    record_in_channel(&mut tx, workspace, me, action, bot, &name, room).await?;
    tx.commit().await?;
    if !allowed {
        (state.hub).end_places(|who| {
            (who.installation == installation && who.room == room).then_some(PlaceEnded::NotAllowed)
        });
    }
    changed(state).await;
    Ok(())
}
