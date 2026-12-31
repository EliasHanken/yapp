//! Pages that agents make (`agents.pages.v1`, docs/plans/2026-12-29-agents-server.md, "Making a
//! page"), each inside a page they may change.
//!
//! - **It's seen by whoever sees that page**, and by nobody else: it has no setting of its own, and
//!   an agent can't give it one. It never stands at the top.
//! - **It's its owner's**, written by the agent: it counts among what they made, whichever of their
//!   agents made it, and they may delete it. So agents are no way to more room than their owner has.
//! - **Who may** is asked in the turn, in the transaction that stores it, as for a change
//!   ([`Writer::hold`]).

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{DocId, DocKind, MAX_DOCS};
use yapp_protocol::agents::{AgentDocDto, MakePageRequest};

use super::told;
use crate::app::AppState;
use crate::docs::live::Writer;
use crate::docs::tree::View;
use crate::docs::{NewDoc, ensure_room, parsed, read};
use crate::error::AppError;
use crate::moderation::{BanLock, lock_bans};

/// Make the page `req` says, as `writer`. Asked again with the same id, it's the one that was made.
pub(crate) async fn make(
    state: &AppState,
    writer: &Writer,
    req: &MakePageRequest,
) -> Result<AgentDocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    let mut tx = state.pool.begin().await?;
    // First without waiting: only one that may make it holds others up.
    let before = View::at(&mut tx, writer.bot, req.parent).await?;
    before.agent_may_change(req.parent)?;
    // The workspace before the agent, as where one is let in.
    lock_bans(&mut tx, writer.workspace, BanLock::Change).await?;
    writer.hold(state, &mut tx).await?;
    let view = View::at(&mut tx, writer.bot, req.parent).await?;
    view.agent_may_change(req.parent)?;
    if let Some(made) = made_before(&mut tx, writer, req).await? {
        return match view.item(made) {
            Ok(_) => page(&mut tx, &view, made).await,
            Err(_) => Err(AppError::Conflict(
                "this page was made already, and it's gone since, or closed to you",
            )),
        };
    }
    let owners = View::of(&mut tx, writer.owner, writer.workspace).await?;
    ensure_room(&owners, Some(req.parent))?;
    // The room past this is for those who manage the workspace, not for their agents.
    if owners.count() >= MAX_DOCS {
        return Err(AppError::InvalidRequest(
            "there are too many docs here for an agent to make another: a person deletes one first"
                .into(),
        ));
    }
    let new = NewDoc {
        workspace: writer.workspace,
        kind: DocKind::Page,
        parent: Some(req.parent),
        title: &title,
        text: &text,
        made_by: writer.owner,
        written_by: writer.bot,
        request: Some(req.request_id),
    };
    let (doc, news) = new.put(state, &mut tx).await?;
    let view = View::at(&mut tx, writer.bot, doc).await?;
    let made = page(&mut tx, &view, doc).await?;
    tx.commit().await?;
    news.tell(state);
    Ok(made)
}

/// The page that this request of `writer`'s made, if it was sent before. The caller holds the
/// workspace's turn, so two at once don't both find none.
async fn made_before(
    db: &mut PgConnection,
    writer: &Writer,
    req: &MakePageRequest,
) -> Result<Option<DocId>, AppError> {
    let made: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_docs \
         WHERE workspace_id = $1 AND made_by = $2 AND made_by_request = $3",
    )
    .bind(writer.workspace.as_uuid())
    .bind(writer.owner.as_uuid())
    .bind(req.request_id.as_uuid())
    .fetch_optional(db)
    .await?;
    Ok(made.map(DocId::from_uuid))
}

async fn page(db: &mut PgConnection, view: &View, doc: DocId) -> Result<AgentDocDto, AppError> {
    let made = read(db, doc, None).await?;
    Ok(told(view.told(made.summary)))
}
