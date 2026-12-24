//! A workspace whose look was reported, for whoever judges it: what it looked like and was
//! called when it was reported, both as they are now, and the look before, which can be put
//! back.

use std::collections::HashMap;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{ReportId, WorkspaceId};
use yapp_protocol::look::LookDto;
use yapp_protocol::reports::{SeenLookDto, WorkspaceLookDto};

use super::{Stored, look_columns};
use crate::error::AppError;
use crate::moderation::{self, BanLock};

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
    /// Whether it's still what whoever reported it saw.
    pub(crate) fn is_as(&self, seen: &SeenLookDto) -> bool {
        self.name == seen.name && self.look == seen.look
    }

    /// The same for the app, given `seen` by those who reported `workspace`.
    pub(crate) fn dto(&self, workspace: Uuid, seen: Option<&SeenLookDto>) -> WorkspaceLookDto {
        WorkspaceLookDto {
            workspace_id: WorkspaceId::from_uuid(workspace),
            name: self.name.clone(),
            look: self.look.clone(),
            last: self.last.clone(),
            changed_since: !seen.is_some_and(|seen| self.is_as(seen)),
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

/// Keep with `report` what `workspace` looks like and is called now, in `tx`. It stays so
/// until `tx` ends, so its pictures are still there once the report is.
pub(crate) async fn note_down(
    tx: &mut PgConnection,
    report: ReportId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    moderation::lock_bans(&mut *tx, workspace, BanLock::Check).await?;
    let mut found = now(&mut *tx, &[workspace.as_uuid()]).await?;
    let now = (found.remove(&workspace.as_uuid())).ok_or(AppError::NotFound)?;
    sqlx::query("UPDATE reports SET look_of = $2, look_name = $3, look = $4 WHERE id = $1")
        .bind(report.as_uuid())
        .bind(workspace.as_uuid())
        .bind(now.name)
        .bind(Json(now.look))
        .execute(tx)
        .await?;
    Ok(())
}

/// What a report kept with [`note_down`], if it's about a look.
pub(crate) fn seen(name: Option<String>, look: Option<Json<LookDto>>) -> Option<SeenLookDto> {
    let (name, Json(look)) = name.zip(look)?;
    Some(SeenLookDto { name, look })
}
