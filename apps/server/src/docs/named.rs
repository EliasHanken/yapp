//! Pages that something outside of Docs names, as the tab of an agent's job does. Naming one opens it to
//! nobody: each reader is told of it what they see in Docs ([`super::tree`]), at each request.

use std::collections::HashMap;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{DocId, UserId, WorkspaceId};

use super::tree::View;
use crate::error::AppError;

/// Those of `pages` that are `workspace`'s and that `viewer` sees now, and what each is called. Not a
/// word of the others: whether one was deleted or is closed to them looks the same.
pub(crate) async fn titles(
    db: &mut PgConnection,
    viewer: UserId,
    workspace: WorkspaceId,
    pages: impl IntoIterator<Item = DocId>,
) -> Result<HashMap<DocId, String>, AppError> {
    let view = match View::of(&mut *db, viewer, workspace).await {
        Err(AppError::NotFound) => return Ok(HashMap::new()),
        view => view?,
    };
    let is_seen = |page: &DocId| view.item(*page).is_ok_and(|item| item.kind.is_page());
    let seen = pages.into_iter().filter(is_seen);
    let seen: Vec<Uuid> = seen.map(|page| page.as_uuid()).collect();
    let pages = super::without_text(db, &seen).await?;
    Ok(pages
        .into_iter()
        .map(|page| (page.id, page.title))
        .collect())
}
