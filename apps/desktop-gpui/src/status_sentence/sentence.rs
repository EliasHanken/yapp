//! A status in words as it's shown, here and everywhere: its text, then when it goes.

use time::OffsetDateTime;
use yapp_protocol::profile::StatusTextDto;

use super::until::until_words;

/// A status in words, and when it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sentence {
    pub text: String,
    /// What follows it when it ends: " until 17:00" ([`until_words`]).
    pub end: Option<String>,
}

impl Sentence {
    /// `text`, going at `clear_at` if it does, as it reads at `now`; beside the clock of
    /// someone `elsewhere`, whose hours aren't yours.
    pub fn new(
        text: String,
        clear_at: Option<OffsetDateTime>,
        elsewhere: bool,
        now: OffsetDateTime,
    ) -> Self {
        let end = clear_at.and_then(|at| until_words(&text, at, elsewhere, now));
        Sentence { text, end }
    }

    /// `status` on one line as it reads at `now`, where nothing tells whose clock is meant:
    /// "Painting the boat until 17:00".
    pub fn line_of(status: &StatusTextDto, now: OffsetDateTime) -> String {
        Sentence::new(status.text.clone(), status.clear_at, false, now).line()
    }

    /// All of it on one line: "Painting the boat until 17:00".
    pub fn line(&self) -> String {
        format!("{}{}", self.text, self.end.as_deref().unwrap_or_default())
    }
}
