//! The pictures of workspaces' looks: small, still, and of exactly the size they're shown
//! at, so nobody's app has much to load. One is sent before the look that shows it is
//! saved, and is gone with the last look that shows it.

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::{PgConnection, PgPool};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{
    BANNER_HEIGHT, BANNER_WIDTH, ICON_SIDE, LAST_LOOK_DAYS, LookPictureId, MAX_BANNER_BYTES,
    MAX_ICON_BYTES, Power, UserId, WorkspaceId,
};
use yapp_protocol::look::{BannerDto, IconDto, LookDto, LookPictureDto};

use super::State;
use crate::app::AppState;
use crate::error::AppError;
use crate::storage::ObjectStore;
use crate::{invites, pictures, standing, workspaces};

/// How long a picture no look shows is kept from when it was sent.
const UNUSED_KEPT: Duration = Duration::HOUR;

/// Most pictures one person sent for a workspace that no look shows.
const MAX_UNUSED: i64 = 20;

/// Whether the picture `p` is wanted: a look shows it, or one that was reported did and
/// whoever judges the report has to see it.
macro_rules! wanted {
    () => {
        "(EXISTS (SELECT 1 FROM workspace_looks l WHERE p.id IN (l.icon_picture, l.banner_picture)) \
         OR EXISTS (SELECT 1 FROM reports r JOIN report_looks s ON s.report_id = r.id \
             WHERE r.look_of = p.workspace_id AND r.status = 'open' \
             AND p.id::text IN (s.look #>> '{icon,picture}', s.look #>> '{banner,picture}')))"
    };
}

/// How often [`sweep`] runs.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Where a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Icon,
    Banner,
}

impl Place {
    fn as_str(self) -> &'static str {
        match self {
            Place::Icon => "icon",
            Place::Banner => "banner",
        }
    }

    fn max_bytes(self) -> u64 {
        match self {
            Place::Icon => MAX_ICON_BYTES,
            Place::Banner => MAX_BANNER_BYTES,
        }
    }

    fn size(self) -> (u32, u32) {
        match self {
            Place::Icon => (ICON_SIDE, ICON_SIDE),
            Place::Banner => (BANNER_WIDTH, BANNER_HEIGHT),
        }
    }

    fn needed(self) -> &'static str {
        match self {
            Place::Icon => "a workspace's icon",
            Place::Banner => "a workspace's banner",
        }
    }
}

/// `workspace` takes a picture for its look from `actor` now.
async fn ensure_room(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    if State::read(&mut *conn, workspace).await?.look_locked {
        return Err(AppError::Forbidden);
    }
    let unused: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM look_pictures p \
         WHERE p.workspace_id = $1 AND p.sent_by = $2 AND NOT ",
        wanted!(),
    ))
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .fetch_one(conn)
    .await?;
    if unused >= MAX_UNUSED {
        return Err(AppError::InvalidRequest(
            "too many pictures were sent and not used: try again in an hour".into(),
        ));
    }
    Ok(())
}

