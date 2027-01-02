//! A workspace's docs (docs/plans/2026-12-27-docs.md, `docs.v1`): pages of Markdown, each
//! with its newest versions, in a tree with folders (`docs.tree.v1`, [`tree`]).
//!
//! - Every member reads them, and those who may `ManageSettings` make, change, move and delete
//!   them, unless it's set otherwise on them or on what they're in (`docs.access.v1`,
//!   [`access`]). Audited by title.
//! - Making, moving and deleting something changes what it's in, too. Deleting takes along
//!   what's inside, if whoever does it was told how much that is. What they don't see in it
//!   isn't deleted, nor mentioned: it takes the place of what was.
//! - What somebody moves or deletes opens nothing in it that they don't see: nobody sees or
//!   changes that afterwards who couldn't before ([`tree::View::held_when_moved`]).
//! - Old versions, with the pictures only they show, are for those who may change the doc. Whoever
//!   reads it gets what it says now.
//! - A save names the version it was written on: `Conflict` unless that's the newest, so
//!   nobody's words are lost to someone who hadn't seen them.
//! - Only a server whose operator says so has them (`--docs`): without it none of this runs.
//! - Search is in what the docs somebody sees say now ([`search`]).
//! - A doc you don't see, as one of a workspace you aren't in, is `NotFound`, as one that
//!   doesn't exist.

pub(crate) mod access;
pub(crate) mod agents;
pub(crate) mod bin;
pub(crate) mod comments;
pub(crate) mod export;
pub mod live;
pub(crate) mod mentions;
pub(crate) mod named;
pub(crate) mod pictures;
pub(crate) mod search;
mod tree;
mod versions;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    DocEditId, DocId, DocKind, DocText, DocTitle, MAX_DOC_CHARS, MAX_DOC_TITLE_CHARS, MAX_DOCS,
    MAX_DOCS_IN_ALL, UserId, WorkspaceId,
};
use yapp_protocol::docs::{
    DeleteDocQuery, DocDto, DocSummaryDto, DocVersionsResponse, DocsResponse, MoveDocRequest,
    NewDocRequest, SaveDocRequest,
};
use yapp_protocol::http::AuditAction;

use self::tree::View;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::hub::DocListsNow;
use crate::moderation::{BanLock, lock_bans, record_doc};
use crate::profiles::user_dto;

/// Largest request with a doc in it: the longest text in letters of four bytes, and room for
/// its title and what JSON writes around it.
pub const MAX_BODY_BYTES: usize = MAX_DOC_CHARS * 4 + 56 * 1024;

/// SQL: a [`DocRow`] for each version `v` of a doc `d`, but for its text. Where [`from_docs!`]
/// found that more was written since, who did and when.
macro_rules! doc_columns {
    () => {
        "SELECT d.id, d.workspace_id, d.kind, d.parent_id, v.version, v.title, \
         coalesce(t.changed_at, v.changed_at) AS changed_at, u.id AS by_id, \
         u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot, \
         t.doc_id IS NOT NULL AS changed_since"
    };
}

/// SQL: where [`doc_columns!`] come from. `$as_it_is` is whether what was typed since the version
/// counts.
macro_rules! from_docs {
    ($as_it_is:literal) => {
        concat!(
            " FROM workspace_docs d JOIN workspace_doc_versions v ON v.doc_id = d.id \
             LEFT JOIN workspace_doc_texts t ON t.doc_id = d.id AND t.since IS NOT NULL AND ",
            $as_it_is,
            " LEFT JOIN users u \
             ON u.id = CASE WHEN t.doc_id IS NULL THEN v.changed_by ELSE t.changed_by END "
        )
    };
}

