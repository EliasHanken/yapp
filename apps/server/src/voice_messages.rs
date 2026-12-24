//! Voice messages (`voice_messages.v1`, docs/plans/2026-12-22-voice-messages.md): the check
//! an upload must pass to be one. After it, a voice message is an attachment like any
//! other ([`crate::attachments`]): who may send and fetch it, how it's deleted, swept,
//! exported and reported are the same code.
//!
//! The app's word counts for the waveform only, which is a drawing. That it is a
//! recording, and how long, is read from its bytes. The server has no codec, so what the
//! packets sound like, or that they sound at all, it can't know.

use std::path::{Path, PathBuf};

use yapp_protocol::voice_messages::{LONGEST, VoiceDto, Waveform};

use crate::attachments::{OCTET_STREAM, Screened};
use crate::error::AppError;

/// Look at the bytes: a voice message drawn as `waveform`, or a refusal. `size` is
/// bounded by the upload's limit, so the file is read whole.
pub(crate) async fn screen(
    path: PathBuf,
    size: u64,
    waveform: Waveform,
) -> Result<Screened, AppError> {
    let looking = tokio::task::spawn_blocking(move || look(&path, size, waveform));
    looking.await.map_err(|e| AppError::Internal(e.into()))?
}

fn look(path: &Path, size: u64, waveform: Waveform) -> Result<Screened, AppError> {
    let bytes = std::fs::read(path).map_err(|e| AppError::Internal(e.into()))?;
    let length = yapp_ogg_opus::check(&bytes, LONGEST).map_err(|why| {
        AppError::InvalidRequest(format!("that can't be sent as a voice message: {why}"))
    })?;
    // Up to the next millisecond, so that none is 0 long.
    let duration_ms = u32::try_from(length.as_micros().div_ceil(1000))
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Screened {
        size,
        content_type: OCTET_STREAM,
        image: None,
        still: false,
        voice: Some(VoiceDto {
            duration_ms,
            waveform,
        }),
    })
}
