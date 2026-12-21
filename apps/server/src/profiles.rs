//! Profiles (M1 slice 7b): display name, bio, picture and banner.
//!
//! A profile is visible to its owner and to people who share a workspace or a
//! conversation with them; anyone else gets 404, as for channels. Pictures and banners
//! pass the attachment screen and must come out as images. Changing your name or
//! picture is sent live (`user.updated`) to the people who can see you. The extras
//! (`profile_extras.v1`: status sentence, local time, here since, colour) are in
//! [`crate::profile_extras`]; a profile carries them only to apps that name the feature.

use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::{PgConnection, PgPool};
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{Bio, DisplayName, ProfileImageId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ProfileDto, UpdateProfileRequest, UserDto};

use crate::app::AppState;
use crate::attachments::{screen, served_file_headers};
use crate::error::AppError;
use crate::storage::{PutError, PutLimits};

/// Pictures and banners are small: a profile image is shown often, to many people.
pub const MAX_PROFILE_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// The two images a profile has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileImage {
    Avatar,
    Banner,
}

/// A user as everyone sees them; `bot` when they're an app's (`users.kind = 'bot'`).
pub fn user_dto(
    id: Uuid,
    username: String,
    display_name: String,
    avatar: Option<Uuid>,
    bot: bool,
) -> UserDto {
    UserDto {
        id: UserId::from_uuid(id),
        username,
        display_name,
        avatar: avatar.map(ProfileImageId::from_uuid),
        bot,
    }
}

/// The accounts with these ids that still exist.
pub async fn users_by_id(
    pool: &PgPool,
    ids: &[UserId],
) -> Result<std::collections::HashMap<UserId, UserDto>, AppError> {
    let ids: Vec<Uuid> = ids.iter().map(|u| u.as_uuid()).collect();
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT id, username, display_name, avatar_id, kind = 'bot' FROM users \
         WHERE id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, un, dn, av, bot)| (UserId::from_uuid(id), user_dto(id, un, dn, av, bot)))
        .collect())
}

/// Whom a profile is for: who reads it, and whether their app knows the extras.
#[derive(Debug, Clone, Copy)]
pub struct Viewer {
    pub user: UserId,
    /// Their app named `profile_extras.v1`.
    pub extras: bool,
}

/// `user`'s profile as `viewer` sees it, if they may.
pub async fn profile(pool: &PgPool, viewer: Viewer, user: UserId) -> Result<ProfileDto, AppError> {
    let mut conn = pool.acquire().await?;
    if !can_see(&mut conn, viewer.user, user).await? {
        return Err(AppError::NotFound);
    }
    load(&mut conn, user, viewer).await
}

/// Change your display name, bio and extras: what's given.
pub async fn update(
    state: &AppState,
    me: Viewer,
    req: UpdateProfileRequest,
) -> Result<ProfileDto, AppError> {
    let user = me.user;
    let now = time::OffsetDateTime::now_utc();
    let extras = crate::profile_extras::Change::parse(&req, now)?;
    let invalid = |e: String| AppError::InvalidRequest(e);
    let name = req
        .display_name
        .as_deref()
        .map(DisplayName::parse)
        .transpose()
        .map_err(|e| invalid(e.to_string()))?;
    let bio = req
        .bio
        .as_deref()
        .map(Bio::parse)
        .transpose()
        .map_err(|e| invalid(e.to_string()))?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE users SET display_name = coalesce($2, display_name), bio = coalesce($3, bio) \
         WHERE id = $1",
    )
    .bind(user.as_uuid())
    .bind(name.as_ref().map(DisplayName::as_str))
    .bind(bio.as_ref().map(Bio::as_str))
    .execute(&mut *tx)
    .await?;
    let chosen = extras.store(&mut tx, user, now).await?;
    let profile = load(&mut tx, user, me).await?;
    tx.commit().await?;
    let mut conn = state.pool.acquire().await?;
    if name.is_some() {
        announce(state, &mut conn, &profile.user).await?;
    }
    if let Some((chosen, rev)) = chosen {
        crate::presence::changed(state, &mut conn, user, chosen, rev).await?;
    }
    Ok(profile)
}

