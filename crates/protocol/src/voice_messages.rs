//! Voice messages (`voice_messages.v1`, docs/plans/2026-12-22-voice-messages.md): a
//! message's file that is a recording, played in place.
//!
//! It is uploaded as any file is, with its waveform:
//! `POST /v1/channels/{id}/attachments?name=...&voice=<waveform>`, the bytes one mono
//! Ogg Opus stream. The server reads the recording itself: it works out the length,
//! refuses anything else with `invalid_request` (more than [`MAX_BYTES`] with
//! `payload_too_large`), and names it [`FILE_NAME`] whatever `name` says. The answer, and
//! every message with it, has [`VoiceDto`] in
//! [`AttachmentDto::voice`](crate::http::AttachmentDto::voice). A message carries one at
//! most.
//!
//! A server without the feature ignores `voice` and keeps a plain file, so an app asks
//! only one that lists it. An app without it ignores the field: it shows a file with that
//! name, which can be saved and played with other programs.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The longest a voice message plays.
pub const LONGEST: Duration = Duration::from_secs(5 * 60);
/// The largest one, 1.5 MB: [`LONGEST`] at 32 kbit/s is 1.2 MB with its container, and
/// this leaves a quarter more.
pub const MAX_BYTES: u64 = 1536 * 1024;
/// What a voice message's file is called: what apps that don't know them show, and
/// what's reported, exported and suggested when saving.
pub const FILE_NAME: &str = "Voice message.ogg";

/// What makes a file a voice message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceDto {
    /// How long it plays, worked out by the server from the recording.
    pub duration_ms: u32,
    /// How loud it is over time, as its sender's app says: a drawing, and nothing to
    /// rely on.
    pub waveform: Waveform,
}

/// How loud a recording is in each of 64 equal parts of it, from 0 to 15. Written as 64
/// lowercase hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Waveform([u8; Waveform::PARTS]);

impl Waveform {
    pub const PARTS: usize = 64;
    /// The loudest a part can be.
    pub const LOUDEST: u8 = 15;
    /// No sound at all.
    pub const FLAT: Waveform = Waveform([0; Waveform::PARTS]);

    /// From each part's level; above [`Self::LOUDEST`] counts as that.
    pub fn new(levels: [u8; Self::PARTS]) -> Waveform {
        Waveform(levels.map(|level| level.min(Self::LOUDEST)))
    }

    pub fn levels(&self) -> &[u8; Self::PARTS] {
        &self.0
    }
}

/// Why text isn't a [`Waveform`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a waveform is 64 digits from 0 to f")]
pub struct WaveformError;

impl FromStr for Waveform {
    type Err = WaveformError;

    fn from_str(s: &str) -> Result<Waveform, WaveformError> {
        let digits = <&[u8; Self::PARTS]>::try_from(s.as_bytes()).map_err(|_| WaveformError)?;
        let mut levels = [0; Self::PARTS];
        for (level, digit) in levels.iter_mut().zip(digits) {
            *level = match digit {
                b'0'..=b'9' => digit - b'0',
                b'a'..=b'f' => digit - b'a' + 10,
                _ => return Err(WaveformError),
            };
        }
        Ok(Waveform(levels))
    }
}

impl fmt::Display for Waveform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|level| write!(f, "{level:x}"))
    }
}

impl fmt::Debug for Waveform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Waveform({self})")
    }
}

impl Serialize for Waveform {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// Reads one from the server: whatever else a newer server may send there is drawn flat,
/// as a drawing is no reason to lose the message.
impl<'de> Deserialize<'de> for Waveform {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Waveform, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        let read = value.as_str().and_then(|s| s.parse().ok());
        Ok(read.unwrap_or(Waveform::FLAT))
    }
}
