//! Since when a panel is quiet: too long without a word from its bot. Decided here alone and
//! sent as a time, so no app compares clocks. "Online" is never said: only when the server
//! last heard something.

use time::{Duration, OffsetDateTime};

/// A page is noted to this, so one sent in time may look so much older.
const NOTED_TO: Duration = Duration::seconds(super::NOTED_EVERY_S as i64);
/// How long a bot may be silent whose page doesn't say how long it holds.
const SILENT_FOR: Duration = Duration::hours(1);

/// What the server knows of a panel's bot.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bot {
    /// When it was last heard, to a minute.
    pub heard_at: Option<OffsetDateTime>,
    /// The app is told of events at an address of its own, so the bot has no reason to call.
    pub webhook: bool,
    /// The last event sent there or to it failed.
    pub failing: bool,
    /// The time, by the clock the others are from.
    pub now: OffsetDateTime,
}

impl Bot {
    /// Since when a page last sent `sent_at`, which holds for `fresh_for_s` seconds if it
    /// says so, is quiet.
    pub fn quiet_since(
        &self,
        sent_at: OffsetDateTime,
        fresh_for_s: Option<i32>,
    ) -> Option<OffsetDateTime> {
        if let Some(seconds) = fresh_for_s {
            let holds = Duration::seconds(seconds.into()) + NOTED_TO;
            return (self.now - sent_at > holds).then_some(sent_at);
        }
        let heard = self.heard_at.map_or(sent_at, |at| at.max(sent_at));
        let silent = self.now - heard > SILENT_FOR;
        (silent && (self.failing || !self.webhook)).then_some(heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn ago(seconds: i64) -> OffsetDateTime {
        NOW - Duration::seconds(seconds)
    }

    fn bot(heard: i64) -> Bot {
        Bot {
            heard_at: Some(ago(heard)),
            webhook: false,
            failing: false,
            now: NOW,
        }
    }

    #[test]
    fn a_page_that_says_how_long_it_holds_is_judged_by_that_alone() {
        for (sent, quiet) in [(0, false), (70, false), (71, true)] {
            let expected = quiet.then_some(ago(sent));
            // The bot being there or not says nothing of the page.
            for heard in [0, 100_000] {
                assert_eq!(bot(heard).quiet_since(ago(sent), Some(60)), expected);
            }
        }
    }

    #[test]
    fn otherwise_its_bot_may_be_silent_for_an_hour() {
        assert_eq!(bot(3_600).quiet_since(ago(9_000), None), None);
        assert_eq!(bot(3_601).quiet_since(ago(9_000), None), Some(ago(3_601)));
        // Sending the page was a word too.
        assert_eq!(bot(9_000).quiet_since(ago(60), None), None);
        let never = Bot {
            heard_at: None,
            ..bot(0)
        };
        assert_eq!(never.quiet_since(ago(3_600), None), None);
        assert_eq!(never.quiet_since(ago(3_601), None), Some(ago(3_601)));
    }

    #[test]
    fn a_webhook_bot_is_quiet_only_if_it_didnt_answer_either() {
        for (failing, quiet) in [(false, None), (true, Some(ago(9_000)))] {
            let hooked = Bot {
                webhook: true,
                failing,
                ..bot(9_000)
            };
            assert_eq!(hooked.quiet_since(ago(9_000), None), quiet);
        }
    }
}
