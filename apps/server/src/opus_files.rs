//! Looking at an upload that must be a recording: one mono Ogg Opus stream. Voice messages
//! ([`crate::voice_messages`]) and the soundboard's sounds ([`crate::soundboard`]) are kept
//! only after it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::AppError;

/// How long the recording at `path` plays, in milliseconds and never 0, read from its
/// bytes; an answer that begins with `refused` if it isn't one, or plays for more than
/// `longest`. The upload's limit bounds the file, so it's read whole.
pub(crate) async fn length_ms(
    path: PathBuf,
    longest: Duration,
    refused: &'static str,
) -> Result<u32, AppError> {
    let looking = tokio::task::spawn_blocking(move || look(&path, longest, refused));
    looking.await.map_err(|e| AppError::Internal(e.into()))?
}

fn look(path: &Path, longest: Duration, refused: &str) -> Result<u32, AppError> {
    let bytes = std::fs::read(path).map_err(|e| AppError::Internal(e.into()))?;
    let length = yapp_ogg_opus::check(&bytes, longest)
        .map_err(|why| AppError::InvalidRequest(format!("{refused}: {why}")))?;
    // Up to the next millisecond, so that none is 0 long.
    u32::try_from(length.as_micros().div_ceil(1000)).map_err(|e| AppError::Internal(e.into()))
}
