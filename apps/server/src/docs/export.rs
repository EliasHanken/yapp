//! What somebody wrote in docs, for the export of their account (docs/plans/2026-12-27-docs.md,
//! "With an account"; [`crate::account::export`] writes it down).
//!
//! - **Theirs is every page they wrote in**, whoever else did: letters of several people can't be
//!   told apart for long. It's there as it is now, which they can read in the app; never an old
//!   version or an edit, as what was taken out of a page isn't there for its readers.
//! - **So is every page an agent of theirs made**, as it's theirs in the app too, and the pictures
//!   that agents they have now added to any of these pages.
//! - **Of comments, their own only**, on pages they see. The words one is about are the page's:
//!   those are told as the app tells them, to whoever may change it.
//! - Whether they see a page is asked of [`super::tree`], as everywhere: one that's closed to them,
//!   in the bin, or in a workspace they left isn't in it, nor that it's there.
//!
//! A workspace is read as it is at one moment, a page at a time.

use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde::Serialize;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{DocCommentId, DocId, DocPictureId, UserId, WorkspaceId};
use yapp_protocol::docs::{DocDto, picture_address};

use super::tree::View;
use super::{mentions, read, read_as};
use crate::app::AppState;
use crate::error::AppError;

/// A workspace they're in.
#[derive(Debug, Serialize, FromRow)]
pub(crate) struct Place {
    id: Uuid,
    pub(crate) name: String,
}

/// The workspaces `user` is in, all of them: leaving out those without docs would say of the others
/// that there are some, also where they see none.
pub(crate) async fn places(pool: &PgPool, user: UserId) -> Result<Vec<Place>, AppError> {
    let places = sqlx::query_as(
        "SELECT w.id, w.name FROM memberships m JOIN workspaces w ON w.id = m.workspace_id \
         WHERE m.user_id = $1 ORDER BY lower(w.name), w.id",
    );
    Ok(places.bind(user.as_uuid()).fetch_all(pool).await?)
}

/// What one person wrote in the docs of one workspace, being read.
pub(crate) struct Wrote {
    tx: Transaction<'static, Postgres>,
    view: View,
    user: UserId,
    /// Those not read yet.
    pages: std::vec::IntoIter<DocId>,
}

/// A page or folder of theirs, as they see it now.
#[derive(Debug, Serialize)]
pub(crate) struct Page {
    #[serde(flatten)]
    pub(crate) doc: DocDto,
    you_wrote_in: Vec<Version>,
    /// The server can't put its text together, for the app neither.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unreadable: bool,
}

/// A version they wrote in, or the one to come, and since when.
#[derive(Debug, Serialize, FromRow)]
struct Version {
    version: i32,
    #[serde(with = "time::serde::rfc3339")]
    since: OffsetDateTime,
}

/// A picture that they or an agent of theirs added to a page.
#[derive(Debug, FromRow)]
pub(crate) struct Picture {
    pub(crate) id: Uuid,
    pub(crate) size: i64,
    pub(crate) content_type: String,
}

/// A comment they wrote.
#[derive(Debug, Serialize)]
pub(crate) struct Comment {
    id: DocCommentId,
    page: PageNamed,
    /// The comment it answers; missing for the first of a thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    thread: Option<DocCommentId>,
    /// The page's words it's about, for those who may change the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    about: Option<String>,
    text: String,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    /// When its thread was closed.
    #[serde(with = "time::serde::rfc3339::option")]
    done_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize)]
struct PageNamed {
    id: DocId,
    title: String,
}

#[derive(FromRow)]
struct CommentRow {
    id: Uuid,
    doc_id: Uuid,
    title: String,
    thread: Option<Uuid>,
    words: String,
    text: String,
    created_at: OffsetDateTime,
    done_at: Option<OffsetDateTime>,
}

