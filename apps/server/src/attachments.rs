//! Attachments (M1 slice 7): files uploaded to a channel, sent with a message, and
//! fetched by people who can read that channel.
//!
//! Safety rules (threat model, attachments):
//! - The server decides the type from the bytes, never from the name. Only PNG, JPEG,
//!   GIF and WebP within the preview limits are served as images (inline); everything
//!   else is `application/octet-stream` with `Content-Disposition: attachment`.
//! - Every download carries `nosniff` and a sandboxing CSP, so a browser opening one
//!   never runs it as a page.
//! - A voice message is a file that passed a check of its own ([`crate::voice_messages`]);
//!   it is served as any other.
//! - An unsent upload is visible only to its uploader, and is swept after a day.

use std::io::{Seek as _, SeekFrom};
use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, header};
use sqlx::{PgConnection, PgPool};
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{AttachmentId, ChannelId, UserId, clean_file_name};
use yapp_protocol::http::{AttachmentDto, ImageInfo};
use yapp_protocol::voice_messages::{self, VoiceDto, Waveform};

use crate::app::AppState;
use crate::authz::{self, readable_predicate};
use crate::db;
use crate::error::AppError;
use crate::frames::frame_count;
use crate::picture_notes;
use crate::storage::PutLimits;

/// How long an upload may wait to be sent before it is swept.
pub const UNSENT_TTL_HOURS: i32 = 24;
/// How often the sweep runs.
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// A staging file this old belongs to no upload still running (uploads time out
/// sooner), so it was left by a crash.
const STALE_STAGING: Duration = Duration::from_secs(3600);
/// How long an upload may pause between chunks before it is cut off.
pub const UPLOAD_IDLE: Duration = Duration::from_secs(30);

/// Images larger than this are offered as plain files: clients decode every frame
/// into memory, so a huge or long animation could exhaust it. The pixel budget counts
/// every frame at the canvas size.
const MAX_PREVIEW_SIDE: u64 = 8192;
const MAX_PREVIEW_PIXELS: u64 = 40_000_000;
const MAX_ANIMATED_PREVIEW_BYTES: u64 = 10 * 1024 * 1024;

pub(crate) const OCTET_STREAM: &str = "application/octet-stream";

/// What the screen decided about an upload.
pub(crate) struct Screened {
    pub size: u64,
    pub content_type: &'static str,
    pub image: Option<ImageInfo>,
    /// It's an image of one frame.
    pub still: bool,
    pub voice: Option<VoiceDto>,
}

/// Look at the bytes: a previewable image, or a plain file.
pub(crate) fn screen(path: &Path, size: u64) -> Screened {
    let image = std::fs::File::open(path).ok().and_then(|f| {
        let mut reader = std::io::BufReader::new(f);
        let kind = imagesize::reader_type(&mut reader).ok()?;
        let content_type = match kind {
            imagesize::ImageType::Png => "image/png",
            imagesize::ImageType::Jpeg => "image/jpeg",
            imagesize::ImageType::Gif => "image/gif",
            imagesize::ImageType::Webp => "image/webp",
            _ => return None,
        };
        let dims = kind.reader_size(&mut reader).ok()?;
        let (w, h) = (dims.width as u64, dims.height as u64);
        let animated = matches!(content_type, "image/gif" | "image/webp");
        if w == 0 || h == 0 || w > MAX_PREVIEW_SIDE || h > MAX_PREVIEW_SIDE {
            return None;
        }
        if animated && size > MAX_ANIMATED_PREVIEW_BYTES {
            return None;
        }
        reader.seek(SeekFrom::Start(0)).ok()?;
        let frames = frame_count(content_type, &mut reader, (w, h))?;
        let previewable = frames.saturating_mul(w * h) <= MAX_PREVIEW_PIXELS;
        previewable.then_some((
            content_type,
            ImageInfo {
                width: u32::try_from(w).ok()?,
                height: u32::try_from(h).ok()?,
            },
            frames == 1,
        ))
    });
    match image {
        Some((content_type, info, still)) => Screened {
            size,
            content_type,
            image: Some(info),
            still,
            voice: None,
        },
        None => Screened {
            size,
            content_type: OCTET_STREAM,
            image: None,
            still: false,
            voice: None,
        },
    }
}

/// As [`screen`], for what must be an image: anything else is refused, saying `needed`. The
/// image loses its hidden notes here, whichever app sent it.
pub(crate) fn screen_image(
    path: &Path,
    size: u64,
    needed: &str,
) -> Result<(Screened, ImageInfo), AppError> {
    let check = |size| {
        let screened = screen(path, size);
        let image = screened.image.ok_or_else(|| {
            AppError::InvalidRequest(format!("{needed} must be a PNG, JPEG, GIF or WebP image"))
        })?;
        Ok((screened, image))
    };
    let as_sent = check(size)?;
    let cleaned = picture_notes::take_out(path).map_err(|e| AppError::Internal(e.into()))?;
    let cleaned = cleaned.map_err(|_| {
        AppError::InvalidRequest(format!(
            "{needed} must be a whole image: this one is damaged"
        ))
    })?;
    match cleaned {
        // What's stored is what counts, and that's another file now.
        Some(size) => check(size),
        None => Ok(as_sent),
    }
}

