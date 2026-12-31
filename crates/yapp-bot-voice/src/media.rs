//! The media server, as the kit needs it: somewhere to send sound to, and nothing to hear from.
//! LiveKit is one ([`crate::livekit`]); the tests have another ([`crate::testing`]).

use async_trait::async_trait;
use tokio::sync::mpsc;
use yapp_protocol::bot_voice::SpeakPass;

use crate::sound::Frame;

#[async_trait]
pub(crate) trait Media: Send + Sync {
    /// Connect with `pass`, and send one stereo sound from then on: silence until there's more.
    /// Given up halfway, it leaves nothing connected. The error is for people to read.
    async fn connect(&self, pass: &SpeakPass) -> Result<Connected, String>;
}

pub(crate) struct Connected {
    pub line: Box<dyn Line>,
    pub news: mpsc::UnboundedReceiver<LineNews>,
}

/// A connection that sends one sound.
#[async_trait]
pub(crate) trait Line: Send {
    /// Send the next 10 ms, without waiting.
    fn send(&mut self, frame: &Frame);

    /// Say goodbye, so that the media server doesn't wait for the bot to come back.
    async fn close(self: Box<Self>);
}

/// What becomes of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineNews {
    /// It broke off, and is trying to come back by itself.
    Down,
    /// It came back.
    Up,
    /// It's over.
    Lost(Loss),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Loss {
    /// The bot was taken out: the YAPP server says why.
    TakenOut,
    /// The same bot connected again from elsewhere.
    Replaced,
    Broken,
}
