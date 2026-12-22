//! Voice messages from the client (`voice_messages.v1`,
//! docs/plans/2026-12-22-voice-messages.md): a finished recording, uploaded to be sent as
//! any file is ([`ClientHandle::send_message_with`]).

use std::sync::atomic::Ordering;

use yapp_domain::ChannelId;
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::voice_messages::{MAX_BYTES, Waveform};

use crate::api::Upload;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

impl ClientHandle {
    /// Whether the server takes voice messages, as of the last connection: offer
    /// recording only then; false until connected once.
    pub fn server_has_voice_messages(&self) -> bool {
        self.shared.server_voice_messages.load(Ordering::Relaxed)
    }

    /// Act as if the server lacked `voice_messages.v1` until the next `ready`, to test
    /// that a recording is refused here, before anything is sent.
    #[cfg(feature = "testing")]
    pub fn pretend_server_lacks_voice_messages_for_tests(&self) {
        (self.shared.server_voice_messages).store(false, Ordering::Relaxed);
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
        let max = self.upload_limit().map_or(MAX_BYTES, |l| l.min(MAX_BYTES));
        self.upload_bytes(channel, Upload::Voice(waveform), recording, Some(max))
            .await
    }
}
