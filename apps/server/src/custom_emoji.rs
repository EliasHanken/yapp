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
use crate::attachments::{screen_image, served_file_headers};
use crate::error::AppError;
use crate::storage::PutLimits;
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
    let received = state
        .objects
        .receive(&key, image.into_data_stream(), limits, |path, size| {
            screen_image(path, size, "a custom emoji")
        })
        .await?;
    let state = state.clone();
    received
        .keep(move |(screened, _)| async move {
            let size = i64::try_from(screened.size).map_err(|e| AppError::Internal(e.into()))?;
            let content_type = screened.content_type;
            record(&state, actor, workspace, id, &name, content_type, size).await
        })
        .await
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
    standing::take_turn(&mut tx, actor, workspace, Power::ManageEmoji).await?;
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

/// Remove the custom emoji `id` from `workspace`: your own, or that of someone below you;
/// whoever manages the workspace, any.
pub async fn remove(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    id: CustomEmojiId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let standing = standing::take_turn(&mut tx, actor, workspace, Power::ManageEmoji).await?;
    let removed: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "DELETE FROM custom_emoji WHERE id = $1 AND workspace_id = $2 \
         RETURNING name, created_by",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (name, maker) = removed.ok_or(AppError::NotFound)?;
    let maker = maker.map(UserId::from_uuid);
    standing::ensure_may_tidy(&mut tx, workspace, (actor, &standing), maker).await?;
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
