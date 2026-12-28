//! Mentions in docs and in comments on them (`docs.comments.v1`, docs/plans/2026-12-27-docs.md,
//! slice 16): `@name`, as in a message. Everyone and roles can't be mentioned here.
//!
//! - Someone is told **once a page**, when writing pauses, and once a comment; never at each
//!   save. With the line it's in, and by who wrote the name.
//! - **Only if they see the doc** and there's no block between them and who wrote it. Whether they
//!   see it is asked again whenever they read the list, so losing the doc takes it away. Whoever
//!   loses it, or sees it again, is told to read the list ([`tell_who_sees_others`]). When their
//!   roles changed they hear that instead (`directory.changed`), and read it then too.
//! - Someone who can't see it isn't told, and may be later: a page is looked at again at its next
//!   pause.

use std::collections::HashMap;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    DocCommentId, DocId, DocMentionId, UserId, WorkspaceId, mention_spans, mentioned_names,
};
use yapp_protocol::docs_comments::{
    CantSeeQuery, CantSeeResponse, DocMentionDoneRequest, DocMentionDto, DocMentionsResponse,
};
use yapp_protocol::docs_live::DocEditedDto;
use yapp_protocol::http::UserDto;

use super::tree::View;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::profiles::user_dto;

/// How much of the line is kept.
const MOST_LINE: usize = 200;
/// The newest so many are listed.
const LISTED: i64 = 200;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/docs/{id}/cant-see", get(get_cant_see))
        .route("/v1/account/doc-mentions", get(get_mentions))
        .route("/v1/account/doc-mentions/{id}", put(put_done))
}

#[derive(FromRow)]
struct Member {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
}

impl Member {
    fn id(&self) -> UserId {
        UserId::from_uuid(self.id)
    }

    fn dto(self) -> UserDto {
        user_dto(
            self.id,
            self.username,
            self.display_name,
            self.avatar_id,
            false,
        )
    }
}

/// The members of `workspace` among `names`, as [`mentioned_names`] gives them. No bots.
async fn members(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    names: &[String],
) -> Result<Vec<Member>, AppError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id FROM users u \
         JOIN memberships m ON m.user_id = u.id AND m.workspace_id = $1 \
         WHERE u.username = ANY($2) AND u.kind <> 'bot' ORDER BY u.username",
    )
    .bind(workspace.as_uuid())
    .bind(names)
    .fetch_all(db)
    .await?)
}

/// `members`, by whether they see `doc`.
async fn by_sight(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    doc: DocId,
    members: Vec<Member>,
) -> Result<(Vec<Member>, Vec<Member>), AppError> {
    if members.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let users = members.iter().map(Member::id).collect();
    let views = View::of_each(db, users, workspace).await?;
    let sees = |member: &Member| {
        let view = views.get(&member.id());
        view.is_some_and(|view| view.item(doc).is_ok())
    };
    Ok(members.into_iter().partition(sees))
}

/// Whom `text` mentions of those who can't see `doc`, for someone with `view`, who can.
pub(super) async fn cant_see(
    db: &mut PgConnection,
    view: &View,
    doc: DocId,
    text: &str,
) -> Result<Vec<UserDto>, AppError> {
    let members = members(&mut *db, view.workspace, &mentioned_names(text)).await?;
    let (_, cant) = by_sight(db, view.workspace, doc, members).await?;
    Ok(cant.into_iter().map(Member::dto).collect())
}

/// Write down who is mentioned in `text`, by whoever `by` says wrote their name: everyone it
/// wasn't said of before.
async fn note(
    db: &mut PgConnection,
    (workspace, doc): (WorkspaceId, DocId),
    comment: Option<DocCommentId>,
    text: &str,
    by: impl Fn(&str) -> Option<UserId>,
) -> Result<Vec<UserId>, AppError> {
    let mut members = members(&mut *db, workspace, &mentioned_names(text)).await?;
    let ids: Vec<Uuid> = members.iter().map(|member| member.id).collect();
    let told: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM doc_mentions \
         WHERE doc_id = $1 AND comment_id IS NOT DISTINCT FROM $2 AND user_id = ANY($3)",
    )
    .bind(doc.as_uuid())
    .bind(comment.map(|id| id.as_uuid()))
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    // A page is looked at again and again, and what each of them sees is much to read.
    members.retain(|member| !told.contains(&member.id));
    let (see, _) = by_sight(&mut *db, workspace, doc, members).await?;
    let mut told = Vec::new();
    for member in see {
        let by = by(&member.username);
        if by == Some(member.id()) {
            continue;
        }
        let added: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO doc_mentions (id, doc_id, user_id, comment_id, by_id, line) \
             SELECT $1, $2, $3, $4, $5, $6 WHERE NOT EXISTS (SELECT 1 FROM user_blocks \
             WHERE (blocker_id = $3 AND blocked_id = $5) OR (blocker_id = $5 AND blocked_id = $3)) \
             ON CONFLICT (doc_id, user_id, comment_id) DO NOTHING RETURNING user_id",
        )
        .bind(DocMentionId::new().as_uuid())
        .bind(doc.as_uuid())
        .bind(member.id)
        .bind(comment.map(|id| id.as_uuid()))
        .bind(by.map(|by| by.as_uuid()))
        .bind(line_with(text, &member.username))
        .fetch_optional(&mut *db)
        .await?;
        told.extend(added.map(UserId::from_uuid));
    }
    Ok(told)
}

