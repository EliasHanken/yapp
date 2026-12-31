//! Agents and the pages they were let into (docs/plans/2026-12-29-agents-server.md,
//! [`crate::apps::agents`]). What one sees is [`super::tree`]'s, as for everyone. Here is who lets
//! it in and takes it out:
//!
//! - its owner alone lets it in, into a page they see. If that's for some only, or what it's in
//!   is, they have to be somebody who says who sees it: it's one more reader;
//! - its owner takes it out, and so does whoever says who sees the page.
//!
//! What it makes inside a page is in [`making`].

pub(crate) mod making;

use std::collections::HashMap;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{DocId, UserId, WorkspaceId};
use yapp_protocol::agents::{
    AgentDocDto, AgentDocResponse, AgentDocsResponse, AgentHereDto, AgentMay, AgentPlaceDto,
};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::AuditAction;

use super::tree::View;
use super::{doc, docs, read, record_doc};
use crate::app::AppState;
use crate::apps::agents::readers::Readers;
use crate::db::not_found_if_gone;
use crate::error::AppError;
use crate::profiles::user_dto;

/// An agent, as far as pages go.
pub(crate) struct Agent {
    pub(crate) bot: UserId,
    pub(crate) name: String,
    pub(crate) owner: UserId,
    pub(crate) workspace: WorkspaceId,
}

impl Agent {
    async fn record(
        &self,
        tx: &mut PgConnection,
        actor: UserId,
        action: AuditAction,
        (who, doc): (&str, DocId),
    ) -> Result<(), AppError> {
        let title = read(&mut *tx, doc, None).await?.summary.title;
        let detail = format!("{who}: {title}");
        record_doc(tx, self.workspace, actor, action, &detail, doc).await
    }
}

/// Let `agent` read `doc`, or change it too if `writes`, as its owner. Asked again, it's as said last.
/// The caller checked that they may have it there.
pub(crate) async fn let_in(
    tx: &mut PgConnection,
    agent: &Agent,
    doc: DocId,
    writes: bool,
) -> Result<(), AppError> {
    let view = View::in_turn_at(&mut *tx, agent.owner, doc).await?;
    // Somewhere else they're in too.
    if view.workspace != agent.workspace {
        return Err(AppError::NotFound);
    }
    if !view.item(doc)?.kind.is_page() {
        return Err(AppError::InvalidRequest(
            "an agent is let into pages, not folders yet".into(),
        ));
    }
    if view.is_closed(doc) {
        view.may_set_access(doc)?;
    }
    if writes {
        view.may_change(Some(doc))?;
    }
    // A change of the agent's that's under way is done first: this may be a page inside one it
    // writes in, which it only reads from now on.
    sqlx::query("SELECT 1 FROM app_installations WHERE bot_id = $1 FOR NO KEY UPDATE")
        .bind(agent.bot.as_uuid())
        .execute(&mut *tx)
        .await?;
    let let_in = sqlx::query(
        "INSERT INTO agent_places (bot_id, doc_id, may, let_in_by) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (bot_id, channel_id, doc_id) \
         DO UPDATE SET may = EXCLUDED.may, let_in_at = now() \
         WHERE agent_places.may <> EXCLUDED.may",
    )
    .bind(agent.bot.as_uuid())
    .bind(doc.as_uuid())
    .bind(if writes { "write" } else { "read" })
    .bind(agent.owner.as_uuid())
    .execute(&mut *tx)
    .await
    // The agent may be going meanwhile.
    .map_err(not_found_if_gone)?;
    if let_in.rows_affected() == 1 {
        let who = match writes {
            true => format!("{} (may write)", agent.name),
            false => agent.name.clone(),
        };
        let action = AuditAction::AgentLetIn;
        agent.record(tx, agent.owner, action, (&who, doc)).await?;
    }
    Ok(())
}

/// Take `agent` out of `doc`, as `actor`, who is in its workspace.
pub(crate) async fn take_out(
    tx: &mut PgConnection,
    actor: UserId,
    agent: &Agent,
    doc: DocId,
) -> Result<(), AppError> {
    // Its owner may always, also from what they don't see any more.
    if actor != agent.owner {
        let view = View::in_turn_at(&mut *tx, actor, doc).await?;
        view.may_set_access(doc)?;
    }
    let gone = sqlx::query("DELETE FROM agent_places WHERE bot_id = $1 AND doc_id = $2")
        .bind(agent.bot.as_uuid())
        .bind(doc.as_uuid())
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    let action = AuditAction::AgentTakenOut;
    agent.record(tx, actor, action, (&agent.name, doc)).await
}

