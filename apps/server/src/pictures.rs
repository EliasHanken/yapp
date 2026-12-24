//! Small pictures shown often, to many people: profile pictures and banners, custom emoji,
//! stickers, and what a workspace looks like. Taking one in and sending it back are the same
//! for all of them; who may do either is each one's own business.

use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use tokio_util::io::ReaderStream;
use yapp_domain::UserId;
use yapp_protocol::http::ImageInfo;

use crate::app::AppState;
use crate::attachments::{Screened, screen_image, served_file_headers};
use crate::error::AppError;
use crate::storage::{PutLimits, Received};

const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// Take in `body` from `user` to keep as `key`: an image of at most `max_bytes`, which
/// loses its hidden notes. Anything else is refused, saying what `needed` one.
pub(crate) async fn take_in(
    state: &AppState,
    user: UserId,
    key: &str,
    body: Body,
    max_bytes: u64,
    needed: &'static str,
) -> Result<Received<(Screened, ImageInfo)>, AppError> {
    let limits = PutLimits {
        max_bytes,
        idle: UPLOAD_IDLE,
    };
    let body = body.into_data_stream();
    let screen = move |path, size| screen_image(path, size, user, needed);
    state.objects.receive(key, body, limits, screen).await
}

/// The picture kept as `key`, for someone who may see it.
pub(crate) async fn send(
    state: &AppState,
    key: &str,
    content_type: &str,
    size: i64,
) -> Result<(HeaderMap, Body), AppError> {
    let file = state
        .objects
        .open(key)
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let headers = served_file_headers(content_type, size, "inline")?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}
