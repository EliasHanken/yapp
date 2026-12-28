//! What's stored of docs people write in: each edit as it comes, the whole text now and then,
//! and versions for History.

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{
    DocEdit, DocEditId, DocId, DocKind, DocText, DocTitle, MAX_DOC_VERSIONS, UserId, WorkspaceId,
};
use yapp_protocol::docs_live::DocEditedDto;

use crate::error::AppError;

/// A doc as it's stored, before the edits after `number`.
pub(super) struct Stored {
    pub(super) kind: DocKind,
    pub(super) number: i64,
    pub(super) body: String,
    pub(super) in_version: i64,
}

pub(super) async fn stored(db: &mut PgConnection, doc: DocId) -> Result<Stored, AppError> {
    #[derive(FromRow)]
    struct Row {
        kind: String,
        number: Option<i64>,
        body: String,
        in_version: Option<i64>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT d.kind, t.number, coalesce(t.body, v.body) AS body, t.in_version \
         FROM workspace_docs d \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         LEFT JOIN workspace_doc_texts t ON t.doc_id = d.id WHERE d.id = $1",
    )
    .bind(doc.as_uuid())
    .fetch_optional(db)
    .await?;
    let row = row.ok_or(AppError::NotFound)?;
    Ok(Stored {
        kind: DocKind::parse(&row.kind).unwrap_or(DocKind::Unknown),
        number: row.number.unwrap_or(0),
        body: row.body,
        in_version: row.in_version.unwrap_or(0),
    })
}

/// The kept edits of `doc` after `after`, in order: the first `most` of them, and no more than
/// weigh `bytes` as they're stored.
pub(super) async fn edits_after(
    db: &mut PgConnection,
    doc: DocId,
    after: i64,
    (most, bytes): (i64, i64),
) -> Result<Vec<DocEditedDto>, AppError> {
    let rows: Vec<(i64, Uuid, Option<Uuid>, Json<DocEdit>)> = sqlx::query_as(
        "SELECT number, edit_id, user_id, edit FROM ( \
             SELECT number, edit_id, user_id, edit, sum(octet_length(edit::text)) \
                 OVER (ORDER BY number ROWS UNBOUNDED PRECEDING) AS so_far \
             FROM workspace_doc_edits WHERE doc_id = $1 AND number > $2 \
             ORDER BY number LIMIT $3 \
         ) e WHERE so_far <= $4 ORDER BY number",
    )
    .bind(doc.as_uuid())
    .bind(after)
    .bind(most)
    .bind(bytes)
    .fetch_all(db)
    .await?;
    let dto = |(number, id, user, edit): (i64, Uuid, Option<Uuid>, Json<DocEdit>)| DocEditedDto {
        number: u64::try_from(number).unwrap_or(0),
        id: DocEditId::from_uuid(id),
        user_id: user.map(UserId::from_uuid),
        edit: edit.0,
    };
    Ok(rows.into_iter().map(dto).collect())
}

/// Who made the edit `id` of `doc`, if there is one and their account is.
pub(super) async fn edit_by(
    db: &mut PgConnection,
    doc: DocId,
    id: DocEditId,
) -> Result<Option<UserId>, AppError> {
    let by: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_doc_edits WHERE doc_id = $1 AND edit_id = $2",
    )
    .bind(doc.as_uuid())
    .bind(id.as_uuid())
    .fetch_optional(db)
    .await?;
    Ok(by.flatten().map(UserId::from_uuid))
}

/// Who made the last edit in the stored text of `doc`.
pub(super) async fn last_by(db: &mut PgConnection, doc: DocId) -> Result<Option<UserId>, AppError> {
    let by: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT changed_by FROM workspace_doc_texts WHERE doc_id = $1")
            .bind(doc.as_uuid())
            .fetch_optional(db)
            .await?;
    Ok(by.flatten().map(UserId::from_uuid))
}

pub(super) async fn workspace_of(
    db: &mut PgConnection,
    doc: DocId,
) -> Result<WorkspaceId, AppError> {
    let place: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM workspace_docs WHERE id = $1")
            .bind(doc.as_uuid())
            .fetch_optional(db)
            .await?;
    place.map(WorkspaceId::from_uuid).ok_or(AppError::NotFound)
}

