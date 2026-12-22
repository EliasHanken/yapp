//! Stickers (M1.5 slice 5). A workspace's stickers are kept by its owner and admins and
//! seen by its members; your own are seen only by you. Sending one copies its image into
//! an unsent attachment of yours in the channel, marked as a sticker: from there it is a
//! file like any other (who may read it, how long it stays, sending it). Anyone who
//! can't see a sticker, or use it where they asked, gets 404.

use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::PgConnection;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{
    AttachmentId, ChannelId, MAX_PERSONAL_STICKERS, MAX_STICKER_BYTES, MAX_STICKERS_PER_WORKSPACE,
    Power, StickerId, StickerName, UserId, WorkspaceId, clean_file_name,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AttachmentDto, AuditAction, ImageInfo, StickerDto};

use crate::app::AppState;
use crate::attachments::{record_upload, screen, served_file_headers};
use crate::error::AppError;
use crate::storage::{PutError, PutLimits};
use crate::{authz, moderation, standing, workspaces};

const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// Whose stickers: a workspace's, or the signed-in person's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collection {
    Workspace(WorkspaceId),
    Mine,
}

type Row = (Uuid, String, Option<Uuid>, i32, i32);

fn dto((id, name, workspace, width, height): Row) -> Result<StickerDto, AppError> {
    Ok(StickerDto {
        id: StickerId::from_uuid(id),
        name: StickerName::parse(&name)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("stored sticker name: {e}")))?,
        workspace_id: workspace.map(WorkspaceId::from_uuid),
        image: ImageInfo {
            width: u32::try_from(width).map_err(|e| AppError::Internal(e.into()))?,
            height: u32::try_from(height).map_err(|e| AppError::Internal(e.into()))?,
        },
    })
}

/// `user` may see `collection`: a member of the workspace, or its owner.
async fn ensure_member(
    db: &mut PgConnection,
    user: UserId,
    collection: Collection,
) -> Result<(), AppError> {
    match collection {
        Collection::Workspace(ws) if workspaces::role_of(db, user, ws).await?.is_none() => {
            Err(AppError::NotFound)
        }
        _ => Ok(()),
    }
}

/// `user` may change `collection`: the workspace's owner or an admin, or its owner.
async fn ensure_keeper(
    db: &mut PgConnection,
    user: UserId,
    collection: Collection,
) -> Result<(), AppError> {
    match collection {
        Collection::Workspace(ws) => standing::ensure_may(db, user, ws, Power::ManageEmoji)
            .await
            .map(drop),
        Collection::Mine => Ok(()),
    }
}

/// The stickers in `collection`, oldest first.
pub async fn list(
    state: &AppState,
    user: UserId,
    collection: Collection,
) -> Result<Vec<StickerDto>, AppError> {
    let mut conn = state.pool.acquire().await?;
    ensure_member(&mut conn, user, collection).await?;
    let (sql, owner) = match collection {
        Collection::Workspace(ws) => (
            "SELECT id, name, workspace_id, width, height FROM stickers \
             WHERE workspace_id = $1 ORDER BY created_at, id",
            ws.as_uuid(),
        ),
        Collection::Mine => (
            "SELECT id, name, workspace_id, width, height FROM stickers \
             WHERE owner_id = $1 ORDER BY created_at, id",
            user.as_uuid(),
        ),
    };
    let rows: Vec<Row> = sqlx::query_as(sql)
        .bind(owner)
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter().map(dto).collect()
}

