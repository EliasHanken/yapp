//! Pictures in a doc (`docs.pictures.v1`, docs/plans/2026-12-27-docs.md): added by those who
//! may change it, agents among them (`agents.pages.v1`), seen by whoever sees it, by their own
//! address too, whatever a text elsewhere names. Checked and cleaned of hidden notes as every
//! picture is ([`crate::pictures`]).
//!
//! One stays while its doc, any kept version of it or a comment there names it, so an old one still
//! shows what it did. One that none names, taken out long ago or never saved, goes when it's a day
//! old ([`sweep`]).

use std::collections::{HashMap, HashSet};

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

/// The pictures older than `$1` hours that nothing on their page names, with the page and its newest
/// version: of every page, or of `$2` alone, where only versions after `$3` are looked at.
///
/// Each text is read once at most, however many pictures its page has: what follows each "yapp:" in
/// it is a name. First what the page says now, which names nearly all of them, and older versions
/// only where one is missing there. Looking for each picture in each version took seconds for a
/// page with thousands.
///
/// None of a page with edits that aren't in its stored text yet: what it says isn't known here. It's
/// stored when they pause, or when somebody opens the page after the server stopped.
const UNUSED: &str = "WITH old AS MATERIALIZED ( \
       SELECT p.id, p.doc_id, d.version FROM workspace_doc_pictures p \
       JOIN workspace_docs d ON d.id = p.doc_id \
       WHERE p.created_at < now() - make_interval(hours => $1) AND ($2::uuid IS NULL OR d.id = $2) \
       AND NOT EXISTS (SELECT 1 FROM workspace_doc_edits e WHERE e.doc_id = d.id AND e.number > \
         coalesce((SELECT t.number FROM workspace_doc_texts t WHERE t.doc_id = d.id), 0)) \
     ), pages AS MATERIALIZED (SELECT DISTINCT doc_id, version FROM old \
     ), now_named AS MATERIALIZED ( \
       SELECT DISTINCT doc_id, left(part, 36) AS id FROM ( \
         SELECT doc_id, body FROM pages JOIN workspace_doc_versions USING (doc_id, version) \
         UNION ALL SELECT doc_id, body FROM pages JOIN workspace_doc_texts USING (doc_id) \
         UNION ALL SELECT doc_id, words || ' ' || text FROM pages JOIN doc_comments USING (doc_id) \
       ) texts, string_to_table(body, 'yapp:') part \
     ), missing AS MATERIALIZED (SELECT * FROM old WHERE NOT EXISTS ( \
       SELECT 1 FROM now_named n WHERE n.doc_id = old.doc_id AND n.id = old.id::text) \
     ), once_named AS MATERIALIZED ( \
       SELECT DISTINCT v.doc_id, left(part, 36) AS id \
       FROM (SELECT DISTINCT doc_id, version FROM missing) m \
       JOIN workspace_doc_versions v ON v.doc_id = m.doc_id AND v.version <> m.version \
         AND v.version > $3, string_to_table(v.body, 'yapp:') part \
     ) SELECT id, doc_id, version FROM missing WHERE NOT EXISTS ( \
       SELECT 1 FROM once_named n WHERE n.doc_id = missing.doc_id AND n.id = missing.id::text)";

async fn unused(
    db: &mut PgConnection,
    page: Option<Uuid>,
    after: i32,
) -> Result<Vec<(Uuid, Uuid, i32)>, AppError> {
    let unused = sqlx::query_as(UNUSED).bind(UNSENT_TTL_HOURS);
    Ok(unused.bind(page).bind(after).fetch_all(db).await?)
}

/// Delete the pictures that nothing on their page names, once they're as old as an upload that's
/// never sent may get. Returns how many.
pub(crate) async fn sweep(state: &AppState) -> Result<usize, AppError> {
    // First without holding anybody up: this may read all versions of many pages.
    let mut conn = state.pool.acquire().await?;
    let mut pages: HashMap<(Uuid, i32), Vec<Uuid>> = HashMap::new();
    for (id, page, version) in unused(&mut conn, None, 0).await? {
        pages.entry((page, version)).or_default().push(id);
    }
    drop(conn);
    let mut gone = 0;
    for ((page, version), mut ids) in pages {
        let mut tx = state.pool.begin().await?;
        // Nobody writes on the page now, so nobody uses one of them while it goes. What was written
        // since is in what can change and in newer versions: only those are read again.
        sqlx::query("SELECT 1 FROM workspace_docs WHERE id = $1 FOR UPDATE")
            .bind(page)
            .execute(&mut *tx)
            .await?;
        let still = unused(&mut tx, Some(page), version).await?;
        let still: HashSet<Uuid> = still.into_iter().map(|(id, ..)| id).collect();
        ids.retain(|id| still.contains(id));
        sqlx::query("DELETE FROM workspace_doc_pictures WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        attachments::unlist(&mut tx, &ids).await?;
        tx.commit().await?;
        gone += ids.len();
    }
    attachments::delete_unlisted(state).await?;
    Ok(gone)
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;
    use sqlx::PgPool;

    use super::*;

    /// How many rows of `table` a plan read, in all its parts.
    fn read(plan: &Value, table: &str) -> f64 {
        let parts = plan["Plans"].as_array().into_iter().flatten();
        let here = match plan["Relation Name"] == table {
            true => {
                let of = |name: &str| plan[name].as_f64().unwrap_or(0.0);
                let each = of("Actual Rows") + of("Rows Removed by Filter");
                (each + of("Rows Removed by Join Filter")) * of("Actual Loops")
            }
            false => 0.0,
        };
        here + parts.map(|part| read(part, table)).sum::<f64>()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_versions_arent_read_again_for_each_picture(pool: PgPool) {
        sqlx::raw_sql(
            "INSERT INTO workspaces (id, name) VALUES (gen_random_uuid(), 'Kitchen'); \
             INSERT INTO workspace_docs (id, workspace_id, version) \
                 SELECT gen_random_uuid(), id, 20 FROM workspaces; \
             INSERT INTO workspace_doc_versions (doc_id, version, title, body) \
                 SELECT id, n, 'Map', 'yapp:' || id FROM workspace_docs, generate_series(1, 20) n",
        )
        .execute(&pool)
        .await
        .unwrap();
        for pictures in [1, 500] {
            sqlx::query(
                "INSERT INTO workspace_doc_pictures \
                 (id, doc_id, size, content_type, width, height, created_at) \
                 SELECT gen_random_uuid(), id, 1, 'image/png', 1, 1, now() - interval '2 days' \
                 FROM workspace_docs, generate_series(1, $1)",
            )
            .bind(pictures)
            .execute(&pool)
            .await
            .unwrap();
            let explain = format!("EXPLAIN (ANALYZE, FORMAT JSON) {UNUSED}");
            let plan: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(explain))
                .bind(UNSENT_TTL_HOURS)
                .bind(None::<Uuid>)
                .bind(0)
                .fetch_one(&pool)
                .await
                .unwrap();
            let read = read(&plan[0]["Plan"], "workspace_doc_versions");
            // Once for the newest one and once for the older ones.
            assert!((20.0..=40.0).contains(&read), "{pictures} pictures: {read}");
        }
    }
}
