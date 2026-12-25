//! How a room ends: by its maker or a moderator, or once nobody has been in voice in it
//! for [`crate::app::Config::room_empty_for`]. Either way the channel is deleted, and
//! everything in it.
//!
//! One task looks at the open rooms now and then and asks the hub which have been empty
//! that long ([`crate::hub::Hub::empty_rooms`]). Seats live in the hub, in memory, so a
//! server that starts again finds every room empty and gives each the whole wait, once those
//! who were in one had their moment to take their seats back. The same task deletes the files
//! of rooms that ended when that couldn't be done at once.

use std::time::{Duration, Instant};

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::rooms::{A_PRIVATE_ROOM, EMPTY_FOR_MINUTES};

use super::{Room, ensure_runs, find};
use crate::app::AppState;
use crate::apps::outbox;
use crate::attachments;
use crate::authz;
use crate::db;
use crate::error::AppError;
use crate::inbox;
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
    /// Those of them whom its messages needed ([`crate::inbox`]).
    needed: Vec<UserId>,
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
    let Some(ended) = delete(&mut tx, channel).await? else {
        return Err(AppError::NotFound);
    };
    if room.made_by != Some(actor) {
        record(&mut tx, actor, &room).await?;
    }
    db::commit_then(tx, after(state.clone(), ended)).await
}

/// Audit that `actor` ended someone else's room. A private one isn't named: admins who
/// weren't in it read the log too.
async fn record(tx: &mut PgConnection, actor: UserId, room: &Room) -> Result<(), AppError> {
    let name = match room.public {
        true => &room.name,
        false => A_PRIVATE_ROOM,
    };
    let (action, maker) = (AuditAction::RoomEnded, room.made_by);
    moderation::record(tx, room.workspace, actor, action, maker, name).await
}

/// Delete the room `channel` with everything in it, in the caller's transaction; `None`
/// if it's gone already.
async fn delete(tx: &mut PgConnection, channel: ChannelId) -> Result<Option<Ended>, AppError> {
    // Locked first: a post or an upload going on is finished, and deleted with the rest.
    if !db::lock_channel(&mut *tx, channel).await? {
        return Ok(None);
    }
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM temporary_rooms WHERE channel_id = $1")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let Some(workspace) = found else {
        return Ok(None);
    };
    let workspace = WorkspaceId::from_uuid(workspace);
    let readers = authz::readers_of(&mut *tx, channel).await?;
    let files: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM attachments WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
    attachments::unlist(tx, &files).await?;
    let mut needed = inbox::before_channel_goes(tx, channel).await?;
    needed.retain(|person| readers.contains(person));
    // They carry its messages' text.
    outbox::forget_channel(tx, channel).await?;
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
        needed: needed.into_iter().collect(),
        held,
    }))
}

/// Take whoever is still in the room out of it, tell everyone who saw it, and delete its
/// files.
async fn after(state: AppState, ended: Ended) {
    state.hub.channel_gone(ended.channel, &ended.readers);
    inbox::announce(&state, &ended.needed);
    if ended.held
        && let Err(e) = crate::word_filter::http::held_changed(&state, ended.workspace).await
    {
        tracing::warn!(error = %e, "telling moderators that held messages went failed");
    }
    // What fails here is tried again by the keeper.
    if let Err(e) = attachments::delete_unlisted(&state).await {
        tracing::warn!(error = %e, "deleting a room's files failed");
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
    tracing::info!(%channel, "an empty room ends");
    db::commit_then(tx, after(state.clone(), ended)).await
}

/// End every room that has been empty long enough. None while those who were in voice as the
/// server stopped may still be on their way back ([`crate::voice::restart`]).
async fn look(state: &AppState) -> Result<(), AppError> {
    if state.media.is_some() && state.voice_restart.is_open().await {
        return Ok(());
    }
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

/// Look at the open rooms now and then, and at the files left from those that ended, until
/// shutdown.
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
            if let Err(e) = attachments::delete_unlisted(&state).await {
                tracing::warn!(error = %e, "deleting files left from rooms failed");
            }
        }
    });
}
