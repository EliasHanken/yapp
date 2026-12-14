//! Typing frames: disposable, so a connection whose queue is full misses one instead of
//! being closed as a slow consumer.

use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::{Hub, encode};

impl Hub {
    /// Tell `channel`'s readers that negotiated `typing.v1`, but not `typist`'s own
    /// devices, that `typist` is typing there. Returns how many connections got it.
    pub fn typing(&self, channel: ChannelId, typist: UserId) -> usize {
        let frame = ServerFrame::TypingStarted {
            channel_id: channel,
            user_id: typist,
        };
        let Some(text) = encode(&frame) else { return 0 };
        let inner = self.read();
        let Some(conns) = inner.by_channel.get(&channel) else {
            return 0;
        };
        let own = inner.by_user.get(&typist);
        conns
            .iter()
            .filter(|(id, c)| c.typing && !own.is_some_and(|own| own.contains_key(id)))
            .filter(|(_, c)| match c.tx.try_send(text.clone()) {
                Ok(()) => true,
                // Full: skip it; closed: the gateway unregisters it.
                Err(mpsc::error::TrySendError::Full(_) | mpsc::error::TrySendError::Closed(_)) => {
                    false
                }
            })
            .count()
    }
}
