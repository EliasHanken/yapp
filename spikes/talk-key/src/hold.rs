//! One press of the key, from when Windows told of it to when it's over, and whether that
//! end can be trusted: section 4 of the plan, its rows for Windows. Nothing here asks
//! Windows anything, so the tests need no key.

use std::fmt;
use std::time::Duration;

/// How often to ask whether the key is still down.
pub const EVERY: Duration = Duration::from_millis(10);
/// No finger is up again this soon after a press.
pub const TOO_QUICK: Duration = Duration::from_millis(30);
/// Nothing is held longer.
pub const AT_MOST: Duration = Duration::from_secs(60);

/// What rights the program in front has, beside this one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    NoMoreThanOurs,
    More,
    /// Windows wouldn't say, or nothing is in front just now.
    NotTold,
}

/// What decides whether Windows' answer about the key is worth anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub rights: Rights,
    /// The desktop that gets the keyboard is ours, not the password screen's.
    pub our_desktop: bool,
    /// Windows says that nobody is there: locked, a screen saver, another user.
    pub away: bool,
}

/// Why an end isn't sure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    UpAtOnce,
    MoreRights,
    RightsNotTold,
    AnotherDesktop,
    Away,
    HeldTooLong,
    TrialOver,
}

/// How a press ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub held: Duration,
    /// The key came up at most this long before it was noticed.
    pub late_at_most: Duration,
    /// The longest time between two questions.
    pub longest_gap: Duration,
    /// Windows said "down" at least once.
    pub seen_down: bool,
    /// All that speaks against it, not only the first; none: sure.
    pub doubts: Vec<Doubt>,
}

/// The key is down, as far as we know. All times count from the same moment.
#[derive(Debug)]
pub struct Hold {
    pressed: Duration,
    /// When it was last said to be down, or else pressed.
    last_down: Duration,
    last_asked: Option<Duration>,
    longest_gap: Duration,
    seen_down: bool,
}

impl Hold {
    pub fn new(pressed: Duration) -> Self {
        Hold {
            pressed,
            last_down: pressed,
            last_asked: None,
            longest_gap: Duration::ZERO,
            seen_down: false,
        }
    }

    /// Windows says at `now` whether the key is `down`. `looks` are what was in front just
    /// before and just after the question: it may change in between. The end, if this is it.
    pub fn answer(&mut self, now: Duration, down: bool, looks: [Look; 2]) -> Option<End> {
        let first = self.last_asked.is_none();
        let since = now.saturating_sub(self.last_asked.unwrap_or(self.pressed));
        self.longest_gap = self.longest_gap.max(since);
        self.last_asked = Some(now);
        let held = now.saturating_sub(self.pressed);
        if down {
            self.last_down = now;
            self.seen_down = true;
            return (held >= AT_MOST).then(|| self.end(now, vec![Doubt::HeldTooLong]));
        }
        let mut doubts = Vec::new();
        if first && held < TOO_QUICK {
            doubts.push(Doubt::UpAtOnce);
        }
        for doubt in looks.into_iter().flat_map(against) {
            if !doubts.contains(&doubt) {
                doubts.push(doubt);
            }
        }
        Some(self.end(now, doubts))
    }

    /// The trial is over with the key still down.
    pub fn cut_short(&self, now: Duration) -> End {
        self.end(now, vec![Doubt::TrialOver])
    }

    fn end(&self, now: Duration, doubts: Vec<Doubt>) -> End {
        End {
            held: now.saturating_sub(self.pressed),
            late_at_most: now.saturating_sub(self.last_down),
            longest_gap: self.longest_gap,
            seen_down: self.seen_down,
            doubts,
        }
    }
}

/// What in `look` speaks against an "up".
fn against(look: Look) -> impl Iterator<Item = Doubt> {
    let rights = match look.rights {
        Rights::NoMoreThanOurs => None,
        Rights::More => Some(Doubt::MoreRights),
        Rights::NotTold => Some(Doubt::RightsNotTold),
    };
    let desktop = (!look.our_desktop).then_some(Doubt::AnotherDesktop);
    let away = look.away.then_some(Doubt::Away);
    [rights, desktop, away].into_iter().flatten()
}

