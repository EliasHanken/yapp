//! Pictures in a doc (`docs.pictures.v1`, docs/plans/2026-12-27-docs.md): added by those who
//! may change it, agents among them (`agents.pages.v1`), seen by whoever sees it, by their own
//! address too, whatever a text elsewhere names. Checked and cleaned of hidden notes as every
//! picture is ([`crate::pictures`]).
//!
//! One stays while its doc or any kept version of it names it, so an old one still shows what it did.
//! One that none names, taken out long ago or never saved, goes when it's a day old
//! ([`sweep`]).

use std::collections::HashSet;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{DocId, DocPictureId, UserId};
use yapp_protocol::agents::MAX_AGENT_PICTURE_BYTES;
use yapp_protocol::docs::{DocPictureDto, picture_address};
use yapp_protocol::http::{ImageInfo, RateLimitKind};

use super::live::{self, Writer};
use super::tree::View;
use crate::app::AppState;
use crate::attachments::{self, Screened, UNSENT_TTL_HOURS};
use crate::auth::AuthedSession;
use crate::db;
use crate::error::AppError;
use crate::http::parse_id;
use crate::pictures;

/// What it has to be, for someone who sent something else.
const NEEDED: &str = "a picture in a doc";

/// Who adds a picture.
pub(crate) enum By {
    Person(UserId),
    Agent(Writer),
}

impl By {
    fn user(&self) -> UserId {
        match self {
            By::Person(user) => *user,
            By::Agent(writer) => writer.bot,
        }
    }

    fn max_bytes(&self, state: &AppState) -> u64 {
        let anyones = state.config.max_attachment_bytes;
        match self {
            By::Person(_) => anyones,
            By::Agent(_) => anyones.min(MAX_AGENT_PICTURE_BYTES),
        }
    }

    /// They may add one to `doc` now. What lets an agent do so holds until `tx` ends.
    async fn may_add(
        &self,
        state: &AppState,
        tx: &mut PgConnection,
        doc: DocId,
    ) -> Result<(), AppError> {
        let user = match self {
            By::Person(user) => *user,
            By::Agent(writer) => {
                writer.hold(state, &mut *tx).await?;
                return View::at(tx, writer.bot, doc).await?.agent_may_change(doc);
            }
        };
        let view = View::at(tx, user, doc).await?;
        view.may_change(Some(doc))?;
        match view.item(doc)?.kind.is_page() {
            true => Ok(()),
            false => Err(AppError::InvalidRequest(
                "a folder has no pictures of its own".into(),
            )),
        }
    }
}

/// Keep `body` as a picture for `doc`.
pub(crate) async fn add(
    state: &AppState,
    by: By,
    doc: DocId,
    body: Body,
) -> Result<DocPictureDto, AppError> {
    let mut tx = state.pool.begin().await?;
    by.may_add(state, &mut tx, doc).await?;
    // Nothing is held while it's sent.
    tx.rollback().await?;
    let id = DocPictureId::new();
    let (key, max_bytes) = (id.to_string(), by.max_bytes(state));
    let received = pictures::take_in(state, by.user(), &key, body, max_bytes, NEEDED).await?;
    let state = state.clone();
    received
        .keep(move |(file, image)| async move {
            record(&state, &by, doc, id, file, image).await?;
            Ok(DocPictureDto {
                id,
                width: image.width,
                height: image.height,
            })
        })
        .await
}

