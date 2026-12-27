//! A workspace's docs (docs/plans/2026-12-27-docs.md, `docs.v1`): pages of Markdown, each
//! with its newest versions.
//!
//! - Every member reads them. Only those who may `ManageSettings` make, change and delete
//!   them, audited by title.
//! - A save names the version it was written on: `Conflict` unless that's the newest, so
//!   nobody's words are lost to someone who hadn't seen them.
//! - A doc of a workspace you aren't in is `NotFound`, as one that doesn't exist.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    DocId, DocText, DocTitle, MAX_DOC_CHARS, MAX_DOC_VERSIONS, MAX_DOCS, Power, UserId, WorkspaceId,
};
use yapp_protocol::docs::{
    DocDto, DocSummaryDto, DocVersionsResponse, DocsResponse, NewDocRequest, SaveDocRequest,
};
use yapp_protocol::http::AuditAction;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::moderation::record;
use crate::profiles::user_dto;
use crate::standing::Standing;

/// Largest request with a doc in it: the longest text in letters of four bytes, and room for
/// its title and what JSON writes around it.
pub const MAX_BODY_BYTES: usize = MAX_DOC_CHARS * 4 + 56 * 1024;

/// SQL: a [`DocRow`] for each version `v` of a doc `d`, but for its text.
macro_rules! doc_columns {
    () => {
        "SELECT d.id, d.workspace_id, v.version, v.title, v.changed_at, u.id AS by_id, \
         u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot"
    };
}

/// SQL: where [`doc_columns!`] come from.
macro_rules! from_docs {
    () => {
        " FROM workspace_docs d JOIN workspace_doc_versions v ON v.doc_id = d.id \
         LEFT JOIN users u ON u.id = v.changed_by "
    };
}

#[derive(sqlx::FromRow)]
struct DocRow {
    id: Uuid,
    workspace_id: Uuid,
    version: i32,
    title: String,
    changed_at: OffsetDateTime,
    by_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_id: Option<Uuid>,
    bot: Option<bool>,
}

impl From<DocRow> for DocSummaryDto {
    fn from(r: DocRow) -> DocSummaryDto {
        let changed_by = match (r.by_id, r.username, r.display_name) {
            (Some(id), Some(username), Some(name)) => Some(user_dto(
                id,
                username,
                name,
                r.avatar_id,
                r.bot.unwrap_or(false),
            )),
            _ => None,
        };
        DocSummaryDto {
            id: DocId::from_uuid(r.id),
            workspace_id: WorkspaceId::from_uuid(r.workspace_id),
            title: r.title,
            version: u32::try_from(r.version).unwrap_or(0),
            changed_by,
            changed_at: r.changed_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct WholeDocRow {
    #[sqlx(flatten)]
    row: DocRow,
    body: String,
}

impl From<WholeDocRow> for DocDto {
    fn from(r: WholeDocRow) -> DocDto {
        DocDto {
            summary: r.row.into(),
            text: r.body,
        }
    }
}

/// `workspace`'s docs by title, for `viewer`; `NotFound` outside it.
pub async fn docs(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<DocsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let standing = Standing::of(&mut conn, viewer, workspace).await?;
    let rows: Vec<DocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        from_docs!(),
        "WHERE d.workspace_id = $1 AND v.version = d.version ORDER BY lower(v.title), d.id",
    ))
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(DocsResponse {
        docs: rows.into_iter().map(DocSummaryDto::from).collect(),
        may_write: standing.may(Power::ManageSettings).is_ok(),
    })
}

/// `user`'s standing where `doc` is, and which workspace that is: `NotFound` if there's no
/// such doc, or they aren't in its workspace.
async fn standing_at(
    db: &mut PgConnection,
    user: UserId,
    doc: DocId,
) -> Result<(WorkspaceId, Standing), AppError> {
    let workspace: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM workspace_docs WHERE id = $1")
            .bind(doc.as_uuid())
            .fetch_optional(&mut *db)
            .await?;
    let workspace = WorkspaceId::from_uuid(workspace.ok_or(AppError::NotFound)?);
    let standing = Standing::of(db, user, workspace).await?;
    Ok((workspace, standing))
}

/// `doc` as it is now, or as `version` left it.
async fn read(db: &mut PgConnection, doc: DocId, version: Option<i32>) -> Result<DocDto, AppError> {
    let row: Option<WholeDocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        ", v.body",
        from_docs!(),
        "WHERE d.id = $1 AND v.version = coalesce($2, d.version)",
    ))
    .bind(doc.as_uuid())
    .bind(version)
    .fetch_optional(db)
    .await?;
    row.map(DocDto::from).ok_or(AppError::NotFound)
}

