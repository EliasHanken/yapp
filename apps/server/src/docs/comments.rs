//! Comments on docs (`docs.comments.v1`, docs/plans/2026-12-27-docs.md, slice 15): threads about
//! some words of a page, or about the page.
//!
//! - Everyone who sees the page reads them and may write one, answer and close a thread. Who
//!   sees it is asked at each of these, by [`super::tree`] as everywhere.
//! - **They stay on their words.** Where a thread's words stand is kept as of an edit
//!   (`as_of`), and moved past the edits since when it's read ([`moved`]). A version, after
//!   which old edits may go, brings it up to date first ([`bring_along`]). Once all of its words
//!   are gone, a thread is about the page, and says what they were to those who may change it: to
//!   whoever only reads, what was taken out of the page isn't there any more.
//! - Whoever deletes their account may have asked for their comments to go with their messages
//!   ([`take_out_departed`]).
//! - The word filter, time-outs, lockdowns and the rules count as for a message. Bots have no way
//!   in here.

use std::collections::HashSet;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    DocCommentId, DocCommentText, DocId, MAX_DOC_COMMENTS, MAX_DOC_COMMENTS_CHARS, Stays, UserId,
};
use yapp_protocol::docs_comments::{
    DocCommentDto, DocCommentsResponse, DocThreadDoneRequest, DocThreadDto, DocWords,
    NewDocCommentRequest, NewDocCommentResponse,
};
use yapp_protocol::docs_live::{DocEditedDto, DocSelection};
use yapp_protocol::http::UserDto;

use super::tree::View;
use super::{mentions, read};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::moderation::record_doc_comment_deleted;
use crate::profiles::user_dto;

/// How much of a thread's words is kept.
const MOST_WORDS: usize = 200;
/// A comment that's read counts as so many bytes besides its text ([`comments`]).
const ROW_COUNTS_AS: usize = 200;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/docs/{id}/comments",
            get(get_comments).post(post_comment),
        )
        .route("/v1/docs/{id}/comments/{comment}", delete(delete_comment))
        .route("/v1/docs/{id}/comments/{thread}/done", put(put_done))
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    thread: Option<Uuid>,
    text: String,
    words: String,
    from_char: Option<i32>,
    to_char: Option<i32>,
    as_of: i64,
    created_at: OffsetDateTime,
    done_at: Option<OffsetDateTime>,
    author_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_id: Option<Uuid>,
    bot: Option<bool>,
    done_by: Option<Uuid>,
    done_username: Option<String>,
    done_display_name: Option<String>,
    done_avatar_id: Option<Uuid>,
    done_bot: Option<bool>,
}

impl Row {
    fn at(&self) -> Option<DocSelection> {
        selection(self.from_char, self.to_char)
    }

    fn author(&self) -> Option<UserDto> {
        Some(user_dto(
            self.author_id?,
            self.username.clone()?,
            self.display_name.clone()?,
            self.avatar_id,
            self.bot.unwrap_or(false),
        ))
    }

    fn done_by(&self) -> Option<UserDto> {
        Some(user_dto(
            self.done_by?,
            self.done_username.clone()?,
            self.done_display_name.clone()?,
            self.done_avatar_id,
            self.done_bot.unwrap_or(false),
        ))
    }
}

fn selection(from: Option<i32>, to: Option<i32>) -> Option<DocSelection> {
    Some(DocSelection {
        from: usize::try_from(from?).ok()?,
        to: usize::try_from(to?).ok()?,
    })
}

fn stored(place: usize) -> i32 {
    i32::try_from(place).unwrap_or(i32::MAX)
}

/// `at` past those of `edits` after `as_of`. `None` once nothing of it is left.
fn moved(at: DocSelection, as_of: u64, edits: &[DocEditedDto]) -> Option<DocSelection> {
    let mut since = edits.iter().filter(|edit| edit.number > as_of);
    since.try_fold(at, |at, edit| {
        let at = at.moved_past(&edit.edit, Stays::Before);
        (at.from < at.to).then_some(at)
    })
}

/// The oldest edit that a thread of `doc` stands as of, if one is about some words.
pub(super) async fn oldest(db: &mut PgConnection, doc: DocId) -> Result<Option<u64>, AppError> {
    let oldest: Option<i64> = sqlx::query_scalar(
        "SELECT min(as_of) FROM doc_comments WHERE doc_id = $1 AND from_char IS NOT NULL",
    )
    .bind(doc.as_uuid())
    .fetch_one(db)
    .await?;
    Ok(oldest.and_then(|number| u64::try_from(number).ok()))
}