/// SQL: docs `d` with their versions `v` by title, as the database sorts words, but that the first
/// four numbers in a title count as numbers: 6 is before 60. They're filled up with zeros for that,
/// so one can be as long as a title ([`MAX_DOC_TITLE_CHARS`]). It's four and not all of them, as a
/// thousand titles full of numbers would keep the database busy at each question for the list.
macro_rules! by_title {
    () => {
        " ORDER BY (SELECT concat(n[1], lpad(nullif(n[2], ''), 80, '0'), \
         n[3], lpad(nullif(n[4], ''), 80, '0'), n[5], lpad(nullif(n[6], ''), 80, '0'), \
         n[7], lpad(nullif(n[8], ''), 80, '0'), n[9]) FROM regexp_match(lower(v.title), \
         '^([^0-9]*)([0-9]*)([^0-9]*)([0-9]*)([^0-9]*)([0-9]*)([^0-9]*)([0-9]*)(.*)$') n), \
         lower(v.title), d.id"
    };
}
const _: () = assert!(
    MAX_DOC_TITLE_CHARS <= 80,
    "by_title! fills numbers up to 80"
);
use by_title;

#[derive(sqlx::FromRow)]
struct DocRow {
    id: Uuid,
    workspace_id: Uuid,
    kind: String,
    parent_id: Option<Uuid>,
    version: i32,
    title: String,
    changed_at: OffsetDateTime,
    by_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_id: Option<Uuid>,
    bot: Option<bool>,
    /// Those say who wrote after `version`, and when.
    changed_since: bool,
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
            kind: DocKind::parse(&r.kind).unwrap_or(DocKind::Unknown),
            parent: r.parent_id.map(DocId::from_uuid),
            title: r.title,
            version: u32::try_from(r.version).unwrap_or(0),
            changed_by,
            changed_at: r.changed_at,
            authors: Vec::new(),
            more_authors: 0,
            closed: false,
            may_change: None,
            may_delete: None,
        }
    }
}

/// `rows`, with everybody who wrote each.
async fn summaries(
    db: &mut PgConnection,
    rows: Vec<DocRow>,
) -> Result<Vec<DocSummaryDto>, AppError> {
    let since = rows.iter().map(|row| row.changed_since).collect();
    let mut docs: Vec<DocSummaryDto> = rows.into_iter().map(DocSummaryDto::from).collect();
    versions::name_authors(db, &mut docs, since).await?;
    Ok(docs)
}

/// What there is to know of each of `docs` but its text, in no order. Those that are gone are
/// left out.
async fn without_text(
    db: &mut PgConnection,
    docs: &[Uuid],
) -> Result<Vec<DocSummaryDto>, AppError> {
    let rows: Vec<DocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        from_docs!("true"),
        "WHERE d.id = ANY($1) AND v.version = d.version",
    ))
    .bind(docs)
    .fetch_all(&mut *db)
    .await?;
    summaries(db, rows).await
}

#[derive(sqlx::FromRow)]
struct WholeDocRow {
    #[sqlx(flatten)]
    row: DocRow,
    body: String,
}

impl View {
    /// `doc`, with what it is to them.
    fn told(&self, doc: DocSummaryDto) -> DocSummaryDto {
        let item = self.item(doc.id);
        DocSummaryDto {
            closed: item.is_ok_and(|item| item.seen_by.is_some()),
            may_change: Some(match self.is_agent() {
                true => self.agent_may_change(doc.id).is_ok(),
                false => self.may_change(Some(doc.id)).is_ok(),
            }),
            may_delete: Some(self.may_delete_it(doc.id).is_ok()),
            ..doc
        }
    }
}

/// `workspace`'s docs by title, for `viewer`; `NotFound` outside it. An app that doesn't know
/// trees gets no folders: they'd be empty pages to it.
pub async fn docs(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
    knows_trees: bool,
) -> Result<DocsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let view = View::of(&mut conn, viewer, workspace).await?;
    let rows: Vec<DocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        from_docs!("true"),
        "WHERE d.workspace_id = $1 AND v.version = d.version",
        by_title!(),
    ))
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(DocsResponse {
        docs: (summaries(&mut conn, rows).await?.into_iter())
            .filter(|doc| view.item(doc.id).is_ok())
            .filter(|doc| knows_trees || doc.kind.is_page())
            .map(|doc| view.told(doc))
            .collect(),
        may_write: view.may_change(None).is_ok(),
        may_set_access: Some(view.manages()),
    })
}