/// `doc`, for `viewer`: as it is now, or as `version` left it, while that's kept.
pub async fn doc(
    pool: &PgPool,
    viewer: UserId,
    doc: DocId,
    version: Option<u32>,
) -> Result<DocDto, AppError> {
    let version = version
        .map(i32::try_from)
        .transpose()
        .map_err(|_| AppError::NotFound)?;
    let mut conn = pool.acquire().await?;
    standing_at(&mut conn, viewer, doc).await?;
    read(&mut conn, doc, version).await
}

/// The kept versions of `doc`, newest first, for `viewer`.
pub async fn versions(
    pool: &PgPool,
    viewer: UserId,
    doc: DocId,
) -> Result<DocVersionsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    standing_at(&mut conn, viewer, doc).await?;
    let rows: Vec<DocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        from_docs!(),
        "WHERE d.id = $1 ORDER BY v.version DESC",
    ))
    .bind(doc.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(DocVersionsResponse {
        versions: rows.into_iter().map(DocSummaryDto::from).collect(),
    })
}

fn parsed(title: &str, text: &str) -> Result<(DocTitle, DocText), AppError> {
    let title = DocTitle::parse(title).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let text = DocText::parse(text).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    Ok((title, text))
}

async fn keep_version(
    db: &mut PgConnection,
    doc: DocId,
    version: i32,
    (title, text): (&DocTitle, &DocText),
    by: UserId,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO workspace_doc_versions (doc_id, version, title, body, changed_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(doc.as_uuid())
    .bind(version)
    .bind(title.as_str())
    .bind(text.as_str())
    .bind(by.as_uuid())
    .execute(db)
    .await?;
    Ok(())
}

/// Make a doc in `workspace`, as `actor`.
pub async fn add(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    req: &NewDocRequest,
) -> Result<DocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    let mut tx = pool.begin().await?;
    // One at a time per workspace, so that two can't both be the last one allowed.
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    Standing::of(&mut tx, actor, workspace)
        .await?
        .may(Power::ManageSettings)?;
    let there: i64 =
        sqlx::query_scalar("SELECT count(*) FROM workspace_docs WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if usize::try_from(there).unwrap_or(usize::MAX) >= MAX_DOCS {
        return Err(AppError::InvalidRequest(format!(
            "there are at most {MAX_DOCS} docs: delete one first"
        )));
    }
    let doc = DocId::new();
    sqlx::query("INSERT INTO workspace_docs (id, workspace_id) VALUES ($1, $2)")
        .bind(doc.as_uuid())
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    keep_version(&mut tx, doc, 1, (&title, &text), actor).await?;
    let action = AuditAction::DocAdded;
    record(&mut tx, workspace, actor, action, None, title.as_str()).await?;
    let made = read(&mut tx, doc, None).await?;
    tx.commit().await?;
    Ok(made)
}