/// What an upload is to be.
#[derive(Debug, Clone, Copy)]
pub enum Upload<'a> {
    /// A file called this.
    File(&'a str),
    /// A voice message, looking like this ([`voice_messages`]).
    Voice(Waveform),
}

impl Upload<'_> {
    /// The most bytes it may have.
    pub fn max_bytes(&self, state: &AppState) -> u64 {
        let any_file = state.config.max_attachment_bytes;
        match self {
            Upload::File(_) => any_file,
            Upload::Voice(_) => any_file.min(voice_messages::MAX_BYTES),
        }
    }

    fn name(&self) -> String {
        match self {
            Upload::File(name) => clean_file_name(name),
            Upload::Voice(_) => voice_messages::FILE_NAME.to_owned(),
        }
    }
}

/// Store an upload to `channel` by `user`; it can be sent with a message there.
pub async fn upload(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
    what: Upload<'_>,
    body: Body,
) -> Result<AttachmentDto, AppError> {
    let mut conn = state.pool.acquire().await?;
    authz::ensure_can_post(&mut conn, user, channel).await?;
    drop(conn);
    let id = AttachmentId::new();
    let name = what.name();
    let waveform = match what {
        Upload::File(_) => None,
        Upload::Voice(waveform) => Some(waveform),
    };
    let limits = PutLimits {
        max_bytes: what.max_bytes(state),
        idle: UPLOAD_IDLE,
    };
    let received = state
        .objects
        .receive(
            &id.to_string(),
            body.into_data_stream(),
            limits,
            move |path, size| match waveform {
                None => Ok(screen(path, size)),
                Some(waveform) => crate::voice_messages::screen(path, size, waveform),
            },
        )
        .await?;
    let state = state.clone();
    received
        .keep(move |screened| record_upload(state, id, channel, user, name, screened, false))
        .await
}

/// Record the stored file `id` as `user`'s unsent upload to `channel`.
pub(crate) async fn record_upload(
    state: AppState,
    id: AttachmentId,
    channel: ChannelId,
    user: UserId,
    name: String,
    screened: Screened,
    sticker: bool,
) -> Result<AttachmentDto, AppError> {
    sqlx::query(
        "INSERT INTO attachments (id, channel_id, uploader_id, name, size, content_type, width, height, sticker, \
         voice_ms, voice_waveform) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id.as_uuid())
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .bind(&name)
    .bind(i64::try_from(screened.size).map_err(|e| AppError::Internal(e.into()))?)
    .bind(screened.content_type)
    .bind(screened.image.map(|i| i.width as i32))
    .bind(screened.image.map(|i| i.height as i32))
    .bind(sticker)
    .bind(screened.voice.map(|v| v.duration_ms as i32))
    .bind(screened.voice.map(|v| v.waveform.to_string()))
    .execute(&state.pool)
    .await
    .map_err(db::not_found_if_gone)?;
    Ok(AttachmentDto {
        id,
        name,
        size: screened.size,
        content_type: screened.content_type.to_owned(),
        image: screened.image,
        sticker,
        voice: screened.voice,
    })
}

/// The file for `user`: sent in a channel they can read, or their own unsent upload.
/// Anything else is `NotFound`.
pub async fn download(
    state: &AppState,
    user: UserId,
    id: AttachmentId,
) -> Result<(HeaderMap, Body), AppError> {
    let row: Option<(String, i64, String)> = sqlx::query_as(concat!(
        "SELECT a.name, a.size, a.content_type FROM attachments a \
         JOIN channels c ON c.id = a.channel_id \
         WHERE a.id = $1 AND (a.message_id IS NOT NULL OR a.uploader_id = $2) AND ",
        readable_predicate!("$2")
    ))
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    let (name, size, content_type) = row.ok_or(AppError::NotFound)?;
    let file = state
        .objects
        .open(&id.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let inline = content_type != OCTET_STREAM;
    let headers = served_file_headers(&content_type, size, &content_disposition(inline, &name))?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}

/// Headers for serving a stored file: its type as the screen decided it, and the
/// protections every download carries (no sniffing, sandboxed if opened as a page).
pub(crate) fn served_file_headers(
    content_type: &str,
    size: i64,
    disposition: &str,
) -> Result<HeaderMap, AppError> {
    let mut headers = HeaderMap::new();
    let value = |s: &str| HeaderValue::from_str(s).map_err(|e| AppError::Internal(e.into()));
    headers.insert(header::CONTENT_TYPE, value(content_type)?);
    headers.insert(header::CONTENT_LENGTH, value(&size.to_string())?);
    headers.insert(header::CONTENT_DISPOSITION, value(disposition)?);
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    // A file never changes under its id; only people allowed to see it get it.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    Ok(headers)
}

/// Remove stored files (after their rows are gone). Failures are logged: a leftover
/// object is unreachable without its row.
pub async fn delete_objects(state: &AppState, ids: &[AttachmentId]) {
    for id in ids {
        if let Err(e) = state.objects.delete(&id.to_string()).await {
            tracing::warn!(error = %e, attachment = %id, "deleting a stored file failed");
        }
    }
}

/// Say in the transaction that deletes the rows of the files `ids` that they're to be
/// deleted from the store too: [`delete_unlisted`], once it's committed.
pub(crate) async fn unlist(tx: &mut PgConnection, ids: &[Uuid]) -> Result<(), AppError> {
    sqlx::query("INSERT INTO unlisted_files (id) SELECT unnest($1::uuid[])")
        .bind(ids)
        .execute(tx)
        .await?;
    Ok(())
}

/// Delete the stored files that [`unlist`] named. One that can't be deleted now stays
/// named, for the next time.
pub(crate) async fn delete_unlisted(state: &AppState) -> Result<(), AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM unlisted_files")
        .fetch_all(&state.pool)
        .await?;
    for id in ids {
        if let Err(e) = state.objects.delete(&id.to_string()).await {
            tracing::warn!(error = %e, attachment = %id, "deleting a stored file failed");
            continue;
        }
        sqlx::query("DELETE FROM unlisted_files WHERE id = $1")
            .bind(id)
            .execute(&state.pool)
            .await?;
    }
    Ok(())
}

/// Delete uploads older than [`UNSENT_TTL_HOURS`] that were never sent, and staging
/// files a crash left. Returns how many uploads.
pub async fn sweep_unsent(state: &AppState) -> Result<u64, AppError> {
    sweep_staging(state).await;
    let ids = sweep_rows(&state.pool).await?;
    delete_objects(state, &ids).await;
    Ok(ids.len() as u64)
}

async fn sweep_staging(state: &AppState) {
    match state.objects.sweep_staging(STALE_STAGING).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(removed = n, "removed staging files left by a crash"),
        Err(e) => tracing::warn!(error = %e, "sweeping staging files failed"),
    }
}