/// Have every thread of `doc` stand as of the edit `number`, past `edits`: all of them since the
/// [`oldest`]. If those aren't there any more, which shouldn't be, the threads are about the page:
/// a comment never keeps the page itself from being stored.
pub(super) async fn bring_along(
    db: &mut PgConnection,
    doc: DocId,
    number: u64,
    edits: Option<Vec<DocEditedDto>>,
) -> Result<(), AppError> {
    let rows: Vec<(Uuid, Option<i32>, Option<i32>, i64)> = sqlx::query_as(
        "SELECT id, from_char, to_char, as_of FROM doc_comments \
         WHERE doc_id = $1 AND from_char IS NOT NULL",
    )
    .bind(doc.as_uuid())
    .fetch_all(&mut *db)
    .await?;
    let moves = move || {
        let (mut ids, mut from, mut to) = (Vec::new(), Vec::new(), Vec::new());
        for (id, was_from, was_to, as_of) in rows {
            let as_of = u64::try_from(as_of).unwrap_or(0);
            let at = selection(was_from, was_to);
            let at = at.and_then(|at| moved(at, as_of, edits.as_deref()?));
            ids.push(id);
            from.push(at.map(|at| stored(at.from)));
            to.push(at.map(|at| stored(at.to)));
        }
        (ids, from, to)
    };
    let (ids, from, to) = apart(moves).await?;
    sqlx::query(
        "UPDATE doc_comments c SET from_char = n.from_char, to_char = n.to_char, as_of = $5 \
         FROM unnest($1::uuid[], $2::int[], $3::int[]) AS n(id, from_char, to_char) \
         WHERE c.id = n.id AND c.doc_id = $4",
    )
    .bind(ids)
    .bind(from)
    .bind(to)
    .bind(doc.as_uuid())
    .bind(i64::try_from(number).unwrap_or(i64::MAX))
    .execute(db)
    .await?;
    Ok(())
}

/// Everything said about `doc`, for `viewer`.
async fn comments(
    state: &AppState,
    viewer: UserId,
    doc: DocId,
) -> Result<DocCommentsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    let view = View::at(&mut conn, viewer, doc).await?;
    let manages = view.may_set_access(doc).is_ok();
    let sees_old_words = view.may_change(Some(doc)).is_ok();
    // All of it may be large, and is asked for again at each change.
    state.limit_doc_catching_up(viewer)?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.thread, c.text, c.words, c.from_char, c.to_char, c.as_of, \
             c.created_at, c.done_at, c.done_by, c.author_id, a.username, a.display_name, \
             a.avatar_id, a.kind = 'bot' AS bot, d.username AS done_username, \
             d.display_name AS done_display_name, d.avatar_id AS done_avatar_id, \
             d.kind = 'bot' AS done_bot \
             FROM doc_comments c LEFT JOIN users a ON a.id = c.author_id \
             LEFT JOIN users d ON d.id = c.done_by \
             WHERE c.doc_id = $1 ORDER BY c.created_at, c.id",
    )
    .bind(doc.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    drop(conn);
    let bytes = (rows.iter()).map(|row| row.text.len() + row.words.len() + ROW_COUNTS_AS);
    state.docs_live.has_read(viewer, bytes.sum());
    // After the rows: every edit since any of them is there.
    let placed = rows.iter().filter(|row| row.from_char.is_some());
    let oldest = placed
        .map(|row| u64::try_from(row.as_of).unwrap_or(0))
        .min();
    let (number, edits, text) = super::live::text_since(state, viewer, doc, oldest).await?;
    let said = Said {
        rows,
        edits,
        text,
        viewer,
        manages,
        sees_old_words,
    };
    // Every thread is moved past every edit since: with many of both that's a while.
    let threads = apart(move || said.threads()).await?;
    Ok(DocCommentsResponse { number, threads })
}

/// Do `work`, which takes the processor for a while, where nobody waits for it.
async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|e| AppError::Internal(e.into()))
}

