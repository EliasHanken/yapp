//! The bin: a deleted doc is kept for [`DOC_BIN_DAYS`] with everything in it, its versions, its
//! pictures, what's said about it, its place and its access.
//!
//! - **Nobody sees it anywhere else:** the tree every route asks ([`super::tree`]) leaves it out,
//!   and no limit counts it.
//! - **Those who deleted it, and may delete it there,** can list and restore it, and so can those
//!   who manage the workspace: it's as if everything it stood in were still there.
//! - **What was deleted in one go comes back in one go.** If its place is gone, or too deep by
//!   now, it comes back at the top for the owner and admins only, until one of them opens it: what
//!   kept others from it may have been its place.
//! - After that [`sweep`] deletes it for good, and nothing goes before: whoever wants to do harm
//!   can't push out what they deleted. So there's a limit to what's in it, and each person has a
//!   share of that ([`MAX_DOCS_IN_BIN_EACH`]). Those who manage the workspace have no share, and
//!   go on to twice the limit, so that others can't keep them from tidying up.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::PgConnection;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{
    DOC_BIN_DAYS, DocId, MAX_DOCS_IN_ALL, MAX_DOCS_IN_BIN, MAX_DOCS_IN_BIN_EACH, UserId,
    WorkspaceId,
};
use yapp_protocol::docs::{DocBinResponse, DocInBinDto};
use yapp_protocol::http::AuditAction;

use super::live::Seen;
use super::tree::{View, open_to_all};
use super::{access, ensure_few, ensure_share, mentions, pictures, put_into, read, without_text};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::parse_id;
use crate::moderation::{BanLock, lock_bans, record_doc};
use crate::profiles::user_dto;

