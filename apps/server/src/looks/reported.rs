//! A workspace whose look was reported, for whoever judges it: what it looked like and was
//! called when it was reported, both as they are now, and the look before, which can be put
//! back.

use std::collections::HashMap;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::look::LookDto;
use yapp_protocol::reports::{SeenLookDto, WorkspaceLookDto};

use super::{Stored, look_columns};
use crate::error::AppError;

/// Most looks one person's report keeps, reporting it again after each change.
const MAX_SEEN: usize = 5;

/// A workspace as it is now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Now {
    pub name: String,
    pub look: LookDto,
    /// The look before this one, while it's kept.
    pub last: Option<LookDto>,
    pub look_locked: bool,
    pub name_locked: bool,
}

impl Now {
    fn is_as(&self, seen: &SeenLookDto) -> bool {
        self.name == seen.name && self.look == seen.look
    }

    /// Whether it isn't what was reported first, if that's still kept.
    pub(crate) fn changed_since(&self, seen: &[SeenLookDto]) -> bool {
        seen.first().is_some_and(|seen| !self.is_as(seen))
    }

    /// The same for the app, given `seen` by those who reported `workspace`.
    pub(crate) fn dto(&self, workspace: Uuid, seen: &[SeenLookDto]) -> WorkspaceLookDto {
        WorkspaceLookDto {
            workspace_id: WorkspaceId::from_uuid(workspace),
            name: self.name.clone(),
            look: self.look.clone(),
            last: self.last.clone(),
            changed_since: self.changed_since(seen),
            locked: self.look_locked,
            name_locked: self.name_locked,
        }
    }
}

/// `workspaces` as they are now.
pub(crate) async fn now(
    conn: &mut PgConnection,
    workspaces: &[Uuid],
) -> Result<HashMap<Uuid, Now>, AppError> {
    #[derive(FromRow)]
    struct Row {
        id: Uuid,
        name: String,
        look_locked: bool,
        name_locked: bool,
        is_last: Option<bool>,
        #[sqlx(flatten)]
        look: Stored,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT w.id, w.name, w.look_locked, w.name_locked, l.is_last, ",
        look_columns!("l"),
        "FROM workspaces w LEFT JOIN workspace_looks l ON l.workspace_id = w.id \
         WHERE w.id = ANY($1)",
    ))
    .bind(workspaces)
    .fetch_all(conn)
    .await?;
    let mut found: HashMap<Uuid, Now> = HashMap::new();
    for row in rows {
        let now = found.entry(row.id).or_default();
        (now.name, now.look_locked, now.name_locked) = (row.name, row.look_locked, row.name_locked);
        match row.is_last {
            Some(true) => now.last = Some(row.look.look()),
            Some(false) => now.look = row.look.look(),
            None => {}
        }
    }
    Ok(found)
}

/// Keep with `reporter`'s open report about `workspace` how it looks and what it's called
/// now, unless that's kept already. The caller has locked the workspace, so its pictures are
/// still there once `tx` ends.
pub(crate) async fn note_down(
    tx: &mut PgConnection,
    reporter: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let report: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM reports WHERE look_of = $1 AND reporter_id = $2 AND status = 'open'",
    )
    .bind(workspace.as_uuid())
    .bind(reporter.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let now = now(&mut *tx, &[workspace.as_uuid()]).await?;
    let (Some(report), Some(now)) = (report, now.get(&workspace.as_uuid())) else {
        return Err(AppError::NotFound);
    };
    let kept = kept(&mut *tx, &[report]).await?;
    if kept.iter().any(|kept| now.is_as(&kept.seen)) {
        return Ok(());
    }
    // The first stays, whatever is reported after it, and the newest.
    if let Some(second) = kept.get(1).filter(|_| kept.len() >= MAX_SEEN) {
        sqlx::query("DELETE FROM report_looks WHERE id = $1")
            .bind(second.id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("INSERT INTO report_looks (report_id, name, look) VALUES ($1, $2, $3)")
        .bind(report)
        .bind(&now.name)
        .bind(Json(&now.look))
        .execute(tx)
        .await?;
    Ok(())
}

/// What a report keeps of one time it was made.
struct Kept {
    id: i64,
    report: Uuid,
    seen: SeenLookDto,
}

/// What `reports` keep, oldest first.
async fn kept(conn: &mut PgConnection, reports: &[Uuid]) -> Result<Vec<Kept>, AppError> {
    let rows: Vec<(i64, Uuid, String, Json<LookDto>)> = sqlx::query_as(
        "SELECT id, report_id, name, look FROM report_looks \
         WHERE report_id = ANY($1) ORDER BY id",
    )
    .bind(reports)
    .fetch_all(conn)
    .await?;
    let rows = rows.into_iter();
    Ok(rows
        .map(|(id, report, name, Json(look))| Kept {
            id,
            report,
            seen: SeenLookDto { name, look },
        })
        .collect())
}

/// What those who made `reports` saw, by report, oldest first.
pub(crate) async fn seen(
    conn: &mut PgConnection,
    reports: &[Uuid],
) -> Result<HashMap<Uuid, Vec<SeenLookDto>>, AppError> {
    let mut seen: HashMap<Uuid, Vec<SeenLookDto>> = HashMap::new();
    for kept in kept(conn, reports).await? {
        seen.entry(kept.report).or_default().push(kept.seen);
    }
    Ok(seen)
}

/// Forget what reports closed at `closed` or before keep. Returns how many looks.
pub(crate) async fn forget(pool: &PgPool, closed: OffsetDateTime) -> Result<u64, AppError> {
    let gone = sqlx::query(
        "DELETE FROM report_looks s USING reports r \
         WHERE r.id = s.report_id AND r.status <> 'open' AND r.handled_at <= $1",
    )
    .bind(closed)
    .execute(pool)
    .await?;
    Ok(gone.rows_affected())
}