/// Those newly mentioned in the comment `id` by `author`.
pub(super) async fn in_comment(
    db: &mut PgConnection,
    view: &View,
    doc: DocId,
    (id, author): (DocCommentId, UserId),
    text: &str,
) -> Result<Vec<UserId>, AppError> {
    note(db, (view.workspace, doc), Some(id), text, |_| Some(author)).await
}

/// Those newly mentioned in the page `doc`, which says `text` after `edits`, its newest ones.
/// `last` wrote before those.
pub(super) async fn in_page(
    db: &mut PgConnection,
    place: (WorkspaceId, DocId),
    text: &str,
    edits: &[DocEditedDto],
    last: Option<UserId>,
) -> Result<Vec<UserId>, AppError> {
    let by = |username: &str| {
        let (range, _) = first_mention(text, username)?;
        // Whoever wrote its last letter.
        let end = text[..range.end].chars().count().checked_sub(1)?;
        who_wrote(edits, end).or(last)
    };
    note(db, place, None, text, by).await
}

fn first_mention<'t>(text: &'t str, username: &str) -> Option<(std::ops::Range<usize>, &'t str)> {
    mention_spans(text).find(|(_, name)| name.eq_ignore_ascii_case(username))
}

/// The line of `text` that mentions `username`, around the name if it's long.
fn line_with(text: &str, username: &str) -> String {
    let Some((range, _)) = first_mention(text, username) else {
        return String::new();
    };
    let start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[range.end..].find('\n');
    let line = &text[start..end.map_or(text.len(), |i| range.end + i)];
    let before = text[start..range.start].chars().count();
    let from = (before + 40).saturating_sub(MOST_LINE);
    line.chars().skip(from).take(MOST_LINE).collect()
}

/// Who wrote the letter at `at` in the text after `edits`, if it was in one of them.
fn who_wrote(edits: &[DocEditedDto], mut at: usize) -> Option<UserId> {
    for edit in edits.iter().rev() {
        match edit.edit.before(at) {
            Some(before) => at = before,
            None => return edit.user_id,
        }
    }
    None
}

/// The tree was as `was` has it, and what happened to `docs` is committed: tell those who lost one
/// that mentions them, or see it again, that their list is another one. That says no more, and
/// nobody else is told: not whoever saw neither before nor after, or they'd learn that something
/// is there.
pub(super) async fn tell_who_sees_others(state: &AppState, was: &View, docs: &[DocId]) {
    match who_sees_others(state, was, docs).await {
        Ok(users) => announce(state, &users),
        // It's done all the same. Their apps ask again once Activity is opened.
        Err(e) => tracing::warn!(error = %e, "telling who lost a doc that mentions them failed"),
    }
}

async fn who_sees_others(
    state: &AppState,
    was: &View,
    docs: &[DocId],
) -> Result<Vec<UserId>, AppError> {
    let mut conn = state.pool.acquire().await?;
    let docs: Vec<Uuid> = docs.iter().map(|doc| doc.as_uuid()).collect();
    // As their list has them: none by someone with a block between them.
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT m.user_id, m.doc_id FROM doc_mentions m \
         WHERE m.doc_id = ANY($1) AND m.done_at IS NULL AND NOT EXISTS (SELECT 1 FROM user_blocks \
         WHERE (blocker_id = m.user_id AND blocked_id = m.by_id) \
         OR (blocker_id = m.by_id AND blocked_id = m.user_id))",
    )
    .bind(docs)
    .fetch_all(&mut *conn)
    .await?;
    let mut theirs: HashMap<UserId, Vec<DocId>> = HashMap::new();
    for (user, doc) in rows {
        let docs = theirs.entry(UserId::from_uuid(user)).or_default();
        docs.push(DocId::from_uuid(doc));
    }
    if theirs.is_empty() {
        return Ok(Vec::new());
    }
    let users = theirs.keys().copied().collect();
    let now = View::of_each(&mut conn, users, was.workspace).await?;
    let differs = |(user, docs): (UserId, Vec<DocId>)| {
        let now = now.get(&user)?;
        was.differs_for(now, docs).then_some(user)
    };
    Ok(theirs.into_iter().filter_map(differs).collect())
}