/// Save `doc` as `actor` wrote it on the version `req` names: `Conflict` unless that's the
/// newest. Saving what's there already changes nothing.
pub async fn save(
    pool: &PgPool,
    actor: UserId,
    doc: DocId,
    req: &SaveDocRequest,
) -> Result<DocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    let mut tx = pool.begin().await?;
    let (workspace, standing) = standing_at(&mut tx, actor, doc).await?;
    standing.may(Power::ManageSettings)?;
    // One save at a time, so versions go up by one. It may have been deleted since.
    let newest: Option<i32> =
        sqlx::query_scalar("SELECT version FROM workspace_docs WHERE id = $1 FOR NO KEY UPDATE")
            .bind(doc.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let newest = newest.ok_or(AppError::NotFound)?;
    if i64::from(newest) != i64::from(req.version) {
        return Err(AppError::Conflict(
            "someone else changed this doc while you were writing",
        ));
    }
    let was = read(&mut tx, doc, None).await?;
    if was.summary.title == title.as_str() && was.text == text.as_str() {
        return Ok(was);
    }
    let next = newest + 1;
    keep_version(&mut tx, doc, next, (&title, &text), actor).await?;
    sqlx::query("UPDATE workspace_docs SET version = $2 WHERE id = $1")
        .bind(doc.as_uuid())
        .bind(next)
        .execute(&mut *tx)
        .await?;
    let kept = i32::try_from(MAX_DOC_VERSIONS).unwrap_or(i32::MAX);
    sqlx::query("DELETE FROM workspace_doc_versions WHERE doc_id = $1 AND version <= $2")
        .bind(doc.as_uuid())
        .bind(next - kept)
        .execute(&mut *tx)
        .await?;
    let detail = match was.summary.title == title.as_str() {
        true => title.as_str().to_owned(),
        false => format!("{} to {}", was.summary.title, title.as_str()),
    };
    let action = AuditAction::DocChanged;
    record(&mut tx, workspace, actor, action, None, &detail).await?;
    let saved = read(&mut tx, doc, None).await?;
    tx.commit().await?;
    Ok(saved)
}

/// Delete `doc` with its versions, as `actor`.
pub async fn delete(pool: &PgPool, actor: UserId, doc: DocId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let (workspace, standing) = standing_at(&mut tx, actor, doc).await?;
    standing.may(Power::ManageSettings)?;
    // After whoever is saving it, so the log has the title it had last.
    sqlx::query("SELECT 1 FROM workspace_docs WHERE id = $1 FOR UPDATE")
        .bind(doc.as_uuid())
        .execute(&mut *tx)
        .await?;
    let was = read(&mut tx, doc, None).await?;
    sqlx::query("DELETE FROM workspace_docs WHERE id = $1")
        .bind(doc.as_uuid())
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::DocDeleted;
    record(&mut tx, workspace, actor, action, None, &was.summary.title).await?;
    tx.commit().await?;
    Ok(())
}

/// `GET /v1/workspaces/{id}/docs`.
pub async fn get_docs(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<DocsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    Ok(Json(docs(&state.pool, session.user.id, workspace).await?))
}

/// `POST /v1/workspaces/{id}/docs`.
pub async fn post_doc(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<NewDocRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<DocDto>), AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let made = add(&state.pool, session.user.id, workspace, &req).await?;
        Ok((StatusCode::CREATED, Json(made)))
    })
    .await
}

/// `GET /v1/docs/{id}`.
pub async fn get_doc(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<Json<DocDto>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    Ok(Json(doc(&state.pool, session.user.id, id, None).await?))
}

/// `PUT /v1/docs/{id}`.
pub async fn put_doc(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<SaveDocRequest>, JsonRejection>,
) -> Result<Json<DocDto>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move { Ok(Json(save(&state.pool, session.user.id, id, &req).await?)) }).await
}

/// `DELETE /v1/docs/{id}`.
pub async fn delete_doc(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocId>(&id)?;
    to_the_end(async move {
        delete(&state.pool, session.user.id, id).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `GET /v1/docs/{id}/versions`.
pub async fn get_versions(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<Json<DocVersionsResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    Ok(Json(versions(&state.pool, session.user.id, id).await?))
}

/// `GET /v1/docs/{id}/versions/{version}`.
pub async fn get_version(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((id, version)): Path<(String, String)>,
) -> Result<Json<DocDto>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let version: u32 = version.parse().map_err(|_| AppError::NotFound)?;
    let was = doc(&state.pool, session.user.id, id, Some(version)).await?;
    Ok(Json(was))
}