/// Set your picture or banner to the uploaded image; the one it replaces is deleted.
pub async fn set_image(
    state: &AppState,
    me: Viewer,
    which: ProfileImage,
    body: Body,
) -> Result<ProfileDto, AppError> {
    let id = ProfileImageId::new();
    let key = id.to_string();
    let limits = PutLimits {
        max_bytes: MAX_PROFILE_IMAGE_BYTES,
        idle: UPLOAD_IDLE,
    };
    let screened = state
        .objects
        .put(&key, body.into_data_stream(), limits, screen)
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
            "a profile picture or banner must be a PNG, JPEG, GIF or WebP image".into(),
        ));
    }
    // Stored: record it in a task of its own, so a client hanging up now can't leave
    // the file without a row.
    let state = state.clone();
    let content_type = screened.content_type;
    let size = i64::try_from(screened.size).map_err(|e| AppError::Internal(e.into()))?;
    tokio::spawn(async move {
        let recorded = replace_image(&state, me, which, Some((id, content_type, size))).await;
        if recorded.is_err() {
            let _ = state.objects.delete(&key).await;
        }
        recorded
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("recording a profile image: {e}")))?
}

/// Remove your picture or banner.
pub async fn remove_image(
    state: &AppState,
    me: Viewer,
    which: ProfileImage,
) -> Result<ProfileDto, AppError> {
    replace_image(state, me, which, None).await
}

