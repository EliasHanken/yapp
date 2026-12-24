//! The soundboard (`soundboard.v1`, docs/plans/2026-12-22-soundboard.md): a workspace's
//! sounds, and playing one in its voice rooms ([`playing`]).
//!
//! Whoever may add emoji adds sounds, and renames and removes their own and those of people
//! below them; whoever manages the workspace, any. The workspace's members list and fetch them, and anyone else gets 404, as for the
//! workspace. Each change is audited and sent live (`sounds.changed`).
//!
//! An upload is one mono Ogg Opus stream of a few seconds, read by the server itself
//! ([`crate::opus_files`]). Files in other formats are the app's to turn into that. How
//! loud it is the server can't tell without a codec, so each listener's app sees to it.

pub mod http;
mod playing;

use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::{PgConnection, PgPool};
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{
    MAX_SOUNDS_PER_WORKSPACE, Power, ReactionEmoji, SoundId, SoundName, UserId, WorkspaceId,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::soundboard::{LONGEST, MAX_BYTES, SoundDto};

use crate::app::AppState;
use crate::attachments::{OCTET_STREAM, served_file_headers};
use crate::error::AppError;
use crate::hub::Audience;
use crate::opus_files::length_ms;
use crate::storage::PutLimits;
use crate::{moderation, standing, workspaces};

const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// What a sound is called and found by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    name: SoundName,
    emoji: Option<ReactionEmoji>,
}

impl Label {
    /// Only a standard emoji: a custom one can go away on its own.
    pub fn new(name: SoundName, emoji: Option<ReactionEmoji>) -> Result<Label, AppError> {
        if emoji.as_ref().is_some_and(|e| e.custom_name().is_some()) {
            return Err(AppError::InvalidRequest(
                "a sound's emoji is one of the standard ones".into(),
            ));
        }
        Ok(Label { name, emoji })
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    emoji: Option<String>,
    duration_ms: i32,
    created_by: Option<Uuid>,
}

impl TryFrom<Row> for SoundDto {
    type Error = AppError;