/// Add `image` to `collection` as `name`.
pub async fn add(
    state: &AppState,
    user: UserId,
    collection: Collection,
    name: &str,
    image: Body,
) -> Result<StickerDto, AppError> {
    let name = StickerName::parse(name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    {
        let mut conn = state.pool.acquire().await?;
        ensure_keeper(&mut conn, user, collection).await?;
    }
    let id = StickerId::new();
    let key = id.to_string();
    let limits = PutLimits {
        max_bytes: MAX_STICKER_BYTES,
        idle: UPLOAD_IDLE,
    };
    let screened = state
        .objects
        .put(&key, image.into_data_stream(), limits, screen)
        .await
        .map_err(put_error)?;
    let Some(image) = screened.image else {
        let _ = state.objects.delete(&key).await;
        return Err(AppError::InvalidRequest(
            "a sticker must be a PNG, JPEG, GIF or WebP image".into(),
        ));
    };
    // Stored: record it in a task of its own, so a client hanging up now can't leave
    // the file without a row.
    let state = state.clone();
    let size = screened.size;
    let content_type = screened.content_type;
    tokio::spawn(async move {
        let recorded = record(
            &state,
            user,
            collection,
            id,
            &name,
            content_type,
            size,
            image,
        )
        .await;
        match &recorded {
            Ok(_) => announce(&state, user, collection).await,
            Err(_) => {
                let _ = state.objects.delete(&key).await;
            }
        }
        recorded
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("recording a sticker: {e}")))?
}

fn put_error(e: PutError) -> AppError {
    match e {
        PutError::TooLarge { .. } => AppError::PayloadTooLarge,
        PutError::Idle => AppError::InvalidRequest("the upload stalled".into()),
        PutError::Body(why) => AppError::InvalidRequest(why),
        PutError::Io(e) => AppError::Internal(e.into()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn record(
    state: &AppState,
    user: UserId,
    collection: Collection,
    id: StickerId,
    name: &StickerName,
    content_type: &str,
    size: u64,
    image: ImageInfo,
) -> Result<StickerDto, AppError> {
    let size = i64::try_from(size).map_err(|e| AppError::Internal(e.into()))?;
    let mut tx = state.pool.begin().await?;
    ensure_keeper(&mut tx, user, collection).await?;
    // One add at a time per collection, so its cap holds.
    let (lock, count, cap, workspace, owner) = match collection {
        Collection::Workspace(ws) => (
            "SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
            "SELECT count(*) FROM stickers WHERE workspace_id = $1",
            MAX_STICKERS_PER_WORKSPACE,
            Some(ws.as_uuid()),
            None,
        ),
        Collection::Mine => (
            "SELECT 1 FROM users WHERE id = $1 FOR UPDATE",
            "SELECT count(*) FROM stickers WHERE owner_id = $1",
            MAX_PERSONAL_STICKERS,
            None,
            Some(user.as_uuid()),
        ),
    };
    let key = workspace.or(owner).unwrap_or_default();
    sqlx::query(lock).bind(key).execute(&mut *tx).await?;
    let held: i64 = sqlx::query_scalar(count)
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
    if held >= cap as i64 {
        return Err(AppError::InvalidRequest(format!(
            "there can be at most {cap} stickers here"
        )));
    }
    sqlx::query(
        "INSERT INTO stickers (id, workspace_id, owner_id, name, content_type, size, width, \
         height, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id.as_uuid())
    .bind(workspace)
    .bind(owner)
    .bind(name.as_str())
    .bind(content_type)
    .bind(size)
    .bind(image.width as i32)
    .bind(image.height as i32)
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    if let Collection::Workspace(ws) = collection {
        moderation::record(
            &mut tx,
            ws,
            user,
            AuditAction::StickerAdded,
            None,
            name.as_str(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StickerDto {
        id,
        name: name.clone(),
        workspace_id: workspace.map(WorkspaceId::from_uuid),
        image,
    })
}

/// Remove the sticker `id` from `collection`. Stickers already sent stay: they're
/// attachments now.
pub async fn remove(
    state: &AppState,
    user: UserId,
    collection: Collection,
    id: StickerId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    ensure_keeper(&mut tx, user, collection).await?;
    let (sql, key) = match collection {
        Collection::Workspace(ws) => (
            "DELETE FROM stickers WHERE id = $1 AND workspace_id = $2 RETURNING name",
            ws.as_uuid(),
        ),
        Collection::Mine => (
            "DELETE FROM stickers WHERE id = $1 AND owner_id = $2 RETURNING name",
            user.as_uuid(),
        ),
    };
    let name: Option<String> = sqlx::query_scalar(sql)
        .bind(id.as_uuid())
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
    let name = name.ok_or(AppError::NotFound)?;
    if let Collection::Workspace(ws) = collection {
        moderation::record(&mut tx, ws, user, AuditAction::StickerRemoved, None, &name).await?;
    }
    tx.commit().await?;
    announce(state, user, collection).await;
    if let Err(e) = state.objects.delete(&id.to_string()).await {
        tracing::warn!(error = %e, sticker = %id, "deleting a removed sticker's image failed");
    }
    Ok(())
}

/// Tell whoever sees `collection` that it changed: a workspace's members, or `user`'s
/// own devices. Best effort: the change is made, and clients fetch again after
/// reconnecting anyway.
async fn announce(state: &AppState, user: UserId, collection: Collection) {
    let (workspace_id, users) = match collection {
        Collection::Mine => (None, vec![user]),
        Collection::Workspace(ws) => {
            let members = match state.pool.acquire().await {
                Ok(mut conn) => workspaces::member_ids(&mut conn, ws).await,
                Err(e) => Err(e.into()),
            };
            match members {
                Ok(members) => (Some(ws), members),
                Err(e) => {
                    tracing::warn!(error = %e, workspace = %ws, "announcing a sticker change failed");
                    return;
                }
            }
        }
    };
    let frame = ServerFrame::StickersChanged { workspace_id };
    for user in users {
        state.hub.send_to_user(user, &frame);
    }
}

/// A sticker's stored details.
#[derive(sqlx::FromRow)]
struct Stored {
    name: String,
    content_type: String,
    size: i64,
    workspace_id: Option<Uuid>,
    owner_id: Option<Uuid>,
}

/// The sticker `id` as `user` may see it: a member of its workspace, or its owner.
/// Anything they can't see is `NotFound`.
async fn visible(db: &mut PgConnection, user: UserId, id: StickerId) -> Result<Stored, AppError> {
    let stored: Stored = sqlx::query_as(
        "SELECT name, content_type, size, workspace_id, owner_id FROM stickers WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_optional(&mut *db)
    .await?
    .ok_or(AppError::NotFound)?;
    let sees = match (stored.workspace_id, stored.owner_id) {
        (Some(ws), _) => workspaces::role_of(db, user, WorkspaceId::from_uuid(ws))
            .await?
            .is_some(),
        (None, Some(owner)) => owner == user.as_uuid(),
        (None, None) => false,
    };
    match sees {
        true => Ok(stored),
        false => Err(AppError::NotFound),
    }
}

/// A sticker's image, for those who may see it.
pub async fn image(
    state: &AppState,
    user: UserId,
    id: StickerId,
) -> Result<(HeaderMap, Body), AppError> {
    let stored = {
        let mut conn = state.pool.acquire().await?;
        visible(&mut conn, user, id).await?
    };
    let file = state
        .objects
        .open(&id.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let headers = served_file_headers(&stored.content_type, stored.size, "inline")?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}

/// Make the sticker `id` an unsent attachment of `user`'s in `channel`, to send: your
/// own anywhere you can post, a workspace's in its own channels.
pub async fn attach(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
    id: StickerId,
) -> Result<AttachmentDto, AppError> {
    let (name, content_type) = {
        let mut conn = state.pool.acquire().await?;
        if !authz::can_post(&mut conn, user, channel).await? {
            return Err(AppError::NotFound);
        }
        let stored = visible(&mut conn, user, id).await?;
        if let Some(ws) = stored.workspace_id {
            let here: Option<Uuid> =
                sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
                    .bind(channel.as_uuid())
                    .fetch_one(&mut *conn)
                    .await?;
            if here != Some(ws) {
                return Err(AppError::NotFound);
            }
        }
        (stored.name, stored.content_type)
    };
    let extension = content_type.strip_prefix("image/").unwrap_or("img");
    let file_name = clean_file_name(&format!("{name}.{extension}"));
    copy_sticker(state, &id.to_string(), channel, user, file_name).await
}

/// Copy the sticker image stored as `key` into a new unsent attachment of `user`'s in
/// `channel`, named `file_name`: one sent from a collection, or a forwarded one.
pub(crate) async fn copy_sticker(
    state: &AppState,
    key: &str,
    channel: ChannelId,
    user: UserId,
    file_name: String,
) -> Result<AttachmentDto, AppError> {
    let file = state
        .objects
        .open(key)
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let attachment = AttachmentId::new();
    let limits = PutLimits {
        max_bytes: MAX_STICKER_BYTES,
        idle: UPLOAD_IDLE,
    };
    // Copied through the screen again, so the attachment's type is decided as for any.
    let screened = state
        .objects
        .put(
            &attachment.to_string(),
            ReaderStream::new(file),
            limits,
            screen,
        )
        .await
        .map_err(put_error)?;
    let state = state.clone();
    tokio::spawn(record_upload(
        state, attachment, channel, user, file_name, screened, true,
    ))
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("recording a sticker attachment: {e}")))?
}
