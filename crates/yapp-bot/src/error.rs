//! What can go wrong, said plainly. No variant ever carries a token or a secret: errors
//! end up in logs.

use std::time::Duration;

use yapp_protocol::http::ErrorCode;
use yapp_protocol::panels::PageProblem;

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
    /// Words named in a change don't stand in the page exactly once, so nothing was changed.
    /// `near` are the page's lines that come closest.
    #[error("{message}")]
    WordsChanged { message: String, near: Vec<String> },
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
    /// A panel's page can't be shown as it is: where, what's wrong, and what to do.
    #[error("{}", page_problems(.0))]
    Page(Vec<PageProblem>),
    /// The panel is only being tried: what the bot would have posted went to the person who
    /// pressed alone, so there's no message. Return it from the handler: that's fine.
    #[error("this panel is being tried: only the person who pressed saw the answer")]
    OnlyTried,
    /// Whoever used the bot may not start things in that channel: their role doesn't let them
    /// press this widget or panel for everyone, or they were timed out or left since. So
    /// nothing was posted, and they were told so privately. Return it from the handler: that's
    /// fine. [`crate::Interaction::private_only`] says the first before.
    #[error("whoever used the bot may not start things in this channel: only they were told")]
    PrivateOnly,
    /// The server sent something this SDK can't read.
    #[error("unexpected answer from the server: {0}")]
    Decode(String),
}

impl Error {
    /// Whether the server said `code`.
    pub fn is(&self, code: ErrorCode) -> bool {
        matches!(self, Error::Api { code: c, .. } if *c == code)
    }

    /// The server can't be reached or fails, whatever it's asked.
    pub(crate) fn is_trouble(&self) -> bool {
        matches!(self, Error::Network(_) | Error::Api { status: 500.., .. })
    }
}

fn page_problems(problems: &[PageProblem]) -> String {
    let told = problems
        .iter()
        .map(|PageProblem { at, what, fix }| format!("\n  {at}: {what} {fix}"));
    let told: String = told.collect();
    format!("this page can't be shown (content[0] is its first block):{told}")
}

/// A `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