/// What's said about a page, as it's stored, and for whom.
struct Said {
    rows: Vec<Row>,
    /// Those since the oldest of `rows`, if they're all there.
    edits: Option<Vec<DocEditedDto>>,
    text: String,
    viewer: UserId,
    manages: bool,
    sees_old_words: bool,
}

impl Said {
    fn threads(self) -> Vec<DocThreadDto> {
        let Said {
            rows,
            edits,
            text,
            viewer,
            manages,
            sees_old_words,
        } = self;
        let shown: Vec<char> = match sees_old_words {
            true => Vec::new(),
            false => text.chars().collect(),
        };
        let words_at = |at: Option<DocSelection>| -> String {
            let words = at.and_then(|at| shown.get(at.from..at.to));
            words.into_iter().flatten().take(MOST_WORDS).collect()
        };
        let own = |row: &Row| row.author_id == Some(viewer.as_uuid());
        // As in [`remove`]: with a first comment go its answers.
        let answered = |row: &Row| rows.iter().any(|r| r.thread == Some(row.id) && !own(r));
        let comment = |row: &Row| DocCommentDto {
            id: DocCommentId::from_uuid(row.id),
            author: row.author(),
            text: row.text.clone(),
            at: row.created_at,
            may_delete: manages || own(row) && !answered(row),
        };
        let first = rows.iter().filter(|row| row.thread.is_none());
        let threads = first.map(|first| {
            let answers = rows.iter().filter(|row| row.thread == Some(first.id));
            let as_of = u64::try_from(first.as_of).unwrap_or(0);
            // If those edits aren't there any more, it's still said.
            let at = first.at().zip(edits.as_deref());
            let at = at.and_then(|(at, edits)| moved(at, as_of, edits));
            DocThreadDto {
                id: DocCommentId::from_uuid(first.id),
                at,
                words: match sees_old_words {
                    true => first.words.clone(),
                    false => words_at(at),
                },
                done_at: first.done_at,
                done_by: first.done_by(),
                comments: std::iter::once(first).chain(answers).map(comment).collect(),
            }
        });
        threads.collect()
    }
}

/// Be the only one to change what's said about `doc` until `tx` ends, as `actor`, who sees it.
async fn in_turn(tx: &mut PgConnection, actor: UserId, doc: DocId) -> Result<View, AppError> {
    // First without waiting: only those who see it hold others up.
    View::at(&mut *tx, actor, doc).await?;
    super::live::hold(&mut *tx, doc).await?;
    // Now that it's their turn: they may have lost it while they waited, or it was deleted.
    View::at(tx, actor, doc).await
}

