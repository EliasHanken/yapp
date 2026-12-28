//! The bin: a deleted doc is kept for [`DOC_BIN_DAYS`] with everything in it, its versions, its
//! pictures, what's said about it, its place and its access.
//!
//! - **Nobody sees it anywhere else:** the tree every route asks ([`super::tree`]) leaves it out,
//!   and no limit counts it.
//! - **Those who may delete it there** can list and restore it: it's as if everything it stood in
//!   were still there.
//! - **What was deleted in one go comes back in one go.** If its place is gone, or too deep by
//!   now, it comes back at the top for the owner and admins only, until one of them opens it: what
//!   kept others from it may have been its place.
//! - After that [`sweep`] deletes it for good.
//! - **When it's full** ([`MAX_DOCS_IN_BIN`]) what's been there longest goes for good, of whoever
//!   deleted the most of what's there: nobody loses the way to delete, or what they deleted,
//!   because of one who deletes a lot.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    DOC_BIN_DAYS, DocId, MAX_DOCS, MAX_DOCS_IN_ALL, MAX_DOCS_IN_BIN, UserId, WorkspaceId,
};
use yapp_protocol::docs::{DocBinResponse, DocInBinDto};
use yapp_protocol::http::AuditAction;

use super::live::Seen;
use super::tree::{View, open_to_all};
use super::{access, mentions, pictures, put_into, read};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::parse_id;
use crate::moderation::{BanLock, lock_bans, record_doc};
use crate::profiles::user_dto;