/// Whether `doc` has edits that are in no version, and its newest is older than `age`.
pub(super) async fn is_behind(
    db: &mut PgConnection,
    doc: DocId,
    age: std::time::Duration,
) -> Result<bool, AppError> {
    let behind = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_doc_texts t JOIN workspace_docs d ON d.id = t.doc_id \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         WHERE t.doc_id = $1 AND t.since IS NOT NULL \
         AND v.changed_at <= now() - make_interval(secs => $2))",
    )
    .bind(doc.as_uuid())
    .bind(age.as_secs_f64())
    .fetch_one(db)
    .await?;
    Ok(behind)
}

/// Keep `edit` as the next one of `doc`. False if one with its id is there already.
pub(super) async fn add_edit(
    db: &mut PgConnection,
    doc: DocId,
    edit: &DocEditedDto,
) -> Result<bool, AppError> {
    let added = sqlx::query(
        "INSERT INTO workspace_doc_edits (doc_id, number, user_id, edit_id, edit) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (doc_id, edit_id) DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(i64::try_from(edit.number).unwrap_or(i64::MAX))
    .bind(edit.user_id.map(|user| user.as_uuid()))
    .bind(edit.id.as_uuid())
    .bind(Json(&edit.edit))
    .execute(db)
    .await;
    match added {
        Ok(added) => Ok(added.rows_affected() == 1),
        // The doc was deleted meanwhile.
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => Err(AppError::NotFound),
        Err(e) => Err(e.into()),
    }
}

/// A doc's text as of an edit, to be kept between versions.
pub(super) struct TextNow<'a> {
    pub(super) number: i64,
    pub(super) body: &'a str,
    pub(super) in_version: i64,
    pub(super) by: Option<UserId>,
}

/// Keep the whole text of `doc`.
pub(super) async fn keep_text(
    db: &mut PgConnection,
    doc: DocId,
    now: &TextNow<'_>,
) -> Result<(), AppError> {
    let kept = sqlx::query(
        "INSERT INTO workspace_doc_texts \
         (doc_id, number, body, in_version, since, changed_at, changed_by) \
         VALUES ($1, $2, $3, $4, CASE WHEN $2 > $4 THEN now() END, now(), $5) \
         ON CONFLICT (doc_id) DO UPDATE SET number = EXCLUDED.number, body = EXCLUDED.body, \
         in_version = EXCLUDED.in_version, changed_at = EXCLUDED.changed_at, \
         changed_by = EXCLUDED.changed_by, since = CASE WHEN EXCLUDED.since IS NOT NULL \
         THEN coalesce(workspace_doc_texts.since, EXCLUDED.since) END",
    )
    .bind(doc.as_uuid())
    .bind(now.number)
    .bind(now.body)
    .bind(now.in_version)
    .bind(now.by.map(|user| user.as_uuid()))
    .execute(db)
    .await;
    match kept {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => Err(AppError::NotFound),
        Err(e) => Err(e.into()),
    }
}

/// Be the only one to make a version of `doc`, or to change what's said about it, until `tx` ends.
pub(in crate::docs) async fn hold(tx: &mut PgConnection, doc: DocId) -> Result<i32, AppError> {
    let held: Option<i32> =
        sqlx::query_scalar("SELECT version FROM workspace_docs WHERE id = $1 FOR NO KEY UPDATE")
            .bind(doc.as_uuid())
            .fetch_optional(tx)
            .await?;
    held.ok_or(AppError::NotFound)
}

/// The newest version of `doc`: its number, title and text. Held until the transaction ends, so
/// that versions go up by one.
pub(super) async fn newest_version(
    tx: &mut PgConnection,
    doc: DocId,
) -> Result<(i32, DocTitle, String), AppError> {
    let version = hold(&mut *tx, doc).await?;
    let (title, body): (String, String) = sqlx::query_as(
        "SELECT title, body FROM workspace_doc_versions WHERE doc_id = $1 AND version = $2",
    )
    .bind(doc.as_uuid())
    .bind(version)
    .fetch_one(tx)
    .await?;
    let title = DocTitle::parse(&title).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    Ok((version, title, body))
}

