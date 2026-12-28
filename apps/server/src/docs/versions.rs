//! The versions of a doc: which are kept for History, and who wrote each.
//!
//! - **Everybody who wrote** since the version before is one of its authors. They're noted as
//!   they write ([`wrote`]), under the number the next version will have.

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{DocId, DocTitle, MAX_DOC_VERSIONS, UserId};
use yapp_protocol::docs::{DocSummaryDto, MAX_AUTHORS_NAMED};

use crate::error::AppError;
use crate::profiles::user_dto;

/// `user` wrote something in `doc` that will be in its next version.
pub(super) async fn wrote(db: &mut PgConnection, doc: DocId, user: UserId) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO workspace_doc_authors (doc_id, version, user_id) \
         SELECT id, version + 1, $2 FROM workspace_docs WHERE id = $1 ON CONFLICT DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(user.as_uuid())
    .execute(db)
    .await?;
    Ok(())
}

/// What was written in `doc` since its version `newest` was all undone: nobody wrote the next one
/// yet.
pub(super) async fn wrote_nothing(
    db: &mut PgConnection,
    doc: DocId,
    newest: i32,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM workspace_doc_authors WHERE doc_id = $1 AND version > $2")
        .bind(doc.as_uuid())
        .bind(newest)
        .execute(db)
        .await?;
    Ok(())
}

/// Add a version to `doc`, after `newest` (0 for a new doc), saved by `by`, and let go of the
/// oldest. Answers with everyone who wrote it.
pub(super) async fn add(
    db: &mut PgConnection,
    doc: DocId,
    newest: i32,
    (title, body): (&DocTitle, &str),
    by: Option<UserId>,
) -> Result<Vec<UserId>, AppError> {
    let next = newest + 1;
    sqlx::query(
        "INSERT INTO workspace_doc_versions (doc_id, version, title, body, changed_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .bind(title.as_str())
    .bind(body)
    .bind(by.map(|by| by.as_uuid()))
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO workspace_doc_authors (doc_id, version, user_id) \
         SELECT $1, $2, $3 WHERE $3 IS NOT NULL ON CONFLICT DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .bind(by.map(|by| by.as_uuid()))
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE workspace_docs SET version = $2 WHERE id = $1")
        .bind(doc.as_uuid())
        .bind(next)
        .execute(&mut *db)
        .await?;
    let authors: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_doc_authors WHERE doc_id = $1 AND version = $2 ORDER BY at",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .fetch_all(&mut *db)
    .await?;
    thin(db, doc, next).await?;
    Ok(authors.into_iter().map(UserId::from_uuid).collect())
}

/// Let go of the oldest.
async fn thin(db: &mut PgConnection, doc: DocId, newest: i32) -> Result<(), AppError> {
    let last = newest - i32::try_from(MAX_DOC_VERSIONS).unwrap_or(i32::MAX);
    for sql in [
        "DELETE FROM workspace_doc_authors WHERE doc_id = $1 AND version <= $2",
        "DELETE FROM workspace_doc_versions WHERE doc_id = $1 AND version <= $2",
    ] {
        sqlx::query(sql)
            .bind(doc.as_uuid())
            .bind(last)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// Say in each of `docs` who wrote it, where that's more than whoever wrote last: them first, then
/// the others in the order they began. `since` says of each whether it's told as it is after its
/// version: then it's the authors of the one to come.
pub(super) async fn name_authors(
    db: &mut PgConnection,
    docs: &mut [DocSummaryDto],
    since: Vec<bool>,
) -> Result<(), AppError> {
    #[derive(FromRow)]
    struct Row {
        nth: i32,
        among: i64,
        id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
        bot: bool,
    }
    let version = |(doc, since): (&DocSummaryDto, bool)| {
        i32::try_from(doc.version + u32::from(since)).unwrap_or(i32::MAX)
    };
    let ids: Vec<Uuid> = docs.iter().map(|doc| doc.id.as_uuid()).collect();
    let versions: Vec<i32> = docs.iter().zip(since).map(version).collect();
    let last = docs.iter().map(|doc| doc.changed_by.as_ref());
    let last: Vec<Option<Uuid>> = last.map(|by| by.map(|by| by.id.as_uuid())).collect();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT nth, among, id, username, display_name, avatar_id, bot FROM ( \
             SELECT k.nth::int AS nth, count(*) OVER w AS among, \
             row_number() OVER (w ORDER BY u.id IS NOT DISTINCT FROM k.last DESC, a.at, u.id) \
                 AS place, \
             u.id IS NOT DISTINCT FROM k.last AS is_last, \
             u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot \
             FROM unnest($1::uuid[], $2::int[], $3::uuid[]) \
                 WITH ORDINALITY AS k (doc_id, version, last, nth) \
             JOIN workspace_doc_authors a ON a.doc_id = k.doc_id AND a.version = k.version \
             JOIN users u ON u.id = a.user_id WINDOW w AS (PARTITION BY k.nth) \
         ) named WHERE (among > 1 OR NOT is_last) AND place <= $4 ORDER BY nth, place",
    )
    .bind(&ids)
    .bind(&versions)
    .bind(&last)
    .bind(i64::try_from(MAX_AUTHORS_NAMED).unwrap_or(i64::MAX))
    .fetch_all(db)
    .await?;
    let mut named: HashMap<i32, Vec<Row>> = HashMap::new();
    for row in rows {
        named.entry(row.nth).or_default().push(row);
    }
    for (doc, nth) in docs.iter_mut().zip(1..) {
        let Some(rows) = named.remove(&nth) else {
            continue;
        };
        let among = rows.first().map_or(0, |row| row.among);
        doc.more_authors = u32::try_from(among).unwrap_or(u32::MAX) - rows.len() as u32;
        let dto = |r: Row| user_dto(r.id, r.username, r.display_name, r.avatar_id, r.bot);
        doc.authors = rows.into_iter().map(dto).collect();
    }
    Ok(())
}