/// Put `docs` into the bin, all of them deleted by `actor` with `with`, as `view` is theirs.
pub(super) async fn put_in(
    tx: &mut PgConnection,
    actor: UserId,
    (view, with): (&View, DocId),
    docs: &[Uuid],
) -> Result<(), AppError> {
    let all = match view.manages() {
        // So that they can still tidy up when others filled it. Not without end: what's in the bin
        // doesn't count where docs are made.
        true => 2 * MAX_DOCS_IN_BIN,
        false => {
            let (whose, full) = (Some(actor), "you've deleted a lot here");
            let share = MAX_DOCS_IN_BIN_EACH;
            ensure_room(&mut *tx, view.workspace, whose, share, docs.len(), full).await?;
            MAX_DOCS_IN_BIN
        }
    };
    let full = "a lot was deleted here";
    ensure_room(&mut *tx, view.workspace, None, all, docs.len(), full).await?;
    // By the clock, not when this began: what's inside something was never deleted after it.
    sqlx::query(
        "UPDATE workspace_docs SET deleted_at = clock_timestamp(), deleted_by = $2, \
         deleted_with = $3 WHERE id = ANY($1)",
    )
    .bind(docs)
    .bind(actor.as_uuid())
    .bind(with.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// There's room for `more` in the bin of `workspace`, which holds `most`: of `whose`, or in all.
/// If not, it's refused because it's `full`, with the day there will be.
async fn ensure_room(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    whose: Option<UserId>,
    most: usize,
    more: usize,
    full: &str,
) -> Result<(), AppError> {
    let Some(room) = most.checked_sub(more) else {
        return Err(AppError::InvalidRequest(
            "that's too many docs to delete at once: delete some of what's in it first".into(),
        ));
    };
    // The last of those that have to go first: the newest `room` may stay.
    let last: Option<OffsetDateTime> = sqlx::query_scalar(
        "SELECT deleted_at FROM workspace_docs WHERE workspace_id = $1 \
         AND deleted_at IS NOT NULL AND ($2::uuid IS NULL OR deleted_by = $2) \
         ORDER BY deleted_at DESC OFFSET $3 LIMIT 1",
    )
    .bind(workspace.as_uuid())
    .bind(whose.map(|whose| whose.as_uuid()))
    .bind(i64::try_from(room).unwrap_or(i64::MAX))
    .fetch_optional(db)
    .await?;
    match last {
        None => Ok(()),
        Some(last) => {
            let then = last + Duration::days(i64::from(DOC_BIN_DAYS));
            Err(AppError::InvalidRequest(format!(
                "{full}: there's room again on {} {}",
                then.day(),
                then.month()
            )))
        }
    }
}

/// What `viewer` may restore in `workspace`, deleted last first.
async fn list(
    state: &AppState,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<DocBinResponse, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        deleted_at: OffsetDateTime,
        by_id: Option<Uuid>,
        username: Option<String>,
        display_name: Option<String>,
        avatar_id: Option<Uuid>,
        bot: Option<bool>,
    }
    let mut conn = state.pool.acquire().await?;
    let view = View::with_bin(&mut conn, viewer, workspace).await?;
    let mut deleted = view.deleted();
    deleted.retain(|_, docs| view.may_restore(docs).is_ok());
    let ids: Vec<Uuid> = deleted.keys().map(|doc| doc.as_uuid()).collect();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT d.id, d.deleted_at, u.id AS by_id, u.username, u.display_name, u.avatar_id, \
         u.kind = 'bot' AS bot FROM workspace_docs d LEFT JOIN users u ON u.id = d.deleted_by \
         WHERE d.id = ANY($1) AND d.deleted_at IS NOT NULL ORDER BY d.deleted_at DESC, d.id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let read = without_text(&mut conn, &ids).await?;
    let mut read: HashMap<DocId, _> = read.into_iter().map(|doc| (doc.id, doc)).collect();
    let mut docs = Vec::new();
    for row in rows {
        let id = DocId::from_uuid(row.id);
        let Some(doc) = read.remove(&id) else {
            continue;
        };
        let with = deleted.remove(&id).unwrap_or_default();
        let mut doc = view.told(doc);
        let place_gone = !view.fits_back(id, &view.deleted_with(id));
        doc.parent = doc.parent.filter(|_| !place_gone);
        let by = (row.by_id, row.username, row.display_name);
        docs.push(DocInBinDto {
            doc,
            inside: with.len().saturating_sub(1),
            place_gone,
            deleted_at: row.deleted_at,
            deleted_by: match by {
                (Some(id), Some(username), Some(name)) => {
                    let bot = row.bot.unwrap_or(false);
                    Some(user_dto(id, username, name, row.avatar_id, bot))
                }
                _ => None,
            },
        });
    }
    Ok(DocBinResponse { docs })
}

/// Of the workspace that `doc`, which is in its bin, is in: with that bin, if `user` may restore
/// it. `NotFound` if they don't see it there.
async fn view_of(db: &mut PgConnection, user: UserId, doc: DocId) -> Result<View, AppError> {
    let workspace: Option<Uuid> = sqlx::query_scalar(
        "SELECT workspace_id FROM workspace_docs WHERE id = $1 AND deleted_with = $1",
    )
    .bind(doc.as_uuid())
    .fetch_optional(&mut *db)
    .await?;
    let workspace = WorkspaceId::from_uuid(workspace.ok_or(AppError::NotFound)?);
    let view = View::with_bin(db, user, workspace).await?;
    let docs = view.deleted().remove(&doc).ok_or(AppError::NotFound)?;
    view.may_restore(&docs)?;
    Ok(view)
}

/// Take `doc` out of the bin, with what was deleted with it, as `actor`.
async fn restore(state: &AppState, actor: UserId, doc: DocId) -> Result<(), AppError> {
    // First without waiting: only those who may restore it hold others up.
    let mut conn = state.pool.acquire().await?;
    let workspace = view_of(&mut conn, actor, doc).await?.workspace;
    drop(conn);
    let _turn = state.docs_live.deciding(workspace).await;
    let mut tx = state.pool.begin().await?;
    lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let view = view_of(&mut tx, actor, doc).await?;
    let docs = view.deleted_with(doc);
    let now = View::of(&mut tx, actor, workspace).await?;
    let seen = docs.iter().filter(|doc| view.item(**doc).is_ok()).count();
    let fits = view.fits_back(doc, &docs);
    ensure_few(&now, seen)?;
    if now.count_of_all() + docs.len() > MAX_DOCS_IN_ALL {
        return Err(AppError::InvalidRequest(
            "there's no room for more docs here".into(),
        ));
    }
    ensure_share(&now, view.parent(doc).filter(|_| fits), docs.len())?;
    if !fits {
        put_into(&mut tx, doc, None).await?;
        let closed = view.item(doc)?.closed();
        access::hold(&mut tx, actor, workspace, doc, &closed).await?;
    }
    let ids: Vec<Uuid> = docs.iter().map(|doc| doc.as_uuid()).collect();
    sqlx::query(
        "UPDATE workspace_docs SET deleted_at = NULL, deleted_by = NULL, deleted_with = NULL \
         WHERE id = ANY($1)",
    )
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    let title = read(&mut tx, doc, None).await?.summary.title;
    let action = AuditAction::DocRestored;
    record_doc(&mut tx, workspace, actor, action, &title, doc).await?;
    let seen = Seen::after(state, &mut tx, workspace, docs.clone()).await?;
    tx.commit().await?;
    seen.take_hold(state);
    mentions::tell_who_sees_others(state, &now, &docs).await;
    Ok(())
}

/// Delete for good what was in a bin for [`DOC_BIN_DAYS`]. The files of its pictures go with the
/// others that are unlisted.
pub(crate) async fn sweep(state: &AppState) -> Result<(), AppError> {
    let days = i32::try_from(DOC_BIN_DAYS).unwrap_or(i32::MAX);
    let places: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT workspace_id FROM workspace_docs \
         WHERE deleted_at < now() - make_interval(days => $1)",
    )
    .bind(days)
    .fetch_all(&state.pool)
    .await?;
    for place in places.into_iter().map(WorkspaceId::from_uuid) {
        let mut tx = state.pool.begin().await?;
        // Nobody restores one meanwhile.
        lock_bans(&mut tx, place, BanLock::Change).await?;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workspace_docs WHERE workspace_id = $1 \
             AND deleted_at < now() - make_interval(days => $2)",
        )
        .bind(place.as_uuid())
        .bind(days)
        .fetch_all(&mut *tx)
        .await?;
        // What the log says of a doc that everyone saw is for all who read it. The rest stays with
        // a doc that isn't there, for the owner and admins.
        let open = open_to_all(&mut tx, place).await?;
        let open: Vec<Uuid> = open.iter().map(|doc| doc.as_uuid()).collect();
        sqlx::query(
            "UPDATE audit_log SET doc_id = NULL WHERE doc_id = ANY($1) AND doc_id = ANY($2)",
        )
        .bind(&ids)
        .bind(&open)
        .execute(&mut *tx)
        .await?;
        pictures::unlist_of(&mut tx, &ids).await?;
        sqlx::query("DELETE FROM workspace_docs WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::info!(
            docs = ids.len(),
            "deleted for good what was in the bin of docs"
        );
    }
    Ok(())
}

/// `GET /v1/workspaces/{id}/docs/bin`.
pub async fn get(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<DocBinResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    Ok(Json(list(&state, session.user.id, workspace).await?))
}

/// `POST /v1/docs/{id}/restore`.
pub async fn post_restore(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(doc): Path<String>,
) -> Result<StatusCode, AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        restore(&state, session.user.id, doc).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