/// Add `req`'s comment to `doc`, by `author`. Who is mentioned in it is told, if they see it.
async fn add(
    state: &AppState,
    author: UserId,
    doc: DocId,
    req: NewDocCommentRequest,
) -> Result<NewDocCommentResponse, AppError> {
    let invalid = |e: String| AppError::InvalidRequest(e);
    let text = DocCommentText::parse(&req.text).map_err(|e| invalid(e.to_string()))?;
    if req.thread.is_some() && req.about.is_some() {
        return Err(invalid("an answer is about what its thread is".into()));
    }
    let mut conn = state.pool.acquire().await?;
    View::at(&mut conn, author, doc).await?.may_comment(doc)?;
    drop(conn);
    let (as_of, at, words) = match req.about {
        Some(about) => find_words(state, author, doc, about).await?,
        None => (0, None, String::new()),
    };
    let mut tx = state.pool.begin().await?;
    // One at a time, for the limit, and so that a thread doesn't go while it's answered.
    let view = in_turn(&mut tx, author, doc).await?;
    view.may_comment(doc)?;
    let texts = [text.as_str()];
    crate::word_filter::screen_name(&mut tx, author, view.workspace, &texts).await?;
    let known: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT doc_id, author_id FROM doc_comments WHERE id = $1")
            .bind(req.id.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(known) = known {
        return match known == (doc.as_uuid(), Some(author.as_uuid())) {
            // Sent again: the answer got lost.
            true => mentions::cant_see(&mut tx, &view, doc, text.as_str()).await,
            false => Err(invalid("another comment has this id".into())),
        }
        .map(|cant_see| NewDocCommentResponse { cant_see });
    }
    if let Some(thread) = req.thread {
        ensure_thread(&mut tx, doc, thread).await?;
    }
    let (count, chars): (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(char_length(text) + char_length(words)), 0) \
         FROM doc_comments WHERE doc_id = $1",
    )
    .bind(doc.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let new = text.as_str().chars().count() + words.chars().count();
    let chars = usize::try_from(chars).unwrap_or(usize::MAX);
    if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_DOC_COMMENTS
        || chars.saturating_add(new) > MAX_DOC_COMMENTS_CHARS
    {
        return Err(invalid(
            "there's too much said about this page: delete some of it first".into(),
        ));
    }
    sqlx::query(
        "INSERT INTO doc_comments \
         (id, doc_id, thread, author_id, text, words, from_char, to_char, as_of) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(req.id.as_uuid())
    .bind(doc.as_uuid())
    .bind(req.thread.map(|thread| thread.as_uuid()))
    .bind(author.as_uuid())
    .bind(text.as_str())
    .bind(words)
    .bind(at.map(|at| stored(at.from)))
    .bind(at.map(|at| stored(at.to)))
    .bind(i64::try_from(as_of).unwrap_or(i64::MAX))
    .execute(&mut *tx)
    .await?;
    let told = mentions::in_comment(&mut tx, &view, doc, (req.id, author), text.as_str()).await?;
    let cant_see = mentions::cant_see(&mut tx, &view, doc, text.as_str()).await?;
    tx.commit().await?;
    state.hub.doc_comments(doc);
    mentions::announce(state, &told);
    Ok(NewDocCommentResponse { cant_see })
}

/// Where the words `about` names stand now, as of which edit, and what they are.
async fn find_words(
    state: &AppState,
    author: UserId,
    doc: DocId,
    about: DocWords,
) -> Result<(u64, Option<DocSelection>, String), AppError> {
    let asked = DocSelection {
        from: about.from,
        to: about.to,
    };
    let (number, edits, text) = super::live::text_since(state, author, doc, Some(about.on)).await?;
    let edits = edits.ok_or(super::live::OPEN_AGAIN)?;
    let at = (asked.from < asked.to).then_some(asked);
    let at = at.and_then(|at| moved(at, about.on, &edits));
    let at = at
        .filter(|at| at.to <= text.chars().count())
        .ok_or({ AppError::Conflict("those words aren't there any more: choose them again") })?;
    let words = text.chars().skip(at.from).take(at.to - at.from);
    Ok((number, Some(at), words.take(MOST_WORDS).collect()))
}

async fn ensure_thread(
    tx: &mut PgConnection,
    doc: DocId,
    thread: DocCommentId,
) -> Result<(), AppError> {
    let is_there: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM doc_comments \
         WHERE id = $1 AND doc_id = $2 AND thread IS NULL)",
    )
    .bind(thread.as_uuid())
    .bind(doc.as_uuid())
    .fetch_one(tx)
    .await?;
    is_there.then_some(()).ok_or(AppError::NotFound)
}

/// Close `thread`, or open it again.
async fn set_done(
    state: &AppState,
    actor: UserId,
    (doc, thread): (DocId, DocCommentId),
    done: bool,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    in_turn(&mut tx, actor, doc).await?.may_comment(doc)?;
    ensure_thread(&mut tx, doc, thread).await?;
    let changed = sqlx::query(
        "UPDATE doc_comments SET done_at = CASE WHEN $2 THEN now() END, \
         done_by = CASE WHEN $2 THEN $3 END WHERE id = $1 AND (done_at IS NULL) = $2",
    )
    .bind(thread.as_uuid())
    .bind(done)
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if changed.rows_affected() > 0 {
        state.hub.doc_comments(doc);
    }
    Ok(())
}