/// `doc` as it is now, with what's typed in it, or as `version` left it; and what it is to whoever
/// `view` is for.
async fn read_as(
    db: &mut PgConnection,
    view: &View,
    doc: DocId,
    version: Option<i32>,
) -> Result<DocDto, AppError> {
    let read = read(&mut *db, doc, version).await?;
    let mut says = DocDto {
        summary: view.told(read.summary),
        ..read
    };
    if version.is_none() && says.summary.kind.is_page() {
        let now = live::text_now(db, doc).await?;
        (says.text, says.number) = (now.text, Some(now.number));
    }
    Ok(says)
}

/// `doc` as its newest version has it, or as `version` left it.
async fn read(db: &mut PgConnection, doc: DocId, version: Option<i32>) -> Result<DocDto, AppError> {
    let row: Option<WholeDocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        ", v.body",
        from_docs!("$2::int IS NULL"),
        "WHERE d.id = $1 AND v.version = coalesce($2, d.version)",
    ))
    .bind(doc.as_uuid())
    .bind(version)
    .fetch_optional(&mut *db)
    .await?;
    let WholeDocRow { row, body } = row.ok_or(AppError::NotFound)?;
    let summary = summaries(db, vec![row]).await?.pop();
    Ok(DocDto {
        summary: summary.ok_or(AppError::NotFound)?,
        text: body,
        number: None,
    })
}

/// `doc` as it is now, for `viewer`. Reading makes no version.
pub async fn doc(pool: &PgPool, viewer: UserId, doc: DocId) -> Result<DocDto, AppError> {
    let mut tx = pool.begin().await?;
    // The text, its number and its version have to be of the same moment.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let view = View::at(&mut tx, viewer, doc).await?;
    read_as(&mut tx, &view, doc, None).await
}

/// `doc` as `version` left it, while that's kept, for `viewer`, who has to be allowed to change it:
/// what was taken out of a page is no longer there for those who read it.
pub async fn old_doc(
    pool: &PgPool,
    viewer: UserId,
    doc: DocId,
    version: u32,
) -> Result<DocDto, AppError> {
    let version = i32::try_from(version).map_err(|_| AppError::NotFound)?;
    let mut conn = pool.acquire().await?;
    let view = View::at(&mut conn, viewer, doc).await?;
    view.may_change(Some(doc))?;
    read_as(&mut conn, &view, doc, Some(version)).await
}

/// The kept versions of `doc`, newest first, for `viewer`, as in [`old_doc`].
pub async fn versions(
    pool: &PgPool,
    viewer: UserId,
    doc: DocId,
) -> Result<DocVersionsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let view = View::at(&mut conn, viewer, doc).await?;
    view.may_change(Some(doc))?;
    let rows: Vec<DocRow> = sqlx::query_as(concat!(
        doc_columns!(),
        from_docs!("false"),
        "WHERE d.id = $1 ORDER BY v.version DESC",
    ))
    .bind(doc.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let changed_since = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_doc_texts \
         WHERE doc_id = $1 AND since IS NOT NULL)",
    )
    .bind(doc.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    Ok(DocVersionsResponse {
        versions: summaries(&mut conn, rows).await?,
        changed_since,
    })
}

fn parsed(title: &str, text: &str) -> Result<(DocTitle, DocText), AppError> {
    let title = DocTitle::parse(title).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let text = DocText::parse(text).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    Ok((title, text))
}

/// A folder has no text of its own.
fn ensure_fits(kind: DocKind, text: &DocText) -> Result<(), AppError> {
    match kind.is_page() || text.as_str().is_empty() {
        true => Ok(()),
        false => Err(AppError::InvalidRequest(
            "a folder has no text of its own".into(),
        )),
    }
}

/// There's room for `more` docs in `place` among those that `view`'s person made: everyone may
/// make some, and nobody fills the workspace's.
fn ensure_share(view: &View, place: Option<DocId>, more: usize) -> Result<(), AppError> {
    match view.share_left(place) {
        Some(left) if left < more => Err(AppError::InvalidRequest(
            "you've made a lot of docs here: delete one first".into(),
        )),
        _ => Ok(()),
    }
}

/// `view`'s person doesn't see too many docs to have `more`. Those who manage the workspace go on up
/// to what it holds in all: others can't fill it for them.
fn ensure_few(view: &View, more: usize) -> Result<(), AppError> {
    match view.manages() || view.count() + more <= MAX_DOCS {
        true => Ok(()),
        false => Err(AppError::InvalidRequest(format!(
            "there are at most {MAX_DOCS} docs: delete one first"
        ))),
    }
}