async fn sweep_rows(pool: &PgPool) -> Result<Vec<AttachmentId>, AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM attachments WHERE message_id IS NULL \
         AND created_at < now() - make_interval(hours => $1) RETURNING id",
    )
    .bind(UNSENT_TTL_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().map(AttachmentId::from_uuid).collect())
}

/// Sweep unsent uploads every hour until shutdown (staging files also once at start).
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        sweep_staging(&state).await;
        let start = tokio::time::Instant::now() + SWEEP_EVERY;
        let mut every = tokio::time::interval_at(start, SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep_unsent(&state).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "removed unsent uploads"),
                Err(e) => tracing::warn!(error = %e, "sweeping unsent uploads failed"),
            }
        }
    });
}

/// `Content-Disposition` for `name`: an ASCII fallback plus the exact UTF-8 name
/// (RFC 6266 / RFC 5987).
fn content_disposition(inline: bool, name: &str) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let fallback: String = name
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' => c,
            _ => '_',
        })
        .collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => encoded.push(b as char),
            b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~' => {
                encoded.push(b as char)
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_quotes_safely_and_keeps_the_real_name() {
        assert_eq!(
            content_disposition(false, "a \"b\".txt"),
            "attachment; filename=\"a _b_.txt\"; filename*=UTF-8''a%20%22b%22.txt"
        );
        assert_eq!(
            content_disposition(true, "café.png"),
            "inline; filename=\"caf_.png\"; filename*=UTF-8''caf%C3%A9.png"
        );
    }

    /// `bytes` as a profile picture: how large it's said to be, or that it's refused.
    fn measured(bytes: &[u8]) -> Option<(u32, u32)> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture");
        std::fs::write(&path, bytes).unwrap();
        let (screened, image) = screen_image(&path, bytes.len() as u64, "it").ok()?;
        assert_eq!(screened.size, std::fs::metadata(&path).unwrap().len());
        Some((image.width, image.height))
    }

    /// The first part of a file says how large the picture is, so it must be one that stays.
    #[test]
    fn a_picture_is_measured_as_it_is_stored() {
        use yapp_picture_notes::Kind;
        use yapp_picture_notes::samples::{plain, png_chunk, webp, webp_chunk};
        let large = |side: u32| {
            let side = (side - 1).to_le_bytes();
            [&[0; 4], &side[..3], &side[..3]].concat()
        };
        // Where a size is looked for, this says 1 by 1.
        let other = webp_chunk(b"ABCX", &large(1));
        let pixels = plain(Kind::WebP)[12..].to_vec();
        let small = webp(&[other.clone(), pixels.clone()]);
        assert_eq!(measured(&small), Some((6, 4)));
        let huge = webp(&[other, webp_chunk(b"VP8X", &large(1 << 24)), pixels]);
        assert_eq!(measured(&huge), None);

        let (start, rest) = plain(Kind::Png).split_at(8);
        let one = [0, 0, 0, 1, 0, 0, 0, 1];
        for name in [b"abCd", b"gAMA"] {
            let photo = [start, &png_chunk(name, &one), rest].concat();
            assert_eq!(measured(&photo), None, "{}", String::from_utf8_lossy(name));
        }
        assert_eq!(measured(plain(Kind::Png)), Some((6, 4)));
    }
}