/// Add a version to `doc`, after `newest`, and let go of the oldest.
pub(super) async fn add_version(
    tx: &mut PgConnection,
    doc: DocId,
    newest: i32,
    (title, body): (&DocTitle, &str),
    by: Option<UserId>,
) -> Result<(), AppError> {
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
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE workspace_docs SET version = $2 WHERE id = $1")
        .bind(doc.as_uuid())
        .bind(next)
        .execute(&mut *tx)
        .await?;
    let kept = i32::try_from(MAX_DOC_VERSIONS).unwrap_or(i32::MAX);
    sqlx::query("DELETE FROM workspace_doc_versions WHERE doc_id = $1 AND version <= $2")
        .bind(doc.as_uuid())
        .bind(next - kept)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether `stored`, a text as people left it, says the same as `text`, which is tidied up.
pub(super) fn says_the_same(stored: &str, text: &DocText) -> bool {
    stored == text.as_str() || DocText::parse(stored).is_ok_and(|s| s == *text)
}

/// The docs with edits that are in no version yet, where writing paused for `pause` or has gone
/// on for `longest`.
pub(super) async fn due_for_a_version(
    db: &mut PgConnection,
    pause: std::time::Duration,
    longest: std::time::Duration,
) -> Result<Vec<DocId>, AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT doc_id FROM workspace_doc_texts WHERE since IS NOT NULL \
         AND (changed_at <= now() - make_interval(secs => $1) \
              OR since <= now() - make_interval(secs => $2)) ORDER BY since LIMIT 100",
    )
    .bind(pause.as_secs_f64())
    .bind(longest.as_secs_f64())
    .fetch_all(db)
    .await?;
    Ok(ids.into_iter().map(DocId::from_uuid).collect())
}

/// Let go of the oldest edits of each doc that has more than weigh `bytes`, if it was written in
/// lately: nothing else makes them more. Those that aren't in the stored text yet stay. They may be
/// in no version yet: what an older app saves on the one before them is refused then, as when
/// someone else saved first.
///
/// How far to go is worked out before anything is deleted. In one query with the rest, Postgres may
/// do it again for each edit, which takes minutes for a page with many.
pub(super) async fn forget_most_edits(db: &mut PgConnection, bytes: i64) -> Result<u64, AppError> {
    let gone = sqlx::query(
        "WITH d AS MATERIALIZED ( \
             SELECT t.doc_id, t.number AS stored, ( \
                 SELECT max(number) FROM ( \
                     SELECT number, sum(octet_length(edit::text)) \
                         OVER (ORDER BY number DESC ROWS UNBOUNDED PRECEDING) AS so_far \
                     FROM workspace_doc_edits WHERE doc_id = t.doc_id \
                 ) newest WHERE so_far > $1 \
             ) AS last \
             FROM workspace_doc_texts t WHERE t.changed_at > now() - interval '10 minutes' \
         ) DELETE FROM workspace_doc_edits e USING d \
         WHERE e.doc_id = d.doc_id AND e.number <= d.last AND e.number <= d.stored",
    )
    .bind(bytes)
    .execute(db)
    .await?;
    Ok(gone.rows_affected())
}

/// Let go of edits older than `days`, but for those that aren't in a version or in the stored text
/// yet, or that a comment's words are still to be moved past.
pub(super) async fn forget_old_edits(db: &mut PgConnection, days: i64) -> Result<u64, AppError> {
    let gone = sqlx::query(
        "DELETE FROM workspace_doc_edits e USING workspace_doc_texts t \
         WHERE t.doc_id = e.doc_id AND e.number <= least(t.number, t.in_version) \
         AND e.at < now() - make_interval(days => $1) \
         AND NOT EXISTS (SELECT 1 FROM doc_comments c WHERE c.doc_id = e.doc_id \
         AND c.from_char IS NOT NULL AND c.as_of < e.number)",
    )
    .bind(i32::try_from(days).unwrap_or(i32::MAX))
    .execute(db)
    .await?;
    Ok(gone.rows_affected())
}