impl fmt::Display for Doubt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Doubt::UpAtOnce => "\"up\" at the first question, too soon for a finger",
            Doubt::MoreRights => "the program in front has more rights",
            Doubt::RightsNotTold => "the rights of what's in front aren't told",
            Doubt::AnotherDesktop => "another desktop has the keyboard",
            Doubt::Away => "Windows says that nobody is there",
            Doubt::HeldTooLong => "held for a minute",
            Doubt::TrialOver => "the trial's time was up",
        })
    }
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = |time: Duration| time.as_millis();
        if self.doubts.is_empty() {
            write!(f, "let go, SURE")?;
        } else {
            write!(f, "over, NOT SURE")?;
            for (i, doubt) in self.doubts.iter().enumerate() {
                write!(f, "{}{doubt}", if i == 0 { ": " } else { "; " })?;
            }
        }
        write!(f, " | held {} ms", ms(self.held))?;
        match self.seen_down {
            true => write!(f, ", noticed at most {} ms late", ms(self.late_at_most))?,
            false => write!(f, ", never once seen down")?,
        }
        write!(f, ", longest gap {} ms", ms(self.longest_gap))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINE: Look = Look {
        rights: Rights::NoMoreThanOurs,
        our_desktop: true,
        away: false,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Pressed at 1000 ms and seen down at 1005.
    fn held() -> Hold {
        let mut hold = Hold::new(ms(1000));
        assert_eq!(hold.answer(ms(1005), true, [FINE; 2]), None);
        hold
    }

    #[test]
    fn a_key_that_was_down_and_comes_up_is_let_go_for_sure() {
        let mut hold = held();
        assert_eq!(hold.answer(ms(1015), true, [FINE; 2]), None);
        let end = hold.answer(ms(1027), false, [FINE; 2]).unwrap();
        assert_eq!(end.doubts, []);
        assert_eq!(end.held, ms(27));
        assert_eq!(end.late_at_most, ms(12), "since it was last down");
        assert_eq!(end.longest_gap, ms(12));
        assert!(end.seen_down);
    }

    #[test]
    fn up_at_the_first_question_right_after_the_press_isnt_sure() {
        let end = |at| {
            let mut hold = Hold::new(ms(1000));
            hold.answer(ms(at), false, [FINE; 2]).unwrap()
        };
        assert_eq!(end(1000).doubts, [Doubt::UpAtOnce]);
        assert_eq!(end(1029).doubts, [Doubt::UpAtOnce]);
        let slow = end(1030);
        assert_eq!(slow.doubts, [], "as the plan has it");
        assert!(!slow.seen_down, "but the log can say so");
    }

    #[test]
    fn a_quick_tap_that_was_seen_down_is_sure() {
        let end = held().answer(ms(1015), false, [FINE; 2]).unwrap();
        assert_eq!(end.doubts, []);
    }

    #[test]
    fn up_isnt_believed_with_a_stronger_program_or_another_desktop_in_front() {
        let cases = [
            (
                Look {
                    rights: Rights::More,
                    ..FINE
                },
                Doubt::MoreRights,
            ),
            (
                Look {
                    rights: Rights::NotTold,
                    ..FINE
                },
                Doubt::RightsNotTold,
            ),
            (
                Look {
                    our_desktop: false,
                    ..FINE
                },
                Doubt::AnotherDesktop,
            ),
            (Look { away: true, ..FINE }, Doubt::Away),
        ];
        for (look, doubt) in cases {
            for looks in [[look, FINE], [FINE, look], [look, look]] {
                let end = held().answer(ms(1500), false, looks).unwrap();
                assert_eq!(end.doubts, [doubt], "{looks:?}");
            }
        }
    }

    #[test]
    fn every_doubt_is_told_not_only_the_first() {
        let locked = Look {
            rights: Rights::NotTold,
            our_desktop: false,
            away: true,
        };
        let end = Hold::new(ms(0)).answer(ms(1), false, [locked; 2]).unwrap();
        let all = [
            Doubt::UpAtOnce,
            Doubt::RightsNotTold,
            Doubt::AnotherDesktop,
            Doubt::Away,
        ];
        assert_eq!(end.doubts, all);
    }

    #[test]
    fn what_is_in_front_doesnt_matter_while_the_key_is_down() {
        let look = Look {
            rights: Rights::More,
            ..FINE
        };
        assert_eq!(held().answer(ms(1500), true, [look; 2]), None);
    }

    #[test]
    fn a_key_held_for_a_minute_is_over_and_not_sure() {
        let mut hold = held();
        assert_eq!(hold.answer(ms(60_999), true, [FINE; 2]), None);
        let end = hold.answer(ms(61_000), true, [FINE; 2]).unwrap();
        assert_eq!(end.doubts, [Doubt::HeldTooLong]);
        assert_eq!(end.longest_gap, ms(59_994));
    }

    #[test]
    fn the_log_says_how_late_and_how_sure() {
        let mut hold = held();
        let sure = hold.answer(ms(1500), false, [FINE; 2]).unwrap();
        assert_eq!(
            sure.to_string(),
            "let go, SURE | held 500 ms, noticed at most 495 ms late, longest gap 495 ms"
        );
        let look = Look {
            rights: Rights::More,
            ..FINE
        };
        let unsure = Hold::new(ms(0)).answer(ms(4), false, [look; 2]).unwrap();
        assert_eq!(
            unsure.to_string(),
            "over, NOT SURE: \"up\" at the first question, too soon for a finger; the program \
             in front has more rights | held 4 ms, never once seen down, longest gap 4 ms"
        );
        let cut = held().cut_short(ms(1020)).to_string();
        assert!(
            cut.starts_with("over, NOT SURE: the trial's time was up"),
            "{cut}"
        );
    }
}
