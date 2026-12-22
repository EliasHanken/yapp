//! Workspace custom emoji (M1.5 slice 3). Owners and admins add small images under a
//! `:name:`; the workspace's members list them, fetch their images and use them in the
//! workspace's messages and reactions. Anyone else gets 404, as for the workspace.
//! Adding or removing one is audited and sent live (`emoji.changed`) to the members.

use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::{PgConnection, PgPool};
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{
    CustomEmojiId, CustomEmojiName, MAX_CUSTOM_EMOJI_BYTES, MAX_CUSTOM_EMOJI_PER_WORKSPACE, Power,
    UserId, WorkspaceId,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, CustomEmojiDto};

use crate::app::AppState;
use crate::attachments::{screen, served_file_headers};
use crate::error::AppError;
use crate::storage::{PutError, PutLimits};
use crate::{db, moderation, standing, workspaces};

const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// The custom emoji of `workspace`, by name, for its members.
pub async fn list(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<CustomEmojiDto>, AppError> {
    let mut conn = pool.acquire().await?;
    if workspaces::role_of(&mut conn, viewer, workspace)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let rows: Vec<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, name, created_by FROM custom_emoji WHERE workspace_id = $1 ORDER BY name",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|(id, name, by)| dto(id, workspace, &name, by))
        .collect()
}

fn dto(
    id: Uuid,
    workspace: WorkspaceId,
    name: &str,
    by: Option<Uuid>,
) -> Result<CustomEmojiDto, AppError> {
    Ok(CustomEmojiDto {
        id: CustomEmojiId::from_uuid(id),
        workspace_id: workspace,
        name: CustomEmojiName::parse(name)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("stored emoji name {name:?}: {e}")))?,
        created_by: by.map(UserId::from_uuid),
    })
}

/// Add `image` to `workspace` as `:name:`.
pub async fn add(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    name: &str,
    image: Body,
) -> Result<CustomEmojiDto, AppError> {
    let name = CustomEmojiName::parse(name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    // Before taking the upload: members and strangers send nothing to storage.
    standing::ensure_may(
        &mut *state.pool.acquire().await?,
        actor,
        workspace,
        Power::ManageEmoji,
    )
    .await?;
    let id = CustomEmojiId::new();
    let key = id.to_string();
    let limits = PutLimits {
        max_bytes: MAX_CUSTOM_EMOJI_BYTES,
        idle: UPLOAD_IDLE,
    };
    let screened = state
        .objects
        .put(&key, image.into_data_stream(), limits, screen)
        .await
        .map_err(|e| match e {
            PutError::TooLarge { .. } => AppError::PayloadTooLarge,
            PutError::Idle => AppError::InvalidRequest("the upload stalled".into()),
            PutError::Body(why) => AppError::InvalidRequest(why),
            PutError::Io(e) => AppError::Internal(e.into()),
        })?;
    if screened.image.is_none() {
        let _ = state.objects.delete(&key).await;
        return Err(AppError::InvalidRequest(
            "a custom emoji must be a PNG, JPEG, GIF or WebP image".into(),
        ));
    }
    // Stored: record it in a task of its own, so a client hanging up now can't leave
    // the file without a row.
    let state = state.clone();
    let size = i64::try_from(screened.size).map_err(|e| AppError::Internal(e.into()))?;
    let content_type = screened.content_type;
    tokio::spawn(async move {
        let recorded = record(&state, actor, workspace, id, &name, content_type, size).await;
        if recorded.is_err() {
            let _ = state.objects.delete(&key).await;
        }
        recorded
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("recording a custom emoji: {e}")))?
}

async fn record(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    id: CustomEmojiId,
    name: &CustomEmojiName,
    content_type: &str,
    size: i64,
) -> Result<CustomEmojiDto, AppError> {
    let mut tx = state.pool.begin().await?;
    // Still allowed now, and one add at a time per workspace so the cap holds.
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageEmoji).await?;
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM custom_emoji WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if count >= MAX_CUSTOM_EMOJI_PER_WORKSPACE as i64 {
        return Err(AppError::InvalidRequest(format!(
            "a workspace has at most {MAX_CUSTOM_EMOJI_PER_WORKSPACE} custom emoji"
        )));
    }
    sqlx::query(
        "INSERT INTO custom_emoji (id, workspace_id, name, content_type, size, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(name.as_str())
    .bind(content_type)
    .bind(size)
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await
    .map_err(|e| match db::is_unique_violation(&e) {
        true => AppError::NameTaken,
        false => e.into(),
    })?;
    let detail = format!(":{name}:");
    moderation::record(
        &mut tx,
        workspace,
        actor,
        AuditAction::EmojiAdded,
        None,
        &detail,
    )
    .await?;
    tx.commit().await?;
    // Recorded: from here nothing may fail, or the caller would delete a kept image.
    announce(state, workspace).await;
    Ok(CustomEmojiDto {
        id,
        workspace_id: workspace,
        name: name.clone(),
        created_by: Some(actor),
    })
}

/// Remove the custom emoji `id` from `workspace`.
pub async fn remove(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    id: CustomEmojiId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageEmoji).await?;
    let name: Option<String> = sqlx::query_scalar(
        "DELETE FROM custom_emoji WHERE id = $1 AND workspace_id = $2 RETURNING name",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let name = name.ok_or(AppError::NotFound)?;
    let detail = format!(":{name}:");
    moderation::record(
        &mut tx,
        workspace,
        actor,
        AuditAction::EmojiRemoved,
        None,
        &detail,
    )
    .await?;
    tx.commit().await?;
    if let Err(e) = state.objects.delete(&id.to_string()).await {
        tracing::warn!(error = %e, emoji = %id, "deleting a removed custom emoji's image failed");
    }
    announce(state, workspace).await;
    Ok(())
}

/// A custom emoji's image, for its workspace's members.
pub async fn image(
    state: &AppState,
    viewer: UserId,
    id: CustomEmojiId,
) -> Result<(HeaderMap, Body), AppError> {
    let mut conn = state.pool.acquire().await?;
    let row: Option<(Uuid, String, i64)> =
        sqlx::query_as("SELECT workspace_id, content_type, size FROM custom_emoji WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let (workspace, content_type, size) = row.ok_or(AppError::NotFound)?;
    let workspace = WorkspaceId::from_uuid(workspace);
    if workspaces::role_of(&mut conn, viewer, workspace)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    drop(conn);
    let file = state
        .objects
        .open(&id.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let headers = served_file_headers(&content_type, size, "inline")?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}

/// Does `workspace` have the custom emoji `name`?
pub(crate) async fn exists(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    name: &CustomEmojiName,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM custom_emoji WHERE workspace_id = $1 AND name = $2)",
    )
    .bind(workspace.as_uuid())
    .bind(name.as_str())
    .fetch_one(conn)
    .await?)
}

/// Tell `workspace`'s members its custom emoji changed. Best effort: the change is
/// already made, and clients fetch the list again after reconnecting anyway.
async fn announce(state: &AppState, workspace: WorkspaceId) {
    let members = match state.pool.acquire().await {
        Ok(mut conn) => workspaces::member_ids(&mut conn, workspace).await,
        Err(e) => Err(e.into()),
    };
    let members = match members {
        Ok(members) => members,
        Err(e) => {
            tracing::warn!(error = %e, %workspace, "announcing a custom emoji change failed");
            return;
        }
    };
    let frame = ServerFrame::EmojiChanged {
        workspace_id: workspace,
    };
    for user in members {
        state.hub.send_to_user(user, &frame);
    }
}
