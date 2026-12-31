//! A card's picture, for whoever may read its message.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, header};
use yapp_domain::{ChannelId, LinkPictureId, MessageId};

use super::store;
use crate::app::AppState;
use crate::attachments::served_file_headers;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::parse_id;
use crate::{authz, link_cards};

/// `GET /v1/channels/{id}/messages/{message_id}/link-cards/pictures/{picture_id}`: the
/// picture, while the message shows the card it's on to someone who may read it. Anything else
/// is not found: a channel or message they can't read, a link or a card that's gone, cards
/// turned off, or a picture of another message.
pub async fn picture(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message, picture)): Path<(String, String, String)>,
) -> Result<(HeaderMap, Vec<u8>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let picture = parse_id::<LinkPictureId>(&picture)?;
    if state.config.link_cards.is_none() {
        return Err(AppError::NotFound);
    }
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, session.user.id, channel).await? {
        return Err(AppError::NotFound);
    }
    let there: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = $1 AND channel_id = $2)",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    if !there {
        return Err(AppError::NotFound);
    }
    // What the message shows now decides, as for the card itself.
    let shown = link_cards::store::cards(&mut conn, &[message.as_uuid()]).await?;
    if !shown
        .values()
        .flatten()
        .any(|card| card.picture == Some(picture))
    {
        return Err(AppError::NotFound);
    }
    let bytes = store::picture(&mut conn, message, picture).await?;
    let bytes = bytes.ok_or(AppError::NotFound)?;
    let mut headers = served_file_headers("image/jpeg", bytes.len() as i64, "inline")?;
    // It may be kept only as long as its card.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((headers, bytes))
}
