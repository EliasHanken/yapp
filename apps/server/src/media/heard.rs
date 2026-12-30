//! The media server's own word about its rooms: `POST /v1/media/events`, for the media
//! server alone (T170 in the threat model). It says who came in; what that means is looked
//! up. So a message that comes late, twice or out of order does no harm, and neither does
//! one that is lost: older passes are looked at every so often all the same.

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::app::AppState;
use crate::auth::RetryAfter;
use crate::client_addr::Client;
use crate::error::AppError;

/// The largest message it may send: one about a person says little more than their name and
/// their tracks.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// Before a message is read: whether there is a media server that could have sent it, and
/// how many came from that address lately.
pub async fn limited(
    State(state): State<AppState>,
    client: Client,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    if state.media.is_none() {
        return Err(AppError::UnknownEndpoint);
    }
    let key = format!("media-event:{}", client.limit_key());
    let few = state.media_event_limiter.check(&key);
    few.map_err(|r: RetryAfter| AppError::RateLimited {
        retry_after_s: r.0,
        limit: None,
    })?;
    Ok(next.run(request).await)
}

/// `POST /v1/media/events`. The answer says nothing about anyone, and doesn't wait for what
/// follows from the message.
pub async fn heard(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, AppError> {
    let media = state.media.as_ref().ok_or(AppError::UnknownEndpoint)?;
    let body = body.map_err(|r| match r.status() {
        StatusCode::PAYLOAD_TOO_LARGE => AppError::PayloadTooLarge,
        _ => AppError::InvalidRequest(r.body_text()),
    })?;
    let signed = headers.get(header::AUTHORIZATION);
    let signed = signed.and_then(|v| v.to_str().ok()).unwrap_or_default();
    let came = media.who_came(signed, &body);
    if let Some(who) = came.map_err(|super::NotItsWord| AppError::Unauthorized)? {
        state.older_passes.came(who);
    }
    Ok(StatusCode::NO_CONTENT)
}