/// `view`'s person may put one more doc into `place`, and there's room for it.
fn ensure_room(view: &View, place: Option<DocId>) -> Result<(), AppError> {
    view.may_put(place, 1)?;
    ensure_few(view, 1)?;
    // Without a number: with it, it would say how many there are that they don't see.
    if view.count_of_all() >= MAX_DOCS_IN_ALL {
        return Err(AppError::InvalidRequest(
            "there's no room for more docs here".into(),
        ));
    }
    ensure_share(view, place, 1)
}

/// A doc to make, once it's known that it may be.
struct NewDoc<'a> {
    workspace: WorkspaceId,
    kind: DocKind,
    parent: Option<DocId>,
    title: &'a DocTitle,
    text: &'a DocText,
    /// Whose it is: it counts among what they made, and they may delete it.
    made_by: UserId,
    /// Who wrote it, for History and the log.
    written_by: UserId,
    /// An agent's request for it.
    request: Option<DocEditId>,
}

/// What's to be told of a new doc, once it's committed.
struct News {
    mentioned: Vec<UserId>,
    lists: DocListsNow,
}

impl News {
    fn tell(self, state: &AppState) {
        mentions::announce(state, &self.mentioned);
        state.hub.doc_added(&self.lists);
    }
}

impl NewDoc<'_> {
    /// Store it. The caller holds the workspace's turn, and commits.
    async fn put(
        &self,
        state: &AppState,
        tx: &mut PgConnection,
    ) -> Result<(DocId, News), AppError> {
        let (doc, workspace, by) = (DocId::new(), self.workspace, self.written_by);
        let (title, text) = (self.title, self.text.as_str());
        sqlx::query(
            "INSERT INTO workspace_docs \
             (id, workspace_id, kind, parent_id, made_by, made_by_request) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(doc.as_uuid())
        .bind(workspace.as_uuid())
        .bind(self.kind.as_str())
        .bind(self.parent.map(|p| p.as_uuid()))
        .bind(self.made_by.as_uuid())
        .bind(self.request.map(|r| r.as_uuid()))
        .execute(&mut *tx)
        .await?;
        versions::add(&mut *tx, doc, 0, (title, text), Some(by)).await?;
        // From then on [`live`] does it, whenever it keeps the text.
        search::keep(&mut *tx, doc, text).await?;
        let action = AuditAction::DocAdded;
        record_doc(&mut *tx, workspace, by, action, title.as_str(), doc).await?;
        let wrote = mentions::Wrote::One(by);
        let mentioned = mentions::in_page(&mut *tx, (workspace, doc), (0, text), wrote).await?;
        let lists = live::lists_now(state, tx, workspace, vec![doc]).await?;
        Ok((doc, News { mentioned, lists }))
    }
}

/// Make a doc in `workspace`, or in one of its docs, as `actor`.
pub async fn add(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    req: &NewDocRequest,
) -> Result<DocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    ensure_fits(req.kind, &text)?;
    let mut tx = state.pool.begin().await?;
    // First without waiting: only those who may make one hold others up.
    let before = View::of(&mut tx, actor, workspace).await?;
    before.may_change(req.parent)?;
    // One at a time per workspace, so that two can't both be the last one allowed, and what
    // it's made in stays where it is.
    lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let view = View::of(&mut tx, actor, workspace).await?;
    ensure_room(&view, req.parent)?;
    let new = NewDoc {
        workspace,
        kind: req.kind,
        parent: req.parent,
        title: &title,
        text: &text,
        made_by: actor,
        written_by: actor,
        request: None,
    };
    let (doc, news) = new.put(state, &mut tx).await?;
    let view = View::at(&mut tx, actor, doc).await?;
    let made = read_as(&mut tx, &view, doc, None).await?;
    tx.commit().await?;
    news.tell(state);
    Ok(made)
}

