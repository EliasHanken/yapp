//! The routes of typing together ([`yapp_protocol::docs_live`]). What's changed is done to its
//! end, whether or not whoever asked still waits.

use std::time::Instant;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use yapp_domain::{DocId, MAX_DOC_CHARS, MAX_DOC_EDIT_PARTS, WorkspaceId};
use yapp_protocol::docs_live::{
    DocCursorRequest, DocEditsQuery, DocEditsResponse, EditDocRequest, OpenDocRequest,
    OpenDocResponse,
};

use super::super::tree::View;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// Largest request with an edit in it: the longest text in letters of four bytes, or as many
/// parts as there may be, and room for what's around it.
const MAX_BODY_BYTES: usize = MAX_DOC_CHARS * 4 + MAX_DOC_EDIT_PARTS * 64 + 4 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/docs/{id}/open", put(put_open).delete(delete_open))
        .route(
            "/v1/docs/{id}/edits",
            get(get_edits)
                .post(post_edit)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/v1/docs/{id}/cursor", put(put_cursor))
        .route(
            "/v1/workspaces/{id}/docs/watching",
            put(put_watching).delete(delete_watching),
        )
}

/// `PUT /v1/docs/{id}/open`.
async fn put_open(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<OpenDocRequest>, JsonRejection>,
) -> Result<Json<OpenDocResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_doc_edits(session.user.id)?;
    let device = (session.user.id, session.session_id);
    to_the_end(async move { super::open(&state, device, id, req.have).await.map(Json) }).await
}

/// `DELETE /v1/docs/{id}/open`.
async fn delete_open(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocId>(&id)?;
    state.hub.close_doc(session.user.id, session.session_id, id);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/docs/{id}/edits`.
async fn post_edit(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<EditDocRequest>, JsonRejection>,
) -> Result<Json<DocEditsResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_doc_edits(session.user.id)?;
    let parts = req.edit.parts().iter();
    let chars = parts.map(|p| p.added() + super::PART_COUNTS_AS).sum();
    state.limit_doc_chars(session.user.id, chars)?;
    let device = (session.user.id, session.session_id);
    to_the_end(async move {
        let edits = super::edit(&state, device, id, req).await?;
        Ok(Json(DocEditsResponse { edits }))
    })
    .await
}

/// `GET /v1/docs/{id}/edits`.
async fn get_edits(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    query: Result<Query<DocEditsQuery>, QueryRejection>,
) -> Result<Json<DocEditsResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Query(DocEditsQuery { after }) =
        query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    state.limit_doc_edits(session.user.id)?;
    let device = (session.user.id, session.session_id);
    let edits = super::missed(&state, device, id, after).await?;
    Ok(Json(DocEditsResponse { edits }))
}

/// `PUT /v1/docs/{id}/cursor`.
async fn put_cursor(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<DocCursorRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_doc_edits(session.user.id)?;
    let device = (session.user.id, session.session_id);
    super::cursor(&state, device, id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{id}/docs/watching`.
async fn put_watching(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    state.limit_doc_edits(session.user.id)?;
    let device = (session.user.id, session.session_id);
    for _ in 0..5 {
        let asked = Instant::now();
        let mut conn = state.pool.acquire().await?;
        let view = View::of(&mut conn, device.0, workspace).await?;
        let sees = view.seen().collect();
        if state.hub.watch_docs(device, workspace, sees, asked) {
            return Ok(StatusCode::NO_CONTENT);
        }
    }
    Err(AppError::Conflict(
        "who sees these docs is being changed: try again",
    ))
}

/// `DELETE /v1/workspaces/{id}/docs/watching`.
async fn delete_watching(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let hub = &state.hub;
    hub.unwatch_docs(session.user.id, session.session_id, workspace);
    Ok(StatusCode::NO_CONTENT)
}