impl Wrote {
    /// By `user` in `place`; `None` if they aren't in it any more.
    pub(crate) async fn open(
        pool: &PgPool,
        user: UserId,
        place: &Place,
    ) -> Result<Option<Wrote>, AppError> {
        let mut tx = pool.begin().await?;
        // What they see and what's in it have to be of the same moment.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let view = match View::of(&mut tx, user, WorkspaceId::from_uuid(place.id)).await {
            Ok(view) => view,
            Err(AppError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let ids: Vec<Uuid> = sqlx::query_scalar(concat!(
            "SELECT d.id FROM workspace_docs d \
             JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
             WHERE d.workspace_id = $1 AND (d.made_by = $2 \
             OR EXISTS (SELECT 1 FROM workspace_doc_authors a \
             WHERE a.doc_id = d.id AND a.user_id = $2))",
            super::by_title!(),
        ))
        .bind(place.id)
        .bind(user.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
        let mut pages: Vec<DocId> = ids.into_iter().map(DocId::from_uuid).collect();
        pages.retain(|doc| view.item(*doc).is_ok());
        Ok(Some(Wrote {
            tx,
            view,
            user,
            pages: pages.into_iter(),
        }))
    }

    /// The next page of theirs, by title; none at the end.
    pub(crate) async fn next_page(&mut self) -> Result<Option<Page>, AppError> {
        let Some(id) = self.pages.next() else {
            return Ok(None);
        };
        let (doc, unreadable) = match read_as(&mut self.tx, &self.view, id, None).await {
            Ok(doc) => (doc, false),
            // The rest is still theirs. Not what its newest version says: that may have been taken
            // out since.
            Err(AppError::Conflict(_)) => {
                let doc = read(&mut self.tx, id, None).await?;
                let text = String::new();
                (DocDto { text, ..doc }, true)
            }
            Err(e) => return Err(e),
        };
        let you_wrote_in = sqlx::query_as(
            "SELECT version, at AS since FROM workspace_doc_authors \
             WHERE doc_id = $1 AND user_id = $2 ORDER BY version",
        )
        .bind(id.as_uuid())
        .bind(self.user.as_uuid())
        .fetch_all(&mut *self.tx)
        .await?;
        Ok(Some(Page {
            doc,
            you_wrote_in,
            unreadable,
        }))
    }

    /// The pictures that they and their agents added, and that `page` shows.
    pub(crate) async fn pictures(&mut self, page: &Page) -> Result<Vec<Picture>, AppError> {
        let mut pictures: Vec<Picture> = sqlx::query_as(
            "SELECT id, size, content_type FROM workspace_doc_pictures \
             WHERE doc_id = $1 AND (added_by = $2 \
             OR added_by IN (SELECT bot_id FROM agents WHERE owner_id = $2)) \
             ORDER BY created_at, id",
        )
        .bind(page.doc.summary.id.as_uuid())
        .bind(self.user.as_uuid())
        .fetch_all(&mut *self.tx)
        .await?;
        let shown = |id| (page.doc.text).contains(&picture_address(DocPictureId::from_uuid(id)));
        pictures.retain(|picture| shown(picture.id));
        Ok(pictures)
    }

    /// Their comments on pages they see, oldest first.
    pub(crate) fn comments(&mut self) -> BoxStream<'_, Result<Comment, sqlx::Error>> {
        let view = &self.view;
        let seen: Vec<Uuid> = view.seen().map(|doc| doc.as_uuid()).collect();
        let rows = sqlx::query_as::<_, CommentRow>(
            "SELECT c.id, c.doc_id, v.title, c.thread, c.words, c.text, c.created_at, c.done_at \
             FROM doc_comments c JOIN workspace_docs d ON d.id = c.doc_id \
             JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
             WHERE c.author_id = $1 AND c.doc_id = ANY($2) ORDER BY c.created_at, c.id",
        )
        .bind(self.user.as_uuid())
        .bind(seen)
        .fetch(&mut *self.tx);
        let comment = |row: CommentRow| {
            let page = DocId::from_uuid(row.doc_id);
            // As in [`super::comments`].
            let sees_old_words = view.may_change(Some(page)).is_ok();
            Comment {
                id: DocCommentId::from_uuid(row.id),
                page: PageNamed {
                    id: page,
                    title: row.title,
                },
                thread: row.thread.map(DocCommentId::from_uuid),
                about: (sees_old_words && !row.words.is_empty()).then_some(row.words),
                text: row.text,
                at: row.created_at,
                done_at: row.done_at,
            }
        };
        rows.map(move |row| row.map(comment)).boxed()
    }
}

/// Where they were mentioned in docs, as in Activity. Not the line, which somebody else wrote.
#[derive(Debug, Serialize)]
pub(crate) struct Mention {
    page: PageNamed,
    workspace_id: WorkspaceId,
    /// In a comment of this thread, and not in the page itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    thread: Option<DocCommentId>,
    by: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    done: bool,
}

pub(crate) async fn mentioned(state: &AppState, user: UserId) -> Result<Vec<Mention>, AppError> {
    let listed = mentions::mentions(state, user).await?.mentions.into_iter();
    let mention = listed.map(|mention| Mention {
        page: PageNamed {
            id: mention.doc_id,
            title: mention.title,
        },
        workspace_id: mention.workspace_id,
        thread: mention.thread,
        by: mention.by.map(|by| by.username),
        at: mention.at,
        done: mention.done,
    });
    Ok(mention.collect())
}