/// Save `doc` as `actor` wrote it on the version `req` names: `Conflict` unless that's the
/// newest. Saving what's there already changes nothing. A page's text is [`live`]'s; a folder
/// has its title only.
pub async fn save(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    req: &SaveDocRequest,
) -> Result<DocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    let mut tx = state.pool.begin().await?;
    // First without waiting: only those who may change it hold others up.
    let view = View::at(&mut tx, actor, doc).await?;
    view.may_change(Some(doc))?;
    if view.item(doc)?.kind.is_page() {
        drop(tx);
        return live::save(state, actor, doc, req).await;
    }
    // One save at a time, so versions go up by one. It may have been deleted since.
    let newest: Option<i32> =
        sqlx::query_scalar("SELECT version FROM workspace_docs WHERE id = $1 FOR NO KEY UPDATE")
            .bind(doc.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let newest = newest.ok_or(AppError::NotFound)?;
    let view = View::at(&mut tx, actor, doc).await?;
    view.may_change(Some(doc))?;
    ensure_fits(view.item(doc)?.kind, &text)?;
    if i64::from(newest) != i64::from(req.version) {
        return Err(AppError::Conflict(
            "someone else changed this doc while you were writing",
        ));
    }
    let was = read_as(&mut tx, &view, doc, None).await?;
    if was.summary.title == title.as_str() && was.text == text.as_str() {
        return Ok(was);
    }
    versions::add(&mut tx, doc, newest, (&title, text.as_str()), Some(actor)).await?;
    let detail = match was.summary.title == title.as_str() {
        true => title.as_str().to_owned(),
        false => format!("{} to {}", was.summary.title, title.as_str()),
    };
    let action = AuditAction::DocChanged;
    record_doc(&mut tx, view.workspace, actor, action, &detail, doc).await?;
    let saved = read_as(&mut tx, &view, doc, None).await?;
    tx.commit().await?;
    let title = Some(saved.summary.title.clone());
    state.hub.doc_changed(view.workspace, doc, title);
    Ok(saved)
}

async fn put_into(db: &mut PgConnection, doc: DocId, to: Option<DocId>) -> Result<(), AppError> {
    sqlx::query("UPDATE workspace_docs SET parent_id = $2 WHERE id = $1")
        .bind(doc.as_uuid())
        .bind(to.map(|t| t.as_uuid()))
        .execute(db)
        .await?;
    Ok(())
}

/// Put `doc`, with everything in it, into `to` (`None`: the top), as `actor`.
pub async fn move_to(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    to: Option<DocId>,
) -> Result<(), AppError> {
    // First without waiting: only those who may move it hold others up.
    let before = View::now_at(state, actor, doc).await?;
    before.may_move(doc, to)?;
    let _turn = state.docs_live.deciding(before.workspace).await;
    let mut tx = state.pool.begin().await?;
    let view = View::in_turn_at(&mut tx, actor, doc).await?;
    view.may_move(doc, to)?;
    if view.parent(doc) == to {
        return Ok(());
    }
    // Also what's in the bin and would come back there, and what's in that.
    let all = View::with_bin(&mut tx, actor, view.workspace).await?;
    let moving: Vec<DocId> = std::iter::once(doc).chain(all.inside(doc)).collect();
    let mut changed = vec![doc];
    for unseen in all.unseen_in(&moving) {
        if let Some(held) = all.held_when_moved(unseen, doc, to) {
            access::hold(&mut tx, actor, view.workspace, unseen, &held).await?;
            changed.push(unseen);
        }
    }
    put_into(&mut tx, doc, to).await?;
    // Not from where to where: those are other docs, which may be closed to whoever reads it.
    let title = read(&mut tx, doc, None).await?.summary.title;
    let action = AuditAction::DocMoved;
    record_doc(&mut tx, view.workspace, actor, action, &title, doc).await?;
    let seen = live::Seen::after(state, &mut tx, view.workspace, changed).await?;
    tx.commit().await?;
    seen.take_hold(state);
    mentions::tell_who_sees_others(state, &view, &view.whole(doc)).await;
    Ok(())
}