    fn try_from(row: Row) -> Result<SoundDto, AppError> {
        let odd = |what: &str| AppError::Internal(anyhow::anyhow!("stored sound: {what}"));
        let emoji = row.emoji.as_deref().map(ReactionEmoji::parse).transpose();
        Ok(SoundDto {
            id: SoundId::from_uuid(row.id),
            workspace_id: WorkspaceId::from_uuid(row.workspace_id),
            name: SoundName::parse(&row.name).map_err(|e| odd(&e.to_string()))?,
            emoji: emoji.map_err(|e| odd(&e.to_string()))?,
            duration_ms: u32::try_from(row.duration_ms).map_err(|e| odd(&e.to_string()))?,
            created_by: row.created_by.map(UserId::from_uuid),
        })
    }
}

async fn ensure_member(
    conn: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let role = workspaces::role_of(conn, user, workspace).await?;
    role.map(drop).ok_or(AppError::NotFound)
}

/// The sounds of `workspace`, oldest first, for its members.
pub async fn list(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<SoundDto>, AppError> {
    let mut conn = pool.acquire().await?;
    ensure_member(&mut conn, viewer, workspace).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, workspace_id, name, emoji, duration_ms, created_by FROM sounds \
         WHERE workspace_id = $1 ORDER BY created_at, id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(SoundDto::try_from).collect()
}

/// Add `file` to `workspace`'s sounds.
pub async fn add(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    label: Label,
    file: Body,
) -> Result<SoundDto, AppError> {
    // Before taking the upload: members and strangers send nothing to storage.
    standing::ensure_may(
        &mut *state.pool.acquire().await?,
        actor,
        workspace,
        Power::ManageEmoji,
    )
    .await?;
    let id = SoundId::new();
    let limits = PutLimits {
        max_bytes: MAX_BYTES,
        idle: UPLOAD_IDLE,
    };
    let received = state
        .objects
        .receive(
            &id.to_string(),
            file.into_data_stream(),
            limits,
            |path, size| async move {
                let length = length_ms(path, LONGEST, "that can't be a sound here").await?;
                Ok::<_, AppError>((size, length))
            },
        )
        .await?;
    let state = state.clone();
    received
        .keep(move |(size, duration_ms)| async move {
            let sound = SoundDto {
                id,
                workspace_id: workspace,
                name: label.name,
                emoji: label.emoji,
                duration_ms,
                created_by: Some(actor),
            };
            record(&state.pool, actor, &sound, size).await?;
            // Recorded: from here nothing may fail, or the file would be deleted again.
            announce(&state, workspace).await;
            Ok(sound)
        })
        .await
}

/// Keep `sound`, a file of `size` bytes, as `actor` adds it.
async fn record(pool: &PgPool, actor: UserId, sound: &SoundDto, size: u64) -> Result<(), AppError> {
    let internal = |e: std::num::TryFromIntError| AppError::Internal(e.into());
    let size = i64::try_from(size).map_err(internal)?;
    let duration_ms = i32::try_from(sound.duration_ms).map_err(internal)?;
    let workspace = sound.workspace_id;
    let mut tx = pool.begin().await?;
    // Still allowed now, and one add at a time per workspace so the cap holds.
    standing::take_turn(&mut tx, actor, workspace, Power::ManageEmoji).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sounds WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_SOUNDS_PER_WORKSPACE as i64 {
        return Err(AppError::InvalidRequest(format!(
            "a workspace has at most {MAX_SOUNDS_PER_WORKSPACE} sounds"
        )));
    }
    sqlx::query(
        "INSERT INTO sounds (id, workspace_id, name, emoji, size, duration_ms, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(sound.id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(sound.name.as_str())
    .bind(sound.emoji.as_ref().map(ReactionEmoji::as_str))
    .bind(size)
    .bind(duration_ms)
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        workspace,
        actor,
        AuditAction::SoundAdded,
        sound.name.as_str(),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn audit(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    action: AuditAction,
    detail: &str,
) -> Result<(), AppError> {
    moderation::record(tx, workspace, actor, action, None, detail).await
}

/// [`standing::take_turn`] for whoever may change sounds that are there: those who add them,
/// and whoever manages the workspace.
async fn take_turn(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<standing::Standing, AppError> {
    match standing::take_turn(&mut *tx, actor, workspace, Power::ManageSettings).await {
        Err(AppError::Forbidden) => {
            standing::take_turn(tx, actor, workspace, Power::ManageEmoji).await
        }
        turn => turn,
    }
}

/// Call the sound `id` of `workspace` something else, for whoever may [`remove`] it.
pub async fn edit(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    id: SoundId,
    label: Label,
) -> Result<SoundDto, AppError> {
    let mut tx = state.pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let before: Option<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT name, created_by FROM sounds WHERE id = $1 AND workspace_id = $2")
            .bind(id.as_uuid())
            .bind(workspace.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let (before, maker) = before.ok_or(AppError::NotFound)?;
    let maker = maker.map(UserId::from_uuid);
    standing::ensure_may_tidy(&mut tx, workspace, (actor, &standing), maker).await?;
    let row: Row = sqlx::query_as(
        "UPDATE sounds SET name = $2, emoji = $3 WHERE id = $1 \
         RETURNING id, workspace_id, name, emoji, duration_ms, created_by",
    )
    .bind(id.as_uuid())
    .bind(label.name.as_str())
    .bind(label.emoji.as_ref().map(ReactionEmoji::as_str))
    .fetch_one(&mut *tx)
    .await?;
    if before != label.name.as_str() {
        let detail = format!("{before} to {}", label.name);
        audit(
            &mut tx,
            workspace,
            actor,
            AuditAction::SoundRenamed,
            &detail,
        )
        .await?;
    }
    tx.commit().await?;
    announce(state, workspace).await;
    row.try_into()
}

/// Remove the sound `id` from `workspace`: your own, or that of someone below you; whoever
/// manages the workspace, any.
pub async fn remove(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    id: SoundId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let removed: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "DELETE FROM sounds WHERE id = $1 AND workspace_id = $2 RETURNING name, created_by",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (name, maker) = removed.ok_or(AppError::NotFound)?;
    let maker = maker.map(UserId::from_uuid);
    // Refused, the transaction is dropped and the sound stays.
    standing::ensure_may_tidy(&mut tx, workspace, (actor, &standing), maker).await?;
    audit(&mut tx, workspace, actor, AuditAction::SoundRemoved, &name).await?;
    tx.commit().await?;
    if let Err(e) = state.objects.delete(&id.to_string()).await {
        tracing::warn!(error = %e, sound = %id, "deleting a removed sound's file failed");
    }
    announce(state, workspace).await;
    Ok(())
}

/// A sound's file, for its workspace's members.
pub async fn file(
    state: &AppState,
    viewer: UserId,
    id: SoundId,
) -> Result<(HeaderMap, Body), AppError> {
    let mut conn = state.pool.acquire().await?;
    let row: Option<(Uuid, i64)> =
        sqlx::query_as("SELECT workspace_id, size FROM sounds WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let (workspace, size) = row.ok_or(AppError::NotFound)?;
    ensure_member(&mut conn, viewer, WorkspaceId::from_uuid(workspace)).await?;
    drop(conn);
    let file = state
        .objects
        .open(&id.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let headers = served_file_headers(OCTET_STREAM, size, "attachment")?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}

/// Let sounds be played in `workspace`'s voice rooms, or not. Returns whom to tell: the
/// members, or nobody when it was so already.
pub async fn switch(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    enabled: bool,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageSettings).await?;
    let changed =
        sqlx::query("UPDATE workspaces SET soundboard = $2 WHERE id = $1 AND soundboard <> $2")
            .bind(workspace.as_uuid())
            .bind(enabled)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
    if !changed {
        return Ok(Vec::new());
    }
    let detail = if enabled { "on" } else { "off" };
    audit(
        &mut tx,
        workspace,
        actor,
        AuditAction::SoundboardChanged,
        detail,
    )
    .await?;
    let members = workspaces::member_ids(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(members)
}

/// Tell `workspace`'s members its sounds changed. Best effort: the change is already
/// made, and apps read the list again after reconnecting anyway.
async fn announce(state: &AppState, workspace: WorkspaceId) {
    let members = match state.pool.acquire().await {
        Ok(mut conn) => workspaces::member_ids(&mut conn, workspace).await,
        Err(e) => Err(e.into()),
    };
    let members = match members {
        Ok(members) => members,
        Err(e) => {
            tracing::warn!(error = %e, %workspace, "announcing a change of sounds failed");
            return;
        }
    };
    let frame = ServerFrame::SoundsChanged {
        workspace_id: workspace,
    };
    for user in members {
        let to = Audience::Soundboard;
        state.hub.send_to_user_as(user, &frame, to);
    }
}