/// Delete `comment` of `doc`, and what answers it. Someone's first comment that others answered
/// goes only with those who may delete the answers too. The audit log says whose went that
/// weren't `actor`'s own, each as a message's would.
async fn remove(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    comment: DocCommentId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let view = in_turn(&mut tx, actor, doc).await?;
    let manages = view.may_set_access(doc).is_ok();
    let authors: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, author_id FROM doc_comments WHERE doc_id = $1 AND (id = $2 OR thread = $2) \
         ORDER BY created_at, id",
    )
    .bind(doc.as_uuid())
    .bind(comment.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    let own = |(_, author): &(Uuid, Option<Uuid>)| *author == Some(actor.as_uuid());
    let first = authors.iter().find(|(id, _)| *id == comment.as_uuid());
    let first = first.ok_or(AppError::NotFound)?;
    if !manages && !own(first) {
        return Err(AppError::Forbidden);
    }
    if !manages && !authors.iter().all(own) {
        return Err(AppError::Conflict(
            "others answered this: mark it as done instead",
        ));
    }
    let told: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT m.user_id FROM doc_mentions m JOIN doc_comments c ON c.id = m.comment_id \
         WHERE c.id = $1 OR c.thread = $1",
    )
    .bind(comment.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    // Before anything goes: emptying an account that wrote or is mentioned here takes the account
    // first and its comments after. The other way round, the two could wait for each other.
    if !authors.iter().all(own) {
        let title = read(&mut tx, doc, None).await?.summary.title;
        for (_, author) in authors.iter().filter(|comment| !own(comment)) {
            let author = author.map(UserId::from_uuid);
            record_doc_comment_deleted(&mut tx, view.workspace, actor, author, &title, doc).await?;
        }
    }
    sqlx::query("DELETE FROM doc_comments WHERE id = $1")
        .bind(comment.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    state.hub.doc_comments(doc);
    let told: Vec<UserId> = told.into_iter().map(UserId::from_uuid).collect();
    mentions::announce(state, &told);
    Ok(())
}

/// What a comment says once its author's account is gone and took it along, where others
/// answered. It's without its author too: apps show it as from "Deleted account".
const DELETED: &str = "Deleted";

/// Take `author`'s comments out of `doc`: their account is gone and they asked for that. Whether
/// they still saw the page doesn't matter, nor that it's in the bin. What others said stays, also
/// under a thread that `author` began: its words go, and so does who it was. What others were told
/// of these comments has their line in it, and goes too.
pub(crate) async fn take_out_departed(
    state: &AppState,
    author: UserId,
    doc: DocId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    // So that nobody answers meanwhile. A page that's gone for good took its comments along.
    match super::live::hold(&mut tx, doc).await {
        Err(AppError::NotFound) => return Ok(()),
        held => held?,
    };
    let told: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM doc_mentions m USING doc_comments c \
         WHERE c.id = m.comment_id AND c.doc_id = $1 AND c.author_id = $2 RETURNING m.user_id",
    )
    .bind(doc.as_uuid())
    .bind(author.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE doc_comments c SET text = $3, author_id = NULL \
         WHERE c.doc_id = $1 AND c.author_id = $2 AND EXISTS (SELECT 1 FROM doc_comments a \
         WHERE a.thread = c.id AND a.author_id IS DISTINCT FROM $2)",
    )
    .bind(doc.as_uuid())
    .bind(author.as_uuid())
    .bind(DELETED)
    .execute(&mut *tx)
    .await?;
    // Each first one left has no answers but theirs.
    sqlx::query("DELETE FROM doc_comments WHERE doc_id = $1 AND author_id = $2")
        .bind(doc.as_uuid())
        .bind(author.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    state.hub.doc_comments(doc);
    let told: HashSet<UserId> = told.into_iter().map(UserId::from_uuid).collect();
    mentions::announce(state, &told.into_iter().collect::<Vec<_>>());
    Ok(())
}

/// `GET /v1/docs/{id}/comments`.
async fn get_comments(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<Json<DocCommentsResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    state.limit_doc_edits(session.user.id)?;
    Ok(Json(comments(&state, session.user.id, id).await?))
}

/// `POST /v1/docs/{id}/comments`.
async fn post_comment(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<NewDocCommentRequest>, JsonRejection>,
) -> Result<Json<NewDocCommentResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move { add(&state, session.user.id, id, req).await.map(Json) }).await
}

/// `PUT /v1/docs/{id}/comments/{thread}/done`.
async fn put_done(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((id, thread)): Path<(String, String)>,
    body: Result<Json<DocThreadDoneRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let which = (parse_id::<DocId>(&id)?, parse_id::<DocCommentId>(&thread)?);
    let Json(DocThreadDoneRequest { done }) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move { set_done(&state, session.user.id, which, done).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/docs/{id}/comments/{comment}`.
async fn delete_comment(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((id, comment)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let (id, comment) = (parse_id::<DocId>(&id)?, parse_id::<DocCommentId>(&comment)?);
    state.limit_change(session.user.id)?;
    to_the_end(async move { remove(&state, session.user.id, id, comment).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}