/// Take in `body` as a picture for `workspace`'s look, from `actor`.
pub(super) async fn take_in(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    place: Place,
    body: Body,
) -> Result<LookPictureDto, AppError> {
    {
        // Before taking it in: those who may not send nothing to storage.
        let mut conn = state.pool.acquire().await?;
        standing::ensure_may(&mut conn, actor, workspace, Power::ChangeLook).await?;
        ensure_room(&mut conn, actor, workspace).await?;
    }
    let id = LookPictureId::new();
    let (key, needed) = (id.to_string(), place.needed());
    let received = pictures::take_in(state, actor, &key, body, place.max_bytes(), needed).await?;
    let (screened, image) = received.screened();
    if !screened.still {
        return Err(AppError::InvalidRequest(format!(
            "{needed} must be a still picture"
        )));
    }
    let (width, height) = place.size();
    if (image.width, image.height) != (width, height) {
        return Err(AppError::InvalidRequest(format!(
            "{needed} must be {width} × {height} pixels"
        )));
    }
    let pool = state.pool.clone();
    received
        .keep(move |(screened, _)| async move {
            let size = i64::try_from(screened.size).map_err(|e| AppError::Internal(e.into()))?;
            let mut tx = pool.begin().await?;
            standing::take_turn(&mut tx, actor, workspace, Power::ChangeLook).await?;
            ensure_room(&mut tx, actor, workspace).await?;
            sqlx::query(
                "INSERT INTO look_pictures (id, workspace_id, place, content_type, size, sent_by) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(id.as_uuid())
            .bind(workspace.as_uuid())
            .bind(place.as_str())
            .bind(screened.content_type)
            .bind(size)
            .bind(actor.as_uuid())
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(LookPictureDto { id })
        })
        .await
}

/// The pictures `look` shows were sent for `workspace`, each for its place, and stay until
/// `tx` ends.
pub(super) async fn ensure_sent(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    look: &LookDto,
) -> Result<(), AppError> {
    let icon = match look.icon {
        IconDto::Picture { picture } => Some((picture, Place::Icon)),
        _ => None,
    };
    let banner = match look.banner {
        BannerDto::Picture { picture } => Some((picture, Place::Banner)),
        _ => None,
    };
    for (picture, place) in icon.into_iter().chain(banner) {
        let sent: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM look_pictures \
             WHERE id = $1 AND workspace_id = $2 AND place = $3 FOR SHARE",
        )
        .bind(picture.as_uuid())
        .bind(workspace.as_uuid())
        .bind(place.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        if sent.is_none() {
            return Err(AppError::InvalidRequest(format!(
                "the picture for {} isn't here any more: send it again",
                place.needed()
            )));
        }
    }
    Ok(())
}

/// Forget `dropped`, pictures of a look of `workspace` that's gone, unless they're still
/// [`wanted`]. Returns those forgotten, whose files can go once `tx` is committed.
pub(super) async fn forget_unused(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    dropped: &[Uuid],
) -> Result<Vec<LookPictureId>, AppError> {
    let unused: Vec<Uuid> = sqlx::query_scalar(concat!(
        "DELETE FROM look_pictures p WHERE p.workspace_id = $1 AND p.id = ANY($2) AND NOT ",
        wanted!(),
        " RETURNING p.id",
    ))
    .bind(workspace.as_uuid())
    .bind(dropped)
    .fetch_all(tx)
    .await?;
    Ok(unused.into_iter().map(LookPictureId::from_uuid).collect())
}

/// Delete the files of `pictures`, which nothing names any more. Returns those still there.
pub(crate) async fn delete_files(
    objects: &ObjectStore,
    pictures: &[LookPictureId],
) -> Vec<LookPictureId> {
    let mut left = Vec::new();
    for picture in pictures {
        if let Err(e) = objects.delete(&picture.to_string()).await {
            tracing::warn!(error = %e, %picture, "deleting an unused look's picture failed");
            left.push(*picture);
        }
    }
    left
}

/// The workspace of picture `id`, and its file's kind and size.
async fn kept(conn: &mut PgConnection, id: LookPictureId) -> Result<(Uuid, String, i64), AppError> {
    sqlx::query_as("SELECT workspace_id, content_type, size FROM look_pictures WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_optional(conn)
        .await?
        .ok_or(AppError::NotFound)
}

/// The picture on an icon, for whoever holds an invite that says it's `id`.
pub(crate) async fn send_to_invited(
    state: &AppState,
    id: LookPictureId,
) -> Result<(HeaderMap, Body), AppError> {
    let (_, content_type, size) = kept(&mut *state.pool.acquire().await?, id).await?;
    pictures::send(state, &id.to_string(), &content_type, size).await
}

/// A picture for `viewer`: a member of its workspace, or an admin of the server while a
/// report about its look is open.
pub(super) async fn send(
    state: &AppState,
    viewer: UserId,
    id: LookPictureId,
) -> Result<(HeaderMap, Body), AppError> {
    let mut conn = state.pool.acquire().await?;
    let (workspace, content_type, size) = kept(&mut conn, id).await?;
    let member = workspaces::role_of(&mut conn, viewer, WorkspaceId::from_uuid(workspace)).await?;
    if member.is_none() {
        let reported: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM reports WHERE look_of = $1 AND status = 'open')",
        )
        .bind(workspace)
        .fetch_one(&mut *conn)
        .await?;
        drop(conn);
        if !reported || !invites::is_instance_admin(&state.pool, viewer).await? {
            return Err(AppError::NotFound);
        }
    }
    pictures::send(state, &id.to_string(), &content_type, size).await
}

/// Forget looks that can't be put back any more by `now`, then every picture that isn't
/// [`wanted`], sent more than an hour before. Returns those pictures, whose files can go.
pub async fn sweep(pool: &PgPool, now: OffsetDateTime) -> Result<Vec<LookPictureId>, AppError> {
    sqlx::query(
        "DELETE FROM workspace_looks last USING workspace_looks now \
         WHERE last.is_last AND NOT now.is_last AND now.workspace_id = last.workspace_id \
         AND now.changed_at <= $1",
    )
    .bind(now - Duration::days(LAST_LOOK_DAYS))
    .execute(pool)
    .await?;
    let unused: Vec<Uuid> = sqlx::query_scalar(concat!(
        "DELETE FROM look_pictures p WHERE p.created_at <= $1 AND NOT ",
        wanted!(),
        " RETURNING p.id",
    ))
    .bind(now - UNUSED_KEPT)
    .fetch_all(pool)
    .await?;
    Ok(unused.into_iter().map(LookPictureId::from_uuid).collect())
}

/// [`sweep`] now and then every hour, until shutdown.
pub(crate) fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool, OffsetDateTime::now_utc()).await {
                Ok(unused) => {
                    delete_files(&state.objects, &unused).await;
                }
                Err(e) => tracing::warn!(error = %e, "sweeping looks failed"),
            }
        }
    });
}
