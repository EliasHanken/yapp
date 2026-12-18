//! Undo Send (beta slice 9): text you send waits a few seconds in the outbox, and until
//! it goes you can take it back; nobody else ever sees it. How long is this device's
//! choice. The hold lives in the outbox, so offline works the same, and quitting during
//! it sends the message when the app next starts (its Undo is gone by then).

use std::time::Duration;

use yapp_domain::ClientMessageId;

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "undo_send";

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
    /// Taken back before it went: its text, to put back in the composer.
    Taken(String),
    /// Its hold is over: it's on its way, or sent.
    TooLate,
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

    /// Take back the message sent as `message` while it is held: it leaves the
    /// timeline here and never reaches the server.
    pub async fn take_back(&self, message: ClientMessageId) -> Result<TakeBack, ClientError> {
        let Some(taken) = self.shared.cache.take_back(message).await? else {
            return Ok(TakeBack::TooLate);
        };
        (self.shared).local_changed(taken.channel, taken.thread_root, taken.also_in_channel);
        Ok(TakeBack::Taken(taken.body))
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