/// Put `docs` into the bin of `workspace`, all of them deleted by `actor` with `with`.
pub(super) async fn put_in(
    tx: &mut PgConnection,
    actor: UserId,
    (workspace, with): (WorkspaceId, DocId),
    docs: &[Uuid],
) -> Result<(), AppError> {
    let there: Vec<(Uuid, Option<Uuid>, i64)> = sqlx::query_as(
        "SELECT deleted_with, deleted_by, count(*) FROM workspace_docs \
         WHERE workspace_id = $1 AND deleted_with IS NOT NULL \
         GROUP BY 1, 2 ORDER BY min(deleted_at), 1",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    let there = there.into_iter().map(|(with, by, docs)| Gone {
        with,
        by,
        docs: usize::try_from(docs).unwrap_or(usize::MAX),
    });
    let making_room =
        making_room(there.collect(), actor.as_uuid(), docs.len()).ok_or_else(|| {
            AppError::InvalidRequest(
                "that's too many docs to delete at once: delete some of what's in it first".into(),
            )
        })?;
    if !making_room.is_empty() {
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workspace_docs WHERE workspace_id = $1 AND deleted_with = ANY($2)",
        )
        .bind(workspace.as_uuid())
        .bind(&making_room)
        .fetch_all(&mut *tx)
        .await?;
        // What was deleted before the place it stood in stays, as if it came back now.
        let going: Vec<DocId> = ids.iter().copied().map(DocId::from_uuid).collect();
        let view = View::with_bin(&mut *tx, actor, workspace).await?;
        for (left, closed) in view.left_by(&going) {
            put_into(&mut *tx, left, None).await?;
            access::hold(&mut *tx, actor, workspace, left, &closed).await?;
        }
        delete_for_good(&mut *tx, workspace, &ids).await?;
    }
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

/// What was deleted in one go.
#[derive(Debug, Clone, Copy)]
struct Gone {
    /// The outermost of it.
    with: Uuid,
    /// Who deleted it, if their account is there.
    by: Option<Uuid>,
    /// How many docs that were.
    docs: usize,
}

/// What of `there`, deleted first first, goes for good so that `coming` docs that `actor` deletes
/// have room: of whoever then has the most there. `None` if that's `actor` with just these, so
/// that others would lose something for it.
fn making_room(mut there: Vec<Gone>, actor: Uuid, coming: usize) -> Option<Vec<Uuid>> {
    let mut going = Vec::new();
    while there.iter().map(|gone| gone.docs).sum::<usize>() + coming > MAX_DOCS_IN_BIN {
        let mut has: HashMap<Option<Uuid>, usize> = HashMap::from([(Some(actor), coming)]);
        for gone in &there {
            *has.entry(gone.by).or_default() += gone.docs;
        }
        // Of two who have as many, `actor`.
        let most = has.into_iter();
        let (most, _) = most.max_by_key(|(by, docs)| (*docs, *by == Some(actor), *by))?;
        let first = there.iter().position(|gone| gone.by == most)?;
        going.push(there.remove(first).with);
    }
    Some(going)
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
    let mut docs = Vec::new();
    for row in rows {
        let id = DocId::from_uuid(row.id);
        let with = deleted.remove(&id).unwrap_or_default();
        let mut doc = view.told(read(&mut conn, id, None).await?.summary);
        doc.parent = doc
            .parent
            .filter(|_| view.fits_back(id, &view.deleted_with(id)));
        let by = (row.by_id, row.username, row.display_name);
        docs.push(DocInBinDto {
            doc,
            inside: with.len().saturating_sub(1),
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
    if now.count() + seen > MAX_DOCS {
        return Err(AppError::InvalidRequest(format!(
            "there are at most {MAX_DOCS} docs: delete one first"
        )));
    }
    if now.count_of_all() + docs.len() > MAX_DOCS_IN_ALL {
        return Err(AppError::InvalidRequest(
            "there's no room for more docs here".into(),
        ));
    }
    if !view.fits_back(doc, &docs) {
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
    let mentioned = mentions::told_in(&mut tx, workspace, &ids).await?;
    let seen = Seen::after(state, &mut tx, workspace, docs).await?;
    tx.commit().await?;
    seen.take_hold(state);
    mentions::announce(state, &mentioned);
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
        delete_for_good(&mut tx, place, &ids).await?;
        tx.commit().await?;
        tracing::info!(
            docs = ids.len(),
            "deleted for good what was in the bin of docs"
        );
    }
    Ok(())
}

/// Delete `ids`, which are in the bin of `workspace`, and nothing there stands in one of them that
/// isn't among them.
async fn delete_for_good(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    ids: &[Uuid],
) -> Result<(), AppError> {
    // What the log says of a doc that everyone saw is for all who read it. The rest stays with a
    // doc that isn't there, for the owner and admins.
    let open = open_to_all(&mut *tx, workspace).await?;
    let open: Vec<Uuid> = open.iter().map(|doc| doc.as_uuid()).collect();
    sqlx::query("UPDATE audit_log SET doc_id = NULL WHERE doc_id = ANY($1) AND doc_id = ANY($2)")
        .bind(ids)
        .bind(&open)
        .execute(&mut *tx)
        .await?;
    pictures::unlist_of(&mut *tx, ids).await?;
    sqlx::query("DELETE FROM workspace_docs WHERE id = ANY($1)")
        .bind(ids)
        .execute(tx)
        .await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: usize) -> Uuid {
        Uuid::from_u128(n as u128)
    }

    /// Deleted in this order by these people, so many at once.
    fn there(gone: &[(usize, usize)]) -> Vec<Gone> {
        let gone = gone.iter().enumerate();
        gone.map(|(n, (by, docs))| Gone {
            with: id(n),
            by: Some(id(*by)),
            docs: *docs,
        })
        .collect()
    }

    #[test]
    fn whoever_deleted_the_most_makes_room() {
        let (ada, tom, mo) = (901, 902, 903);
        let full = MAX_DOCS_IN_BIN;
        let room = |gone: &[(usize, usize)], by, coming| making_room(there(gone), id(by), coming);
        assert_eq!(room(&[(ada, 10)], tom, full - 10), Some(vec![]));
        // One who floods loses their own, the first first, whoever deletes something then.
        let flood = [(ada, 10), (tom, 5), (tom, 5), (tom, full - 20)];
        for by in [ada, tom, mo] {
            assert_eq!(room(&flood, by, 1), Some(vec![id(1)]));
            assert_eq!(room(&flood, by, 6), Some(vec![id(1), id(2)]));
        }
        // Nobody else's goes for one who deletes more than all others have there.
        assert_eq!(room(&[(ada, 10), (tom, 10)], mo, full - 5), None);
        assert_eq!(room(&[(ada, 10), (mo, 10)], mo, full - 5), None);
        assert_eq!(room(&[(ada, 5), (mo, 10)], mo, full - 5), Some(vec![id(1)]));
        assert_eq!(room(&[], mo, full + 1), None);
    }
}