/// Put `doc` and everything in it into the [`bin`], as `actor`, who was told that this is `inside`
/// others.
pub async fn delete(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    inside: usize,
) -> Result<(), AppError> {
    // First without waiting: only those who may delete it hold others up.
    let before = View::now_at(state, actor, doc).await?;
    before.may_delete(doc)?;
    let _turn = state.docs_live.deciding(before.workspace).await;
    let mut tx = state.pool.begin().await?;
    let view = View::in_turn_at(&mut tx, actor, doc).await?;
    let going = view.may_delete(doc)?;
    if going.len() != inside + 1 {
        return Err(AppError::Conflict(
            "what's inside it isn't what you were told: look at the docs again first",
        ));
    }
    let ids: Vec<Uuid> = going.iter().map(|d| d.as_uuid()).collect();
    // After whoever is saving one, so the log has the title it had last.
    sqlx::query("SELECT 1 FROM workspace_docs WHERE id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    let moved_up = view.unseen_in(&going);
    for unseen in moved_up.iter().copied() {
        let to = view.parent(doc);
        put_into(&mut tx, unseen, to).await?;
        // What goes may be all that keeps some from it.
        if let Some(held) = view.held_when_moved(unseen, unseen, to) {
            access::hold(&mut tx, actor, view.workspace, unseen, &held).await?;
        }
        let title = read(&mut tx, unseen, None).await?.summary.title;
        let action = AuditAction::DocMoved;
        record_doc(&mut tx, view.workspace, actor, action, &title, unseen).await?;
    }
    for gone in going {
        let title = read(&mut tx, gone, None).await?.summary.title;
        let action = AuditAction::DocDeleted;
        record_doc(&mut tx, view.workspace, actor, action, &title, gone).await?;
    }
    bin::put_in(&mut tx, actor, (&view, doc), &ids).await?;
    let seen = live::Seen::after(state, &mut tx, view.workspace, moved_up).await?;
    tx.commit().await?;
    seen.take_hold(state);
    mentions::tell_who_sees_others(state, &view, &view.whole(doc)).await;
    Ok(())
}

/// The routes of docs, but for [`uploads`].
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/workspaces/{id}/docs",
            get(get_docs)
                .post(post_doc)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route(
            "/v1/docs/{id}",
            get(get_doc)
                .put(put_doc)
                .delete(delete_doc)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/v1/docs/{id}/place", put(put_place))
        .route("/v1/docs/{id}/restore", post(bin::post_restore))
        .route("/v1/workspaces/{id}/docs/bin", get(bin::get))
        .route("/v1/workspaces/{id}/docs/search", get(search::get))
        .route("/v1/docs/{id}/access", get(access::get).put(access::put))
        .route("/v1/docs/{id}/pictures/{picture}", get(pictures::get))
        .route("/v1/docs/{id}/versions", get(get_versions))
        .route("/v1/docs/{id}/versions/{version}", get(get_version))
        .merge(live::http::routes())
        .merge(comments::routes())
        .merge(mentions::routes())
}

/// The route files are sent to, for the router without the others' limits.
pub(crate) fn uploads() -> Router<AppState> {
    Router::new().route("/v1/docs/{id}/pictures", post(pictures::post))
}

/// `GET /v1/workspaces/{id}/docs`.
pub async fn get_docs(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<DocsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let me = session.user.id;
    Ok(Json(
        docs(&state.pool, me, workspace, features.docs_tree).await?,
    ))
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
    state.limit_change(session.user.id)?;
    state.limit_doc_chars(session.user.id, req.text.chars().count())?;
    to_the_end(async move {
        let made = add(&state, session.user.id, workspace, &req).await?;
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
    Ok(Json(doc(&state.pool, session.user.id, id).await?))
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
    state.limit_change(session.user.id)?;
    state.limit_doc_chars(session.user.id, req.text.chars().count())?;
    to_the_end(async move { Ok(Json(save(&state, session.user.id, id, &req).await?)) }).await
}

/// `PUT /v1/docs/{id}/place`.
pub async fn put_place(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<MoveDocRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        move_to(&state, session.user.id, id, req.parent).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/docs/{id}`.
pub async fn delete_doc(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    query: Result<Query<DeleteDocQuery>, QueryRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Query(DeleteDocQuery { inside }) =
        query.map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        delete(&state, session.user.id, id, inside).await?;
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
    let was = old_doc(&state.pool, session.user.id, id, version).await?;
    Ok(Json(was))
}
