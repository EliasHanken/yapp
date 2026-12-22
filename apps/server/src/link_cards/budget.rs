//! What GitHub lets this server ask. Without credentials that's 60 requests an hour for
//! our address, whoever's link caused them, so the count is one for the whole server.
//! GitHub's own count, in each answer, corrects ours (other programs may share the
//! address, and ours forgets when the server restarts).

use time::{Duration, OffsetDateTime};

/// The window GitHub counts over, and the longest a wait it names is believed: a clock
/// that's wrong here or there can't stop the cards for good.
const WINDOW: Duration = Duration::HOUR;
/// How long to leave GitHub alone when it refuses without saying how long, as its
/// documentation asks.
const PAUSE: Duration = Duration::MINUTE;

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Need {
    /// Nothing is known about the item yet.
    New,
    /// It has a card, or had an answer; that can wait for the next hour.
    Again,
}

#[derive(Debug)]
pub(super) struct Budget {
    /// Requests an hour while GitHub hasn't said otherwise.
    limit: u32,
    left: u32,
    renews_at: OffsetDateTime,
    paused_until: Option<OffsetDateTime>,
}

/// What an answer said of the count: requests left, and when they're renewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Count {
    pub(super) left: u32,
    pub(super) renews_at: OffsetDateTime,
}

impl Budget {
    pub(super) fn new(limit: u32, now: OffsetDateTime) -> Self {
        Budget {
            limit,
            left: limit,
            renews_at: now + WINDOW,
            paused_until: None,
        }
    }

    /// Whether a request for `need` may go now. The last tenth of the hour's requests are
    /// kept for new links.
    pub(super) fn allows(&mut self, need: Need, now: OffsetDateTime) -> bool {
        self.renew(now);
        if self.paused_until.is_some_and(|until| now < until) {
            return false;
        }
        let kept = match need {
            Need::New => 0,
            Need::Again => self.limit / 10,
        };
        self.left > kept
    }

    /// Count a request about to go out.
    pub(super) fn spend(&mut self) {
        self.left = self.left.saturating_sub(1);
    }

    /// An answer came with GitHub's own count.
    pub(super) fn learn(&mut self, count: Count, now: OffsetDateTime) {
        self.left = count.left;
        self.renews_at = count.renews_at.clamp(now + PAUSE, now + WINDOW);
    }

    /// GitHub refused for asking too much: leave it alone until `until`, or a minute.
    pub(super) fn pause(&mut self, until: Option<OffsetDateTime>, now: OffsetDateTime) {
        let until = until.unwrap_or(now).clamp(now + PAUSE, now + WINDOW);
        self.paused_until = Some(until);
    }

    fn renew(&mut self, now: OffsetDateTime) {
        if now >= self.renews_at {
            self.left = self.limit;
            self.renews_at = now + WINDOW;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn after(minutes: i64) -> OffsetDateTime {
        T + Duration::minutes(minutes)
    }

    #[test]
    fn the_last_tenth_is_for_new_links_and_the_hour_brings_it_all_back() {
        let mut b = Budget::new(20, T);
        for _ in 0..18 {
            assert!(b.allows(Need::Again, T));
            b.spend();
        }
        assert!(!b.allows(Need::Again, T), "two left, kept for new links");
        for _ in 0..2 {
            assert!(b.allows(Need::New, T));
            b.spend();
        }
        assert!(!b.allows(Need::New, after(59)));
        assert!(b.allows(Need::Again, after(60)));
    }

    #[test]
    fn githubs_own_count_wins() {
        let mut b = Budget::new(60, T);
        let count = |left, minutes| Count {
            left,
            renews_at: after(minutes),
        };
        b.learn(count(0, 10), T);
        assert!(!b.allows(Need::New, after(9)));
        assert!(b.allows(Need::New, after(10)));
        // A time that can't be right is held to the hour, and to a minute from now.
        b.learn(count(0, 60 * 24 * 365), after(10));
        assert!(!b.allows(Need::New, after(69)));
        assert!(b.allows(Need::New, after(70)));
        b.learn(count(0, -500), after(70));
        assert!(!b.allows(Need::New, after(70)));
        assert!(b.allows(Need::New, after(71)));
    }

    #[test]
    fn a_refusal_is_a_pause_of_at_least_a_minute() {
        let mut b = Budget::new(60, T);
        b.pause(None, T);
        assert!(!b.allows(Need::New, T + Duration::seconds(59)));
        assert!(b.allows(Need::New, after(1)));
        b.pause(Some(after(30)), after(1));
        assert!(!b.allows(Need::New, after(29)));
        assert!(b.allows(Need::New, after(30)));
    }
}
