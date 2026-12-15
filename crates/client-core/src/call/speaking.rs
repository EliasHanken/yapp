//! Who shows as speaking in a call. Someone lights up as soon as they're reported
//! speaking, and stays lit for [`HOLD`] after they stop, so a ring doesn't flicker
//! between words. You are reported apart from the others (measured on this device, see
//! [`super::CallEvent::YouSpeaking`]). Going quiet on purpose (mute) hides anyone at
//! once.

use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::UserId;

use super::Speaker;

/// How long someone stays lit after they stop: longer than the pause between words.
pub(super) const HOLD: Duration = Duration::from_millis(300);

#[derive(Debug, Default)]
pub(super) struct Speaking {
    /// The others speaking now, as last reported.
    others: Vec<Speaker>,
    /// You, if speaking now.
    you: Option<Speaker>,
    /// Who shows, in the order first lit.
    shown: Vec<Shown>,
}

#[derive(Debug)]
struct Shown {
    speaker: Speaker,
    /// When they stopped speaking, until when they still show.
    until: Option<Instant>,
}

impl Speaking {
    /// The others speaking now: everyone else stopped.
    pub(super) fn others(&mut self, others: Vec<Speaker>, now: Instant) {
        self.others = others;
        self.update(now);
    }

    /// Whether you are speaking now.
    pub(super) fn you(&mut self, you: Option<Speaker>, now: Instant) {
        self.you = you;
        self.update(now);
    }

    /// `user` went quiet on purpose (muted): they no longer show, without a hold.
    pub(super) fn silence(&mut self, user: UserId) {
        self.others.retain(|s| s.user != user);
        if self.you.is_some_and(|s| s.user == user) {
            self.you = None;
        }
        self.shown.retain(|s| s.speaker.user != user);
    }

    /// Drops those whose hold is over by `now`.
    pub(super) fn expire(&mut self, now: Instant) {
        self.shown
            .retain(|s| s.until.is_none_or(|until| until > now));
    }

    /// When the next hold is over, if any is running.
    pub(super) fn next_expiry(&self) -> Option<Instant> {
        self.shown.iter().filter_map(|s| s.until).min()
    }

    /// Who shows as speaking, loudest first.
    pub(super) fn shown(&self) -> Vec<Speaker> {
        let mut shown: Vec<Speaker> = self.shown.iter().map(|s| s.speaker).collect();
        shown.sort_by(|a, b| b.level.total_cmp(&a.level));
        shown
    }

    fn update(&mut self, now: Instant) {
        let speaking: Vec<Speaker> = self.others.iter().chain(&self.you).copied().collect();
        for shown in &mut self.shown {
            if !speaking.iter().any(|s| s.user == shown.speaker.user) {
                shown.until.get_or_insert(now + HOLD);
            }
        }
        for speaker in speaking {
            match self
                .shown
                .iter_mut()
                .find(|s| s.speaker.user == speaker.user)
            {
                Some(shown) => {
                    shown.speaker = speaker;
                    shown.until = None;
                }
                None => self.shown.push(Shown {
                    speaker,
                    until: None,
                }),
            }
        }
        self.expire(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speaker(user: UserId, level: f32) -> Speaker {
        Speaker { user, level }
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn users(speaking: &Speaking) -> Vec<UserId> {
        speaking.shown().iter().map(|s| s.user).collect()
    }

    #[test]
    fn someone_lights_at_once_and_stays_lit_for_the_hold_after_stopping() {
        let (b, t0) = (UserId::new(), Instant::now());
        let mut speaking = Speaking::default();
        speaking.others(vec![speaker(b, 0.25)], t0);
        assert_eq!(users(&speaking), [b], "at once");
        assert_eq!(speaking.next_expiry(), None);

        speaking.others(Vec::new(), t0 + ms(10));
        assert_eq!(speaking.next_expiry(), Some(t0 + ms(10) + HOLD));
        speaking.expire(t0 + ms(10) + HOLD - ms(1));
        assert_eq!(users(&speaking), [b], "held");
        speaking.expire(t0 + ms(10) + HOLD);
        assert!(speaking.shown().is_empty(), "then dark");
        assert_eq!(speaking.next_expiry(), None);
    }

    #[test]
    fn speaking_again_within_the_hold_stays_lit_throughout() {
        let (b, t0) = (UserId::new(), Instant::now());
        let mut speaking = Speaking::default();
        speaking.others(vec![speaker(b, 0.25)], t0);
        speaking.others(Vec::new(), t0 + ms(100));
        speaking.others(vec![speaker(b, 0.5)], t0 + ms(200));
        assert_eq!(speaking.next_expiry(), None, "the hold is off");
        speaking.expire(t0 + ms(1_000));
        assert_eq!(speaking.shown(), [speaker(b, 0.5)]);
    }

    #[test]
    fn you_and_the_others_are_reported_apart() {
        let (a, b, t0) = (UserId::new(), UserId::new(), Instant::now());
        let mut speaking = Speaking::default();
        speaking.you(Some(speaker(a, 0.5)), t0);
        speaking.others(vec![speaker(b, 0.25)], t0);
        assert_eq!(speaking.shown(), [speaker(a, 0.5), speaker(b, 0.25)]);

        speaking.others(Vec::new(), t0 + ms(10));
        assert_eq!(speaking.next_expiry(), Some(t0 + ms(10) + HOLD), "b's");
        speaking.expire(t0 + ms(400));
        assert_eq!(
            users(&speaking),
            [a],
            "the others' report says nothing of you"
        );

        speaking.you(None, t0 + ms(500));
        speaking.expire(t0 + ms(500) + HOLD);
        assert!(speaking.shown().is_empty());
    }

    #[test]
    fn loudest_first_and_a_held_speaker_keeps_their_last_level() {
        let (a, b, t0) = (UserId::new(), UserId::new(), Instant::now());
        let mut speaking = Speaking::default();
        speaking.others(vec![speaker(b, 0.25)], t0);
        speaking.you(Some(speaker(a, 0.125)), t0);
        assert_eq!(users(&speaking), [b, a]);
        speaking.others(Vec::new(), t0 + ms(10));
        assert_eq!(speaking.shown(), [speaker(b, 0.25), speaker(a, 0.125)]);
    }

    #[test]
    fn silence_goes_dark_at_once() {
        let (a, t0) = (UserId::new(), Instant::now());
        let mut speaking = Speaking::default();
        speaking.you(Some(speaker(a, 0.5)), t0);
        speaking.silence(a);
        assert!(speaking.shown().is_empty(), "no hold");
        assert_eq!(speaking.next_expiry(), None);
        speaking.others(Vec::new(), t0 + ms(10));
        assert!(speaking.shown().is_empty(), "and it doesn't come back");
    }
}
