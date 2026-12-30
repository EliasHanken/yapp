//! A channel's repository on GitHub: who chooses it, and what a `#123` in the channel's
//! messages leads to. Choosing one asks GitHub nothing, and neither does writing a number:
//! only someone who wants to see a number's title does, and then as for any card, so it's a
//! public one's or none.

use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use time::OffsetDateTime;
use tokio::time::Instant;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, Repository};
use yapp_protocol::http::AuditAction;
use yapp_protocol::link_cards::{LinkCardDto, NumberResponse, SetChannelRepositoryRequest};

use super::{Cause, LinkCards, store};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::{authz, channel_settings, moderation};

/// How long someone waits for a number's title: a little longer than GitHub may take for one.
const WAIT: Duration = Duration::from_secs(6);

/// `PUT /v1/channels/{id}/repository`: what `#123` means there, for whoever may manage
/// webhooks and can read the channel. Its readers are told to read their channels again.
/// Whether the repository exists isn't looked up: a private one looks like a mistyped one.
pub async fn choose(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<SetChannelRepositoryRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let read = |text: &str| {
        Repository::parse(text).ok_or_else(|| {
            AppError::InvalidRequest("a repository on GitHub is written owner/name".into())
        })
    };
    let repository = req.repository.as_deref().map(read).transpose()?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    let mut tx = state.pool.begin().await?;
    let power = Power::ManageWebhooks;
    let workspace = channel_settings::managed(&mut tx, actor, channel, "repository", power).await?;
    if !store::choose(&mut tx, channel, repository.as_ref()).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let place = moderation::name_in_log(&mut tx, channel).await?;
    let detail = match &repository {
        Some(repository) => format!("{place} to {repository}"),
        None => format!("{place} to none"),
    };
    let action = AuditAction::ChannelRepositoryChanged;
    moderation::record_in_channel(&mut tx, workspace, actor, action, None, &detail, channel)
        .await?;
    let can_see = authz::readers_of(&mut tx, channel).await?;
    tx.commit().await?;
    state.directory_changed(&can_see);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/channels/{id}/repository/{number}`: what `#number` in the channel leads to, for its
/// readers. The answer is the same for one that isn't there, one that isn't public and one
/// GitHub couldn't be asked about.
pub async fn number(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, number)): Path<(String, String)>,
) -> Result<Json<NumberResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let number = number
        .parse()
        .ok()
        .filter(|n| (1..1_000_000_000).contains(n));
    let number: u32 = number.ok_or(AppError::NotFound)?;
    let reader = session.user.id;
    state.limit_change(reader)?;
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, reader, channel).await? {
        return Err(AppError::NotFound);
    }
    let Some(cards) = &state.config.link_cards else {
        return Ok(Json(NumberResponse { card: None }));
    };
    let Some(item) = store::numbered(&mut conn, channel, number).await? else {
        return Ok(Json(NumberResponse { card: None }));
    };
    let due = store::due(&mut conn, &[item], OffsetDateTime::now_utc()).await?;
    drop(conn);
    super::ask(&state, reader, Cause::Number, &due).await?;
    let card = answer(&state, cards, item).await?;
    Ok(Json(NumberResponse { card }))
}

/// What's held of `item` once it was looked at, or as it is after [`WAIT`].
async fn answer(
    state: &AppState,
    cards: &LinkCards,
    item: Uuid,
) -> Result<Option<LinkCardDto>, AppError> {
    let until = Instant::now() + WAIT;
    loop {
        let looked = cards.looked.notified();
        tokio::pin!(looked);
        // Listening before reading, so an answer in between isn't missed.
        looked.as_mut().enable();
        let (waits, card) = store::held(&state.pool, item).await?;
        if !waits || tokio::time::timeout_at(until, looked).await.is_err() {
            return Ok(card);
        }
    }
}
