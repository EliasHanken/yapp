//! Videos that play in a message (`videos.v1`, docs/plans/2026-12-24-videos-in-chat.md).
//!
//! A video is uploaded as any file is. The server reads what it is from its bytes, without
//! decoding it, and says so in [`AttachmentDto::video`](crate::http::AttachmentDto::video):
//! an MP4 or MOV of at most ten minutes, 4096 by 2304 pixels and 60 pictures a second (63 by
//! its own times: phones' clocks are uneven). What was cut off and is still in the file doesn't
//! count to the ten minutes, nor to the pictures if it had time of its own. It stays a file in
//! all else, served to be saved and never shown in a browser. Whoever plays it takes nobody's
//! word for it, the server's included.
//!
//! A server without the feature says nothing, so its videos are files; an app without it
//! ignores the field and shows a file.

use serde::{Deserialize, Serialize};

/// The largest one, 25 MB: a larger file is one to save, also where a server takes it.
pub const MAX_BYTES: u64 = 25 * 1024 * 1024;

/// What makes a file a video that plays in a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoDto {
    /// How long it plays, as its container says.
    pub duration_ms: u32,
    /// Its size in pixels, turned as it's to be shown.
    pub width: u32,
    pub height: u32,
    pub codec: VideoCodec,
}

/// How its pictures are encoded: not every computer can play each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
    /// One this app doesn't know, from a newer server.
    #[serde(other)]
    Unknown,
}

impl VideoCodec {
    /// As it's written over the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            VideoCodec::H264 => "h264",
            VideoCodec::Hevc => "hevc",
            VideoCodec::Av1 => "av1",
            VideoCodec::Unknown => "unknown",
        }
    }
}