async fn record(
    state: &AppState,
    by: &By,
    doc: DocId,
    id: DocPictureId,
    file: Screened,
    image: ImageInfo,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    // Sending it took a while: they may have lost the doc since.
    by.may_add(state, &mut tx, doc).await?;
    let number = |n: u32| i32::try_from(n).map_err(|e| AppError::Internal(e.into()));
    sqlx::query(
        "INSERT INTO workspace_doc_pictures (id, doc_id, size, content_type, width, height, added_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id.as_uuid())
    .bind(doc.as_uuid())
    .bind(i64::try_from(file.size).map_err(|e| AppError::Internal(e.into()))?)
    .bind(file.content_type)
    .bind(number(image.width)?)
    .bind(number(image.height)?)
    .bind(by.user().as_uuid())
    .execute(&mut *tx)
    .await
    .map_err(db::not_found_if_gone)?;
    tx.commit().await?;
    Ok(())
}

/// `picture` of `doc`, for `viewer`: `NotFound` unless they see that doc and it's one of its own.
/// Those who may not change the doc get what it shows now, and none that only an old version names.
pub async fn picture(
    state: &AppState,
    viewer: UserId,
    doc: DocId,
    picture: DocPictureId,
) -> Result<(HeaderMap, Body), AppError> {
    let mut conn = state.pool.acquire().await?;
    let view = View::at(&mut conn, viewer, doc).await?;
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT content_type, size FROM workspace_doc_pictures WHERE id = $1 AND doc_id = $2",
    )
    .bind(picture.as_uuid())
    .bind(doc.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let (content_type, size) = row.ok_or(AppError::NotFound)?;
    if view.may_change(Some(doc)).is_err() && !names(&mut conn, doc, picture).await? {
        return Err(AppError::NotFound);
    }
    drop(conn);
    pictures::send(state, &picture.to_string(), &content_type, size).await
}

/// Whether the text of `doc` names `picture` now.
async fn names(db: &mut PgConnection, doc: DocId, picture: DocPictureId) -> Result<bool, AppError> {
    let now = live::text_now(db, doc).await?;
    Ok(now.text.contains(&picture_address(picture)))
}

/// Which of `pictures` `doc` shows now, and are its own. For somebody who sees that doc. Its text is
/// read once for all of them, and not at all if none is its own.
pub(crate) async fn shown_on(
    db: &mut PgConnection,
    doc: DocId,
    pictures: &[DocPictureId],
) -> Result<HashSet<DocPictureId>, AppError> {
    let asked: Vec<Uuid> = pictures.iter().map(|one| one.as_uuid()).collect();
    let own: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_doc_pictures WHERE id = ANY($1) AND doc_id = $2",
    )
    .bind(&asked)
    .bind(doc.as_uuid())
    .fetch_all(&mut *db)
    .await?;
    if own.is_empty() {
        return Ok(HashSet::new());
    }
    let now = match live::text_now(db, doc).await {
        // Deleted this moment.
        Err(AppError::NotFound) => return Ok(HashSet::new()),
        now => now?,
    };
    let own = own.into_iter().map(DocPictureId::from_uuid);
    Ok(own
        .filter(|one| now.text.contains(&picture_address(*one)))
        .collect())
}

/// Say that the files of the pictures in `docs`, which are being deleted, are to go too.
pub(super) async fn unlist_of(tx: &mut PgConnection, docs: &[Uuid]) -> Result<(), AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM workspace_doc_pictures WHERE doc_id = ANY($1) RETURNING id",
    )
    .bind(docs)
    .fetch_all(&mut *tx)
    .await?;
    attachments::unlist(tx, &ids).await
}

/// Delete the pictures that neither their doc nor a kept version of it names, once they're as old as an
/// upload that's never sent may get. Returns how many.
pub(crate) async fn sweep(state: &AppState) -> Result<usize, AppError> {
    let mut tx = state.pool.begin().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM workspace_doc_pictures p \
         WHERE p.created_at < now() - make_interval(hours => $1) AND NOT EXISTS ( \
           SELECT 1 FROM workspace_doc_versions v \
           WHERE v.doc_id = p.doc_id AND position('yapp:' || p.id::text IN v.body) > 0 \
           UNION ALL SELECT 1 FROM workspace_doc_texts t \
           WHERE t.doc_id = p.doc_id AND position('yapp:' || p.id::text IN t.body) > 0) \
         RETURNING p.id",
    )
    .bind(UNSENT_TTL_HOURS)
    .fetch_all(&mut *tx)
    .await?;
    attachments::unlist(&mut tx, &ids).await?;
    tx.commit().await?;
    attachments::delete_unlisted(state).await?;
    Ok(ids.len())
}

/// `POST /v1/docs/{id}/pictures`: the file as the body.
pub async fn post(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(doc): Path<String>,
    body: Body,
) -> Result<(StatusCode, Json<DocPictureDto>), AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let picture = add(&state, By::Person(session.user.id), doc, body).await?;
    Ok((StatusCode::CREATED, Json(picture)))
}

/// `GET /v1/docs/{id}/pictures/{picture}`.
pub async fn get(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((doc, id)): Path<(String, String)>,
) -> Result<(HeaderMap, Body), AppError> {
    let (doc, id) = (parse_id::<DocId>(&doc)?, parse_id::<DocPictureId>(&id)?);
    picture(&state, session.user.id, doc, id).await
}
