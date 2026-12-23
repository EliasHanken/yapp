//! `yapp-server admin looks`: the looks people reported, for whoever runs the server, and
//! taking one away or allowing one again. The app has no page for the server's own reports
//! yet.

use sqlx::{FromRow, PgPool};
use uuid::Uuid;
use yapp_domain::WorkspaceId;

use super::pictures;
use crate::error::AppError;
use crate::storage::ObjectStore;

/// A workspace whose look has open reports.
#[derive(Debug, PartialEq, Eq, FromRow)]
pub struct Waiting {
    pub workspace: Uuid,
    pub name: String,
    /// Why, once each.
    pub reasons: Vec<String>,
    /// What those who reported it wrote.
    pub notes: Vec<String>,
    /// It was changed after the first report.
    pub changed_since: bool,
}

/// Every workspace whose look has open reports, the longest waiting first.
pub async fn waiting(pool: &PgPool) -> Result<Vec<Waiting>, AppError> {
    Ok(sqlx::query_as(
        "SELECT w.id AS workspace, w.name, array_agg(DISTINCT r.reason) AS reasons, \
         coalesce(array_agg(r.note ORDER BY r.created_at) FILTER (WHERE r.note <> ''), '{}') \
             AS notes, \
         min(r.look_version) IS DISTINCT FROM w.look_version AS changed_since \
         FROM reports r JOIN workspaces w ON w.id = r.look_of \
         WHERE r.status = 'open' GROUP BY w.id ORDER BY min(r.created_at)",
    )
    .fetch_all(pool)
    .await?)
}

/// Take `workspace`'s look away ([`super::take_away`]), with its files in `objects`, and
/// close the reports about it. Apps hear of it when they next ask for the workspace.
pub async fn take_away(
    pool: &PgPool,
    objects: &ObjectStore,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let unused = super::take_away(&mut tx, workspace).await?;
    sqlx::query(
        "UPDATE reports SET status = 'actioned', handled_at = now(), outcome = 'look_removed' \
         WHERE look_of = $1 AND status = 'open'",
    )
    .bind(workspace.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    pictures::delete_files(objects, &unused).await;
    Ok(())
}

pub use super::allow;
