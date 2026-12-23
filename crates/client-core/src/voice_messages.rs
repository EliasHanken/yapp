//! Voice messages from the client (`voice_messages.v1`,
//! docs/plans/2026-12-22-voice-messages.md): a finished recording, uploaded to be sent as
//! any file is ([`ClientHandle::send_message_with`]); and what this device keeps about
//! listening to others'. That you played one stays here: nobody is told.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use yapp_domain::{AttachmentId, ChannelId};
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::voice_messages::{MAX_BYTES, Waveform};

use crate::api::Upload;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result, UploadKind};

const SPEED: &str = "voice_speed";

/// How fast voice messages play on this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VoiceSpeed {
    #[default]
    Normal,
    Faster,
    Double,
}

impl VoiceSpeed {
    pub const ALL: [VoiceSpeed; 3] = [VoiceSpeed::Normal, VoiceSpeed::Faster, VoiceSpeed::Double];

    /// How many times as fast as it was spoken.
    pub fn times(self) -> f64 {
        match self {
            VoiceSpeed::Normal => 1.0,
            VoiceSpeed::Faster => 1.5,
            VoiceSpeed::Double => 2.0,
        }
    }

    /// The next one, and after the fastest the first.
    pub fn next(self) -> VoiceSpeed {
        match self {
            VoiceSpeed::Normal => VoiceSpeed::Faster,
            VoiceSpeed::Faster => VoiceSpeed::Double,
            VoiceSpeed::Double => VoiceSpeed::Normal,
        }
    }

    /// The choice as stored; anything else (none, or a newer build's) is the default.
    fn parse(stored: Option<&str>) -> VoiceSpeed {
        let times = stored.and_then(|s| s.parse::<f64>().ok());
        (Self::ALL.into_iter())
            .find(|speed| Some(speed.times()) == times)
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// Whether the server takes voice messages, as of the last connection: offer
    /// recording only then; false until connected once.
    pub fn server_has_voice_messages(&self) -> bool {
        self.shared.server_voice_messages.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has voice messages, as `ready`
    /// would, until the next one does.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_voice_messages(&self, has: bool) {
        (self.shared.server_voice_messages).store(has, Ordering::Relaxed);
    }

    /// Upload `recording`, a whole Ogg Opus file, to send in `channel` as a voice message
    /// that looks like `waveform`. The answer has its length, as the server found it.
    /// Needs a connection. A server without voice messages isn't asked: it would keep a
    /// plain file, and say nothing.
    pub async fn upload_voice_message(
        &self,
        channel: ChannelId,
        recording: Vec<u8>,
        waveform: Waveform,
    ) -> Result<AttachmentDto> {
        if !self.server_has_voice_messages() {
            return Err(ClientError::ServerOutdated);
        }
        self.upload_bytes(channel, Upload::Voice(waveform), recording)
            .await
    }

    /// What voice message `file` says: the recording as it was uploaded, downloaded the
    /// first time and kept after that. It's its sender's bytes: whether it can be played
    /// is found out by reading it.
    pub async fn voice_recording(&self, file: &AttachmentDto) -> Result<Vec<u8>> {
        // No server that checked it lets one be larger: not worth downloading, and one
        // that turns out to be is given up on the way.
        let (what, max_bytes) = (UploadKind::VoiceMessage, Some(MAX_BYTES));
        if file.size > MAX_BYTES {
            return Err(ClientError::FileTooLarge { what, max_bytes });
        }
        let path = self.attachment_file_within(file, what, max_bytes).await?;
        Ok(tokio::fs::read(path).await?)
    }

    /// The voice messages you've played on this device.
    pub fn voice_messages_played(&self) -> Result<HashSet<AttachmentId>> {
        self.shared.cache.voice_played()
    }

    /// Note that you've played voice message `file`.
    pub fn voice_message_played(&self, file: AttachmentId) -> Result<()> {
        self.shared.cache.queue_voice_played(file)
    }

    /// How fast voice messages play here (as they were spoken, until changed).
    pub fn voice_speed(&self) -> VoiceSpeed {
        let stored = self.shared.cache.pref(SPEED).ok().flatten();
        VoiceSpeed::parse(stored.as_deref())
    }

    pub fn set_voice_speed(&self, speed: VoiceSpeed) -> Result<()> {
        (self.shared.cache).queue_pref(SPEED, &speed.times().to_string())
    }

    /// Pretend `bytes` were downloaded as `file`, for an app's tests with an offline
    /// client.
    #[cfg(feature = "testing")]
    pub async fn pretend_downloaded(&self, file: &AttachmentDto, bytes: Vec<u8>) -> Result<()> {
        self.keep_attachment(file, bytes).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_speed_is_read_back_and_anything_else_is_normal() {
        for speed in VoiceSpeed::ALL {
            assert_eq!(VoiceSpeed::parse(Some(&speed.times().to_string())), speed);
        }
        for other in [None, Some(""), Some("3"), Some("fast")] {
            assert_eq!(VoiceSpeed::parse(other), VoiceSpeed::Normal);
        }
    }
}