/// Where the agents of `workspace` were let in, by their bot: what `viewer` sees of it.
pub(crate) async fn places(
    db: &mut PgConnection,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<HashMap<Uuid, Vec<AgentPlaceDto>>, AppError> {
    let view = View::of(&mut *db, viewer, workspace).await?;
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT p.bot_id, p.doc_id, p.may FROM agent_places p \
         JOIN workspace_docs d ON d.id = p.doc_id WHERE d.workspace_id = $1 \
         ORDER BY p.let_in_at, p.doc_id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(db)
    .await?;
    let mut places: HashMap<Uuid, Vec<AgentPlaceDto>> = HashMap::new();
    for (bot, doc, may) in rows {
        let doc = DocId::from_uuid(doc);
        if view.item(doc).is_ok() {
            places.entry(bot).or_default().push(AgentPlaceDto {
                doc_id: Some(doc),
                may: may_of(&may),
            });
        }
    }
    Ok(places)
}

fn may_of(stored: &str) -> AgentMay {
    match stored {
        "read" => AgentMay::Read,
        "write" => AgentMay::Write,
        _ => AgentMay::Unknown,
    }
}

/// The agents that see `doc`, for whoever `view` is for.
pub(super) async fn here(
    db: &mut PgConnection,
    view: &View,
    doc: DocId,
) -> Result<Vec<AgentHereDto>, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        doc_id: Uuid,
        may: String,
        bot_id: Uuid,
        bot_username: String,
        bot_name: String,
        bot_avatar: Option<Uuid>,
        owner_id: Uuid,
        owner_username: String,
        owner_name: String,
        owner_avatar: Option<Uuid>,
    }
    let around: Vec<Uuid> = view.up_from(doc).map(|d| d.as_uuid()).collect();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.doc_id, p.may, b.id AS bot_id, b.username AS bot_username, \
         b.display_name AS bot_name, b.avatar_id AS bot_avatar, o.id AS owner_id, \
         o.username AS owner_username, o.display_name AS owner_name, o.avatar_id AS owner_avatar \
         FROM agent_places p JOIN agents g ON g.bot_id = p.bot_id JOIN users b ON b.id = p.bot_id \
         JOIN users o ON o.id = g.owner_id WHERE p.doc_id = ANY($1) ORDER BY lower(b.username)",
    )
    .bind(around)
    .fetch_all(&mut *db)
    .await?;
    let bots = rows.iter().map(|r| UserId::from_uuid(r.bot_id)).collect();
    let theirs = match rows.is_empty() {
        true => HashMap::new(),
        false => View::of_each(db, bots, view.workspace).await?,
    };
    // One let in twice is there by the nearest.
    let by = |bot: Uuid| theirs.get(&UserId::from_uuid(bot))?.let_into(doc);
    let rows = rows
        .into_iter()
        .filter(|r| by(r.bot_id) == Some(DocId::from_uuid(r.doc_id)));
    let here = |r: Row| AgentHereDto {
        bot: user_dto(r.bot_id, r.bot_username, r.bot_name, r.bot_avatar, true),
        owner: user_dto(
            r.owner_id,
            r.owner_username,
            r.owner_name,
            r.owner_avatar,
            false,
        ),
        let_into: DocId::from_uuid(r.doc_id),
        may: may_of(&r.may),
    };
    Ok(rows.map(here).collect())
}

fn told(doc: DocSummaryDto) -> AgentDocDto {
    AgentDocDto {
        id: doc.id,
        title: doc.title,
        changed_at: doc.changed_at,
        may_change: doc.may_change == Some(true),
    }
}

/// The pages that the agent `bot` sees in `workspace`.
pub(crate) async fn list(
    state: &AppState,
    bot: UserId,
    workspace: WorkspaceId,
) -> Result<AgentDocsResponse, AppError> {
    let seen = docs(&state.pool, bot, workspace, false).await?;
    Ok(AgentDocsResponse {
        docs: seen.docs.into_iter().map(told).collect(),
    })
}

/// `page` as it is now, for the agent `bot`.
pub(crate) async fn page(
    state: &AppState,
    bot: UserId,
    page: DocId,
) -> Result<AgentDocResponse, AppError> {
    let page = doc(&state.pool, bot, page).await?;
    match page.summary.kind.is_page() {
        true => Ok(AgentDocResponse {
            doc: told(page.summary),
            text: page.text,
        }),
        false => Err(AppError::NotFound),
    }
}

/// Who sees `page`, and the pages it's in, for the agent `bot` that sees these.
pub(crate) async fn readers(
    state: &AppState,
    bot: UserId,
    page: DocId,
) -> Result<(Readers, Vec<DocId>), AppError> {
    let mut conn = state.pool.acquire().await?;
    let view = View::at(&mut conn, bot, page).await?;
    let readers = view.people_who_see(&mut conn, page).await?;
    Ok((readers, view.pages_above(page)))
}