/// Tell each of `users`' devices to read their list again.
pub(super) fn announce(state: &AppState, users: &[UserId]) {
    for user in users {
        state.hub.doc_mentions(*user);
    }
}

/// Where `me` was mentioned, in docs they see.
async fn mentions(state: &AppState, me: UserId) -> Result<DocMentionsResponse, AppError> {
    #[derive(FromRow)]
    struct Row {
        id: Uuid,
        doc_id: Uuid,
        workspace_id: Uuid,
        title: String,
        thread: Option<Uuid>,
        line: String,
        at: OffsetDateTime,
        done: bool,
        by_id: Option<Uuid>,
        username: Option<String>,
        display_name: Option<String>,
        avatar_id: Option<Uuid>,
        bot: Option<bool>,
    }
    let mut tx = state.pool.begin().await?;
    // What they see and what's in it have to be of the same moment.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let places: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT d.workspace_id FROM doc_mentions m JOIN workspace_docs d ON d.id = m.doc_id \
         WHERE m.user_id = $1",
    )
    .bind(me.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    let mut seen: Vec<Uuid> = Vec::new();
    for place in places {
        match View::of(&mut tx, me, WorkspaceId::from_uuid(place)).await {
            Ok(view) => seen.extend(view.seen().map(|doc| doc.as_uuid())),
            Err(AppError::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, m.doc_id, d.workspace_id, v.title, coalesce(c.thread, c.id) AS thread, \
         m.line, m.at, m.done_at IS NOT NULL AS done, m.by_id, u.username, u.display_name, \
         u.avatar_id, u.kind = 'bot' AS bot \
         FROM doc_mentions m JOIN workspace_docs d ON d.id = m.doc_id \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         LEFT JOIN doc_comments c ON c.id = m.comment_id LEFT JOIN users u ON u.id = m.by_id \
         WHERE m.user_id = $1 AND m.doc_id = ANY($3) AND NOT EXISTS (SELECT 1 FROM user_blocks \
         WHERE (blocker_id = $1 AND blocked_id = m.by_id) \
         OR (blocker_id = m.by_id AND blocked_id = $1)) \
         ORDER BY m.at DESC, m.id DESC LIMIT $2",
    )
    .bind(me.as_uuid())
    .bind(LISTED)
    .bind(seen)
    .fetch_all(&mut *tx)
    .await?;
    drop(tx);
    let dto = |row: Row| {
        let by = (row.by_id.zip(row.username).zip(row.display_name)).map(|((id, name), shown)| {
            user_dto(id, name, shown, row.avatar_id, row.bot.unwrap_or(false))
        });
        DocMentionDto {
            id: DocMentionId::from_uuid(row.id),
            doc_id: DocId::from_uuid(row.doc_id),
            workspace_id: WorkspaceId::from_uuid(row.workspace_id),
            title: row.title,
            thread: row.thread.map(DocCommentId::from_uuid),
            by,
            line: row.line,
            at: row.at,
            done: row.done,
        }
    };
    let mentions = rows.into_iter().map(dto).collect();
    Ok(DocMentionsResponse { mentions })
}

async fn set_done(
    state: &AppState,
    me: UserId,
    mention: DocMentionId,
    done: bool,
) -> Result<(), AppError> {
    let found = sqlx::query(
        "UPDATE doc_mentions SET done_at = CASE WHEN $3 THEN coalesce(done_at, now()) END \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(mention.as_uuid())
    .bind(me.as_uuid())
    .bind(done)
    .execute(&state.pool)
    .await?;
    if found.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    announce(state, &[me]);
    Ok(())
}

/// `GET /v1/docs/{id}/cant-see`.
async fn get_cant_see(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    query: Result<Query<CantSeeQuery>, QueryRejection>,
) -> Result<Json<CantSeeResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Query(CantSeeQuery { names }) =
        query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    state.limit_doc_edits(session.user.id)?;
    // Read as mentions are, so that the same names count.
    let text: String = names.split(',').map(|name| format!("@{name} ")).collect();
    // What each of them sees is looked at.
    for _ in mentioned_names(&text) {
        state.limit_doc_edits(session.user.id)?;
    }
    let mut conn = state.pool.acquire().await?;
    let view = View::at(&mut conn, session.user.id, id).await?;
    let people = cant_see(&mut conn, &view, id, &text).await?;
    Ok(Json(CantSeeResponse { people }))
}

/// `GET /v1/account/doc-mentions`.
async fn get_mentions(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<DocMentionsResponse>, AppError> {
    state.limit_doc_edits(session.user.id)?;
    Ok(Json(mentions(&state, session.user.id).await?))
}

/// `PUT /v1/account/doc-mentions/{id}`.
async fn put_done(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<DocMentionDoneRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocMentionId>(&id)?;
    let Json(DocMentionDoneRequest { done }) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move { set_done(&state, session.user.id, id, done).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}