/// Point `which` at `new` (or nothing), delete the image it pointed at, and announce a
/// changed picture.
async fn replace_image(
    state: &AppState,
    me: Viewer,
    which: ProfileImage,
    new: Option<(ProfileImageId, &'static str, i64)>,
) -> Result<ProfileDto, AppError> {
    let user = me.user;
    let mut tx = state.pool.begin().await?;
    if let Some((id, content_type, size)) = new {
        sqlx::query(
            "INSERT INTO profile_images (id, user_id, content_type, size) VALUES ($1, $2, $3, $4)",
        )
        .bind(id.as_uuid())
        .bind(user.as_uuid())
        .bind(content_type)
        .bind(size)
        .execute(&mut *tx)
        .await?;
    }
    let (select, update) = match which {
        ProfileImage::Avatar => (
            "SELECT avatar_id FROM users WHERE id = $1 FOR UPDATE",
            "UPDATE users SET avatar_id = $2 WHERE id = $1",
        ),
        ProfileImage::Banner => (
            "SELECT banner_id FROM users WHERE id = $1 FOR UPDATE",
            "UPDATE users SET banner_id = $2 WHERE id = $1",
        ),
    };
    let old: Option<Uuid> = sqlx::query_scalar(select)
        .bind(user.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(update)
        .bind(user.as_uuid())
        .bind(new.map(|(id, ..)| id.as_uuid()))
        .execute(&mut *tx)
        .await?;
    if let Some(old) = old {
        sqlx::query("DELETE FROM profile_images WHERE id = $1")
            .bind(old)
            .execute(&mut *tx)
            .await?;
    }
    let profile = load(&mut tx, user, me).await?;
    tx.commit().await?;
    if let Some(old) = old
        && let Err(e) = state.objects.delete(&old.to_string()).await
    {
        tracing::warn!(error = %e, image = %old, "deleting a replaced profile image failed");
    }
    if which == ProfileImage::Avatar {
        let mut conn = state.pool.acquire().await?;
        announce(state, &mut conn, &profile.user).await?;
    }
    Ok(profile)
}

/// A profile image's bytes, for people who can see its owner.
pub async fn download_image(
    state: &AppState,
    viewer: UserId,
    id: ProfileImageId,
) -> Result<(HeaderMap, Body), AppError> {
    let mut conn = state.pool.acquire().await?;
    let row: Option<(Uuid, String, i64)> =
        sqlx::query_as("SELECT user_id, content_type, size FROM profile_images WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let (owner, content_type, size) = row.ok_or(AppError::NotFound)?;
    if !can_see(&mut conn, viewer, UserId::from_uuid(owner)).await? {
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

/// `user`'s profile as `viewer` sees it (they may: checked before).
async fn load(
    conn: &mut PgConnection,
    user: UserId,
    viewer: Viewer,
) -> Result<ProfileDto, AppError> {
    let (id, username, display_name, avatar, bio, banner, bot): (
        Uuid,
        String,
        String,
        Option<Uuid>,
        String,
        Option<Uuid>,
        bool,
    ) = sqlx::query_as(
        "SELECT id, username, display_name, avatar_id, bio, banner_id, kind = 'bot' \
         FROM users WHERE id = $1",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(AppError::NotFound)?;
    let mut profile = ProfileDto {
        bio,
        banner: banner.map(ProfileImageId::from_uuid),
        ..ProfileDto::default_for(user_dto(id, username, display_name, avatar, bot))
    };
    if viewer.extras {
        let own = viewer.user == user;
        let stored = crate::profile_extras::Stored::read(conn, user).await?;
        stored.fill(&mut profile, own, time::OffsetDateTime::now_utc());
        // A block either way hides what presence would show: the sentence, and where
        // in the day they are (presence.rs). Who they are still shows.
        if !own && crate::blocks::any_between(conn, viewer.user, &[user.as_uuid()]).await? {
            profile.status_text = None;
            profile.utc_offset_minutes = None;
        }
    }
    Ok(profile)
}

/// [`can_see`] as SQL: may the viewer bound at `$v` know the user bound at `$u` exists?
/// A macro so every query stays a `&'static str` literal (sqlx `SqlSafeStr`).
macro_rules! visible {
    ($v:literal, $u:literal) => {
        concat!(
            "(", $v, " = ", $u,
            " OR EXISTS (SELECT 1 FROM memberships va JOIN memberships vb ON vb.workspace_id = va.workspace_id \
               WHERE va.user_id = ", $v, " AND vb.user_id = ", $u, ")",
            " OR EXISTS (SELECT 1 FROM channel_members va JOIN channel_members vb ON vb.channel_id = va.channel_id \
               WHERE va.user_id = ", $v, " AND vb.user_id = ", $u, " AND vb.request IS NULL)",
            " OR EXISTS (SELECT 1 FROM friend_requests vr WHERE vr.from_id = ", $u, " AND vr.to_id = ", $v,
            " AND vr.state = 'pending' AND ", crate::friends::live_request!("vr"), ")",
            " OR ", crate::friends::friends!($v, $u), ")"
        )
    };
}
pub(crate) use visible;

/// May `viewer` know `user` exists? Themselves, someone they share a workspace or a
/// conversation with, their friend (with no block between them), or someone who has a
/// friend request waiting on them. A conversation counts once `user` is in it, not while
/// it waits on them as a request: someone deciding sees who asks, but strangers in a
/// group don't see them until they accept. A friend request works the same way: its
/// recipient sees who asks (to decide, block or report them), its sender doesn't see the
/// recipient.
pub(crate) async fn can_see(
    conn: &mut PgConnection,
    viewer: UserId,
    user: UserId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(concat!("SELECT ", visible!("$1", "$2")))
        .bind(viewer.as_uuid())
        .bind(user.as_uuid())
        .fetch_one(&mut *conn)
        .await?)
}

/// Send `user`'s new look to everyone who can see them, themselves included.
async fn announce(
    state: &AppState,
    conn: &mut PgConnection,
    user: &UserDto,
) -> Result<(), AppError> {
    let sharers = crate::presence::sharers(conn, user.id).await?;
    let frame = ServerFrame::UserUpdated { user: user.clone() };
    for sharer in sharers.into_iter().chain([user.id]) {
        state.hub.send_to_user(sharer, &frame);
    }
    Ok(())
}
