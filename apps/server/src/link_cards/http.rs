//! What people do about link cards: show only the links on a message, look again on
//! opening a channel, and a workspace's switches.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, Power, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::link_cards::{LinkCardsChange, SetLinkCardsRequest};

use super::{Cause, store};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::{authz, messaging, moderation, standing};

/// `PUT /v1/channels/{id}/messages/{message_id}/link-cards/hidden`: show only the links,
/// for good (new links in an edit get cards). Its sender may, and whoever may delete it.
pub async fn hide(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<LinkCardsChange>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    let mut tx = state.pool.begin().await?;
    let found = messaging::lock_for_change(&mut tx, actor, channel, message).await?;
    if found.deleted {
        return Err(AppError::NotFound);
    }
    let moderates = match found.author == actor {
        true => None,
        false => Some(messaging::may_delete_anothers(&mut tx, actor, &found).await?),
    };
    let changed = store::hide(&mut tx, message).await?;
    if changed {
        messaging::take_rev(&mut tx, channel, message, found.rev).await?;
        if let Some(workspace) = moderates {
            let place = messaging::moderated_where(&mut tx, channel, found.thread_only).await?;
            let action = AuditAction::LinkCardsHidden;
            let author = Some(found.author);
            moderation::record_in_channel(
                &mut tx, workspace, actor, action, author, &place, channel,
            )
            .await?;
        }
    }
    let shown = super::shown_now(&mut tx, channel, message).await?;
    let (change, audience) = shown.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    if changed {
        let frame = ServerFrame::LinkCardChanged(change.clone());
        super::publish(&state, channel, &frame, audience);
    }
    Ok(Json(change))
}

/// `POST /v1/channels/{id}/link-cards/refresh`: someone opened the channel. The cards of
/// its newest links are looked at again if their answers are old; the answer is the same
/// whether any were.
pub async fn refresh(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let reader = session.user.id;
    state.limit_change(reader)?;
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, reader, channel).await? {
        return Err(AppError::NotFound);
    }
    if let Some(on) = store::on_in(&mut conn, channel).await? {
        let held = store::linked_in(&mut conn, channel).await?.only(on);
        let due = super::due(&mut conn, &held).await?;
        drop(conn);
        super::ask_for(&state, reader, Cause::Visit, &due).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// A site with a switch of its own.
#[derive(Debug, Clone, Copy)]
enum Site {
    GitHub,
    YouTube,
}

impl Site {
    /// Turns its cards on or off, if they aren't already.
    fn flip(self) -> &'static str {
        match self {
            Site::GitHub => {
                "UPDATE workspaces SET link_cards = $2, link_cards_behind = link_cards_behind OR $2 \
                 WHERE id = $1 AND link_cards <> $2"
            }
            Site::YouTube => {
                "UPDATE workspaces SET youtube_cards = $2, \
                 link_cards_behind = link_cards_behind OR $2 \
                 WHERE id = $1 AND youtube_cards <> $2"
            }
        }
    }

    fn action(self, on: bool) -> AuditAction {
        match (self, on) {
            (Site::GitHub, true) => AuditAction::LinkCardsEnabled,
            (Site::GitHub, false) => AuditAction::LinkCardsDisabled,
            (Site::YouTube, true) => AuditAction::YouTubeCardsEnabled,
            (Site::YouTube, false) => AuditAction::YouTubeCardsDisabled,
        }
    }
}

/// `PUT /v1/workspaces/{id}/link-cards`: the workspace's switch for GitHub's cards.
pub async fn set_enabled(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetLinkCardsRequest>, JsonRejection>,
) -> Result<Json<SetLinkCardsRequest>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    switch(&state, session.user.id, &workspace, Site::GitHub, req).await
}

/// `PUT /v1/workspaces/{id}/link-cards/youtube`: its switch for YouTube's. There's none on a
/// server without link cards.
pub async fn set_youtube_enabled(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetLinkCardsRequest>, JsonRejection>,
) -> Result<Json<SetLinkCardsRequest>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    switch(&state, session.user.id, &workspace, Site::YouTube, req).await
}

/// Turn `site`'s cards in `workspace` on or off, for its owner and admins. Everyone in it is
/// told to read their workspaces again. Turned on once more after an answer that failed, it
/// finishes what was left.
async fn switch(
    state: &AppState,
    actor: UserId,
    workspace: &str,
    site: Site,
    req: SetLinkCardsRequest,
) -> Result<Json<SetLinkCardsRequest>, AppError> {
    let workspace = parse_id::<WorkspaceId>(workspace)?;
    state.limit_change(actor)?;
    let mut tx = state.pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageSettings).await?;
    let changed = sqlx::query(site.flip())
        .bind(workspace.as_uuid())
        .bind(req.enabled)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        == 1;
    let behind: bool = sqlx::query_scalar("SELECT link_cards_behind FROM workspaces WHERE id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if changed {
        moderation::record(
            &mut tx,
            workspace,
            actor,
            site.action(req.enabled),
            None,
            "",
        )
        .await?;
    }
    tx.commit().await?;
    if changed {
        let members: Vec<Uuid> =
            sqlx::query_scalar("SELECT user_id FROM memberships WHERE workspace_id = $1")
                .bind(workspace.as_uuid())
                .fetch_all(&state.pool)
                .await?;
        let members: Vec<UserId> = members.into_iter().map(UserId::from_uuid).collect();
        state.directory_changed(&members);
    }
    if req.enabled && behind {
        store::renew_all_in(&state.pool, workspace).await?;
        for (channel, message) in store::shown_in(&state.pool, workspace).await? {
            super::tell(state, channel, message).await?;
        }
    }
    Ok(Json(req))
}
