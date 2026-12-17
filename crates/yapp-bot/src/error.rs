//! What can go wrong, said plainly. No variant ever carries a token or a secret: errors
//! end up in logs.

use std::time::Duration;

use yapp_protocol::http::ErrorCode;

/// An SDK error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The bot is set up wrong: no token, a token file others can read, a bad address.
    #[error("{0}")]
    Config(String),
    /// The server couldn't be reached, or the connection broke. Worth retrying.
    #[error("network error: {0}")]
    Network(String),
    /// The server refused the request. `code` says why (`missing_scope`, `rate_limited`,
    /// `interaction_expired`, …) and `message` says it in words.
    #[error("{message} ({code:?}, HTTP {status})")]
    Api {
        status: u16,
        code: ErrorCode,
        message: String,
        /// With `rate_limited`: how long to wait.
        retry_after: Option<Duration>,
    },
    /// The token was refused: it is unknown, rotated, or the installation is gone or
    /// disabled. Reconnecting with it won't help.
    #[error("the bot token was refused ({0}); install the app again or rotate its token")]
    TokenRefused(&'static str),
    /// Another connection with this token took over the bot gateway.
    #[error("another connection with this bot's token took over the gateway")]
    Replaced,
    /// An interaction's time to answer ran out before the answer could be sent.
    #[error("too late to answer: the interaction expired")]
    Expired,
    /// `Interaction::update` on a command: only a message's button or select has a
    /// message to change.
    #[error("only a message's button or select can update its message")]
    NotOnAMessage,
    /// The server sent something this SDK can't read.
    #[error("unexpected answer from the server: {0}")]
    Decode(String),
}

impl Error {
    /// Whether the server said `code`.
    pub fn is(&self, code: ErrorCode) -> bool {
        matches!(self, Error::Api { code: c, .. } if *c == code)
    }
}

/// A `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
