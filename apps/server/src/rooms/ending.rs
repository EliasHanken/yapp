//! How a room ends: by its maker or a moderator, or once nobody has been in voice in it
//! for [`crate::app::Config::room_empty_for`]. Either way the channel is deleted, and
//! everything in it.
//!
//! One task looks at the open rooms now and then and asks the hub which have been empty
//! that long ([`crate::hub::Hub::empty_rooms`]). Seats live in the hub, in memory, so a
//! server that starts again finds every room empty and gives each the whole wait.

use std::time::{Duration, Instant};

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{AttachmentId, ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::rooms::EMPTY_FOR_MINUTES;

use super::{Room, ensure_runs, find};
use crate::app::AppState;
use crate::attachments;
use crate::channel_settings;
use crate::db;
use crate::error::AppError;
use crate::moderation;

/// How long a room stays with nobody in voice in it.
pub const DEFAULT_EMPTY_FOR: Duration = Duration::from_secs(EMPTY_FOR_MINUTES as u64 * 60);
/// How often the open rooms are looked at.
pub const LOOK_EVERY: Duration = Duration::from_secs(15);

/// What's left to do about a room whose rows are gone.
struct Ended {
    channel: ChannelId,
    workspace: WorkspaceId,
    /// Who could see it.
    readers: Vec<UserId>,
    files: Vec<AttachmentId>,
    /// Messages in it waited for a moderator.
    held: bool,
}

/// End the room `channel` as `actor`: its maker, or someone who may end anyone's, which
/// is audited.
pub(crate) async fn end(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let room = find(&mut tx, actor, channel).await?;
    ensure_runs(&mut tx, actor, &room, Power::EndRooms).await?;
    // Before the audit entry, which names the channel: two endings at once take turns.
    if !db::lock_channel(&mut tx, channel).await? {
        return Err(AppError::NotFound);
    }
    if room.made_by != Some(actor) {
        record(&mut tx, actor, channel, &room).await?;
    }
    let Some(ended) = delete(&mut tx, channel).await? else {
        return Err(AppError::NotFound);
    };
    tx.commit().await?;
    after(state, ended).await;
    Ok(())
}

/// Audit that `actor` ended someone else's room. A private one's name is only for those
/// who manage channels, as any entry from a channel the reader can't see.
async fn record(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    room: &Room,
) -> Result<(), AppError> {
    let (ws, action, maker, name) = (
        room.workspace,
        AuditAction::RoomEnded,
        room.made_by,
        &room.name,
    );
    if room.public {
        return moderation::record(tx, ws, actor, action, maker, name).await;
    }
    moderation::record_in_channel(tx, ws, actor, action, maker, name, channel).await
}

/// Delete the room `channel` with everything in it, in the caller's transaction; `None`
/// if it's gone already.
async fn delete(tx: &mut PgConnection, channel: ChannelId) -> Result<Option<Ended>, AppError> {
    // Locked first: a post or an upload going on is finished, and deleted with the rest.
    let found: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT c.workspace_id, c.kind = 'public' FROM channels c \
         JOIN temporary_rooms r ON r.channel_id = c.id WHERE c.id = $1 FOR UPDATE OF c",
    )
    .bind(channel.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((workspace, public)) = found else {
        return Ok(None);
    };
    let workspace = WorkspaceId::from_uuid(workspace);
    let readers = channel_settings::audience(&mut *tx, channel, workspace, public).await?;
    let files: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM attachments WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
    let held =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM held_messages WHERE channel_id = $1)")
            .bind(channel.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    Ok(Some(Ended {
        channel,
        workspace,
        readers,
        files: files.into_iter().map(AttachmentId::from_uuid).collect(),
        held,
    }))
}

/// Take whoever is still in the room out of it, tell everyone who saw it, and delete its
/// files.
async fn after(state: &AppState, ended: Ended) {
    state.hub.channel_gone(ended.channel, &ended.readers);
    attachments::delete_objects(state, &ended.files).await;
    if ended.held
        && let Err(e) = crate::word_filter::http::held_changed(state, ended.workspace).await
    {
        tracing::warn!(error = %e, "telling moderators that held messages went failed");
    }
}

/// End `channel`, empty long enough, unless someone is in it after all.
async fn end_empty(state: &AppState, channel: ChannelId) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let Some(ended) = delete(&mut tx, channel).await? else {
        return Ok(());
    };
    // Someone who takes a seat from here on finds the room gone when their join checks
    // again (`voice::join`), or is taken out below.
    if state.hub.anyone_in_voice(channel) {
        return Ok(());
    }
    tx.commit().await?;
    tracing::info!(%channel, "an empty room ended");
    after(state, ended).await;
    Ok(())
}

/// End every room that has been empty long enough.
async fn look(state: &AppState) -> Result<(), AppError> {
    let open: Vec<Uuid> = sqlx::query_scalar("SELECT channel_id FROM temporary_rooms")
        .fetch_all(&state.pool)
        .await?;
    let open: Vec<ChannelId> = open.into_iter().map(ChannelId::from_uuid).collect();
    let wait = state.config.room_empty_for;
    for channel in state.hub.empty_rooms(&open, Instant::now(), wait) {
        // One that can't be ended now doesn't keep the others; it's tried again.
        if let Err(e) = end_empty(state, channel).await {
            tracing::warn!(error = %e, %channel, "ending an empty room failed");
        }
    }
    Ok(())
}

/// Look at the open rooms now and then, until shutdown.
pub fn spawn_keeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.rooms_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = look(&state).await {
                tracing::warn!(error = %e, "looking for empty rooms failed");
            }
        }
    });
}
