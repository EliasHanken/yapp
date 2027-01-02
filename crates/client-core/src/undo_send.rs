//! Undo Send (beta slice 9): text you send waits a few seconds in the outbox, and until
//! it goes you can take it back; nobody else ever sees it. How long is this device's
//! choice. The hold lives in the outbox, so offline works the same, and quitting during
//! it sends the message when the app next starts (its Undo is gone by then).

use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::http::AttachmentDto;

use crate::agents::AgentChoice;
use crate::cache::Before;
use crate::client::{ClientHandle, Queued, SendOptions};
use crate::error::ClientError;

const KEY: &str = "undo_send";

/// How long something sent at once waits for the held messages written before it.
const EARLIER_SENDS_WAIT: Duration = Duration::from_secs(10);

/// How long a message waits before it goes, on this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UndoSend {
    Off,
    #[default]
    Seconds5,
    Seconds10,
}

impl UndoSend {
    pub const ALL: [UndoSend; 3] = [UndoSend::Off, UndoSend::Seconds5, UndoSend::Seconds10];

    /// How long a message is held ([`SendOptions::hold`](crate::SendOptions::hold)).
    pub fn hold(self) -> Option<Duration> {
        match self {
            UndoSend::Off => None,
            UndoSend::Seconds5 => Some(Duration::from_secs(5)),
            UndoSend::Seconds10 => Some(Duration::from_secs(10)),
        }
    }

    fn stored(self) -> &'static str {
        match self {
            UndoSend::Off => "off",
            UndoSend::Seconds5 => "5",
            UndoSend::Seconds10 => "10",
        }
    }

    /// The choice as stored; anything else (none, or a newer build's) is the default.
    fn parse(stored: Option<&str>) -> UndoSend {
        UndoSend::ALL
            .into_iter()
            .find(|c| Some(c.stored()) == stored)
            .unwrap_or_default()
    }
}

/// What [`ClientHandle::take_back`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeBack {
    /// Taken back before it went: its text, to put back in the composer, and what was chosen for an
    /// agent with it. Without that the same text could do more.
    Taken(String, Option<AgentChoice>),
    /// Too late: the outbox has picked it, so it's on its way or sent.
    TooLate,
    /// There's nothing to take back, and no telling whether it went: its channel isn't
    /// there any more, and took it along.
    ChannelGone,
}

impl ClientHandle {
    /// How long this device holds a message before sending it (5 s until changed).
    pub fn undo_send(&self) -> UndoSend {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        UndoSend::parse(stored.as_deref())
    }

    pub async fn set_undo_send(&self, choice: UndoSend) -> Result<(), ClientError> {
        self.shared.cache.set_pref(KEY, choice.stored()).await
    }

    /// Take back the message sent as `message` in `channel` while it is held: it leaves
    /// the timeline here and never reaches the server.
    pub async fn take_back(
        &self,
        channel: ChannelId,
        message: ClientMessageId,
    ) -> Result<TakeBack, ClientError> {
        let Some(taken) = self.shared.cache.take_back(message).await? else {
            return Ok(match self.shared.cache.has_channel(channel)? {
                true => TakeBack::TooLate,
                false => TakeBack::ChannelGone,
            });
        };
        self.shared.inbox.answer_settled();
        (self.shared).local_changed(taken.channel, taken.thread_root, taken.also_in_channel);
        Ok(TakeBack::Taken(taken.body, taken.choice))
    }

    /// Whether the message sent as `message` is still held: an Undo for it would work.
    pub fn is_held(&self, message: ClientMessageId) -> bool {
        self.shared.cache.is_held(message).unwrap_or(false)
    }

    /// Sends `body` with `attachments` in `channel` now, after what's still held where it goes: that
    /// goes now too, and can't be taken back any more. Offline nothing goes, so what's held stays so,
    /// and this waits for its turn.
    pub async fn send_at_once(
        &self,
        channel: ChannelId,
        body: &str,
        attachments: Vec<AttachmentDto>,
        options: SendOptions,
    ) -> Result<Queued, ClientError> {
        (self.at_once(channel, body, attachments, options, None)).await
    }

    /// [`Self::send_at_once`], with what you chose for the agent that it's an order to.
    pub(crate) async fn at_once(
        &self,
        channel: ChannelId,
        body: &str,
        attachments: Vec<AttachmentDto>,
        options: SendOptions,
        choice: Option<AgentChoice>,
    ) -> Result<Queued, ClientError> {
        self.ensure_not_trying_out()?;
        if self.connection() == crate::ConnectionState::Online {
            let before = Before::of(channel, options.thread_root, options.also_in_channel);
            (self.shared.cache)
                .release_holds_in(before, crate::engine::now_ms())
                .await?;
        }
        let options = SendOptions {
            hold: None,
            ..options
        };
        (self.queue(channel, body, attachments, options, choice)).await
    }

    /// Before something that goes at once (a GIF) is sent: let the messages held
    /// `before` it go now and wait until they've left, so it doesn't overtake
    /// them. They can't be taken back from then on. Offline there's nothing to wait
    /// for: what goes at once can't go either, and the holds stay.
    pub(crate) async fn let_holds_go(&self, before: Before) -> Result<(), ClientError> {
        self.ensure_not_trying_out()?;
        if self.connection() != crate::ConnectionState::Online {
            return Ok(());
        }
        let released = (self.shared.cache)
            .release_holds_in(before, crate::engine::now_ms())
            .await?;
        if released.is_empty() {
            return Ok(());
        }
        self.shared.outbox_wake.notify_one();
        let deadline = Instant::now() + EARLIER_SENDS_WAIT;
        while self.shared.cache.any_queued(&released)? {
            if Instant::now() >= deadline {
                return Err(ClientError::EarlierStillSending);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_choice_reads_back_and_anything_else_is_five_seconds() {
        for choice in UndoSend::ALL {
            assert_eq!(UndoSend::parse(Some(choice.stored())), choice);
        }
        assert_eq!(UndoSend::parse(None), UndoSend::Seconds5);
        assert_eq!(UndoSend::parse(Some("30")), UndoSend::Seconds5);
    }
}
