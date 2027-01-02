//! Fewer pictures on a slow line (#1023). A chip can't make a picture as small as the processor
//! can: GeForce needs about 30 kbit for a fast one of 1080p, so 60 a second never take less than
//! 1.8 Mbit/s. What's too much would wait on this computer, and everybody would see it late.
//!
//! - **None while too much is on its way**: the next waits until no more than [`MAY_OWE`] of the
//!   line's time is owed, or [`MAY_OWE_WHEN_SLOW`]. Text, whose pictures are small, keeps them all.
//! - **Larger ones, before they get too coarse**: one that moves is to have [`BITS_A_DOT`] at
//!   least. Below 3.7 Mbit/s the chip makes 1080p for fewer than 60 a second, and fewer fit.
//! - **Not in the first second** ([`FINDING_OUT`]): libwebrtc begins with a guess and learns from
//!   what it sends how much the line carries. With pictures left out it learned nothing, and two
//!   of six shares took 15 s to get sharp on a fast line. A share whose encoder is opened anew,
//!   as for another size, has had that second ([`Pace::goes_on`]).
//! - **What's owed is time**: when the line gets slower, as long is waited as before, not until
//!   the same bits fit. From 10 to 1 Mbit/s that was up to 2 s without a picture.
//!
//! The size stays, as text has to ([`super::super::encoding`]).

use std::time::Duration;

/// The fewest bits for each dot of a picture, on average.
const BITS_A_DOT: f64 = 0.03;
/// What's owed is paid off at the rate allowed. So a key frame, which is large, may hold up the
/// pictures after it, and nothing else does on a line that's fast enough.
const MAY_OWE: Duration = Duration::from_millis(200);
/// On a line that isn't, something is always owed, and that's how late everybody sees it.
const MAY_OWE_WHEN_SLOW: Duration = Duration::from_millis(50);
/// How long every picture goes out at first, unless more than this is owed already.
const FINDING_OUT: Duration = Duration::from_secs(1);
/// A picture gets so many times its share at most, however few there are: one alone after a rest
/// would else be as large as a second of them.
const MOST_SHARES: f64 = 4.0;
/// Nothing for so long is worth a line in the log, if it was this rule.
const LONG: Duration = Duration::from_millis(300);

#[derive(Debug)]
pub(super) struct Pace {
    /// Of a picture.
    dots: f64,
    /// Pictures a second the chip shares its bits over.
    opened_for: f64,
    /// The bits a second allowed, and the pictures a second that come in.
    allowed: f64,
    come: f64,
    /// Bits that went out and weren't allowed yet.
    owed: f64,
    /// When that was worked out, counted from the first picture of the share.
    at: Duration,
    /// When the last picture went, and how many were left out since.
    went_at: Duration,
    left_out: u32,
    /// That it's long ago was told.
    told: bool,
}

/// What the rule says of itself when it let nothing through for [`LONG`].
#[derive(Debug, PartialEq)]
pub(super) struct HeldUp {
    pub left_out: u32,
    pub allowed_bps: u32,
    pub owed_bits: u32,
}

impl Pace {
    pub(super) fn new((width, height): (u32, u32), fps: u32, bps: u32) -> Self {
        Pace {
            dots: f64::from(width) * f64::from(height),
            opened_for: f64::from(fps.max(1)),
            allowed: f64::from(bps),
            come: f64::from(fps.max(1)),
            owed: 0.0,
            at: Duration::ZERO,
            went_at: Duration::ZERO,
            left_out: 0,
            told: false,
        }
    }

    /// For a share that went on before with another encoder, which owed `owed` of the line's
    /// time: what it found out of the line still holds. Times go on from [`FINDING_OUT`].
    pub(super) fn goes_on(mut self, owed: Duration) -> Self {
        self.owed = self.allowed * owed.as_secs_f64();
        self.at = FINDING_OUT;
        self.went_at = FINDING_OUT;
        self
    }

    /// When the first picture comes, as [`Self::takes`] counts.
    pub(super) fn begins(&self) -> Duration {
        self.at
    }

    /// How long the line takes for what's owed.
    pub(super) fn owes(&self) -> Duration {
        let long = self.owed / self.allowed.max(1.0);
        Duration::from_secs_f64(long.min(FINDING_OUT.as_secs_f64()))
    }

    /// Once whenever the rule let nothing through for [`LONG`].
    pub(super) fn held_up(&mut self) -> Option<HeldUp> {
        let long = self.left_out > 0 && self.at.saturating_sub(self.went_at) >= LONG;
        (long && !std::mem::replace(&mut self.told, long)).then_some(HeldUp {
            left_out: self.left_out,
            allowed_bps: self.allowed as u32,
            owed_bits: self.owed as u32,
        })
    }

    /// So many bits a second are allowed from now on, and `fps` pictures come in (0: not known).
    /// Returns the rate to tell the chip, which shares it over as many pictures as it was opened
    /// for, come they or not.
    pub(super) fn allow(&mut self, bps: u32, fps: f64) -> u32 {
        let slower = f64::from(bps) / self.allowed.max(1.0);
        self.owed *= slower.min(1.0);
        self.allowed = f64::from(bps);
        self.come = match fps >= 1.0 {
            true => fps.min(self.opened_for),
            false => self.opened_for,
        };
        let shares = self.opened_for / self.come.min(self.wanted());
        (self.allowed * shares.clamp(1.0, MOST_SHARES)) as u32
    }

    /// For how many pictures a second what's allowed is enough, if all of them move.
    fn wanted(&self) -> f64 {
        if self.at < FINDING_OUT {
            return self.opened_for;
        }
        let enough = self.allowed / (self.dots * BITS_A_DOT);
        enough.clamp(self.opened_for / MOST_SHARES, self.opened_for)
    }

    /// Whether the picture that is there `at` is to be encoded. `needed`: in any case.
    pub(super) fn takes(&mut self, at: Duration, needed: bool) -> bool {
        let passed = at.saturating_sub(self.at).as_secs_f64();
        self.owed = (self.owed - passed * self.allowed).max(0.0);
        self.at = at;
        let may_owe = match at < FINDING_OUT {
            true => FINDING_OUT,
            false if self.wanted() < self.opened_for => MAY_OWE_WHEN_SLOW,
            false => MAY_OWE,
        };
        let takes = needed || self.owed <= self.allowed * may_owe.as_secs_f64();
        self.left_out += u32::from(!takes);
        takes
    }

    /// The picture taken came out with so many bytes.
    pub(super) fn went(&mut self, bytes: usize) {
        self.owed += bytes as f64 * 8.0;
        (self.went_at, self.left_out, self.told) = (self.at, 0, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: (u32, u32) = (1920, 1080);

    /// What went out in the last five of ten seconds of 60 pictures each, from a chip that makes
    /// none smaller than `least` bits: pictures a second, and Mbit/s.
    fn sent(bps: u32, least: f64) -> (f64, f64) {
        sent_of(bps, |told| (told / 60.0).max(least))
    }

    /// The same where `each` says how many bits a picture has, for the rate the chip is told.
    fn sent_of(bps: u32, each: impl Fn(f64) -> f64) -> (f64, f64) {
        let mut pace = Pace::new(FULL_HD, 60, 10_000_000);
        let (mut pictures, mut bits) = (0.0, 0.0);
        for n in 0..600 {
            let each = each(f64::from(pace.allow(bps, 60.0)));
            // As uneven as they come.
            let at = Duration::from_micros(n * 16_667 + (n % 3) * 2_000);
            if pace.takes(at, n == 0) {
                pace.went((each / 8.0) as usize);
                if n >= 300 {
                    pictures += 0.2;
                    bits += each * 0.2;
                }
            }
        }
        (pictures, bits / 1e6)
    }

    #[test]
    fn a_line_that_is_fast_enough_gets_every_picture() {
        for bps in [4_000_000, 6_000_000, 10_000_000] {
            let (pictures, mbit) = sent(bps, 30_000.0);
            assert_eq!(pictures.round(), 60.0, "{bps}");
            assert!((mbit * 1e6 / f64::from(bps) - 1.0).abs() < 0.02, "{mbit}");
        }
    }

    #[test]
    fn a_slow_line_gets_fewer_pictures_with_more_in_each() {
        let (pictures, mbit) = sent(2_000_000, 30_000.0);
        assert!((30.0..35.0).contains(&pictures), "{pictures}");
        assert!((1.9..2.1).contains(&mbit), "{mbit}");
        let (fewer, _) = sent(1_200_000, 30_000.0);
        assert!((17.0..21.0).contains(&fewer), "{fewer}");
    }

    #[test]
    fn small_pictures_all_go_out_on_a_slow_line_too() {
        let (pictures, _) = sent_of(1_000_000, |_| 8_000.0);
        assert_eq!(pictures.round(), 60.0, "text that scrolls slowly");
    }

    #[test]
    fn a_chip_that_makes_them_too_large_never_sends_more_than_allowed() {
        // The AMD chip in the processor: 5 Mbit/s for 60.
        for bps in [500_000, 1_000_000, 2_000_000] {
            let (pictures, mbit) = sent(bps, 83_000.0);
            let most = f64::from(bps) / 1e6;
            assert!(mbit <= most * 1.03 && mbit > most * 0.9, "{mbit} of {most}");
            assert!(pictures >= 5.0, "{pictures}");
        }
    }

    #[test]
    fn after_a_large_picture_the_next_waits_and_a_key_frame_never_does() {
        let mut pace = Pace::new(FULL_HD, 60, 2_000_000);
        let ms = |ms| FINDING_OUT + Duration::from_millis(ms);
        assert!(pace.takes(ms(0), true));
        pace.went(150_000);
        assert!(!pace.takes(ms(100), false));
        assert!(pace.takes(ms(200), true), "somebody began to watch");
        assert!(!pace.takes(ms(300), false));
        assert!(!pace.takes(ms(500), false));
        assert!(pace.takes(ms(560), false), "80 kbit are left");
    }

    #[test]
    fn every_picture_goes_out_while_the_line_isnt_known_yet() {
        let mut pace = Pace::new(FULL_HD, 60, 1_500_000);
        for n in 0..60 {
            assert_eq!(pace.allow(1_500_000, 60.0), 1_500_000, "no larger ones");
            assert!(pace.takes(Duration::from_millis(n * 16), false), "{n}");
            pace.went(5_000);
        }
        assert!(!pace.takes(FINDING_OUT, false), "much is owed by then");
        let mut pace = Pace::new(FULL_HD, 60, 500_000);
        let took = (0..60).filter(|n| {
            let takes = pace.takes(Duration::from_millis(n * 16), false);
            pace.went(if takes { 10_000 } else { 0 });
            takes
        });
        assert!((6..=14).contains(&took.count()), "far too much isn't sent");
    }

    /// Once the line falls from the first to the second, how long nothing goes at most. Each
    /// picture is as large as the chip makes it, and never smaller than 30 kbit.
    fn longest_after_a_fall(from: u32, to: u32) -> Duration {
        let mut pace = Pace::new(FULL_HD, 60, from);
        let (mut longest, mut last) = (Duration::ZERO, Duration::ZERO);
        for n in 0..600 {
            let bps = if n < 300 { from } else { to };
            let each = (f64::from(pace.allow(bps, 60.0)) / 60.0).max(30_000.0);
            let at = Duration::from_micros(n * 16_667);
            // One that's much larger than its share just before, as when all of it changes.
            let each = if n == 299 { each * 12.0 } else { each };
            if pace.takes(at, n == 0) {
                pace.went((each / 8.0) as usize);
                longest = if n > 299 {
                    longest.max(at - last)
                } else {
                    longest
                };
                last = at;
            }
        }
        longest
    }

    #[test]
    fn a_line_that_gets_slower_never_means_seconds_without_a_picture() {
        for (from, to) in [(10_000_000, 1_000_000), (6_000_000, 500_000)] {
            let longest = longest_after_a_fall(from, to);
            assert!(
                longest < Duration::from_millis(300),
                "{from} to {to}: {longest:?}"
            );
        }
    }

    #[test]
    fn a_line_that_gets_faster_pays_off_sooner() {
        let mut pace = Pace::new(FULL_HD, 60, 1_000_000).goes_on(Duration::ZERO);
        let ms = |ms| FINDING_OUT + Duration::from_millis(ms);
        assert!(pace.takes(ms(0), true));
        pace.went(125_000);
        pace.allow(10_000_000, 60.0);
        assert_eq!(pace.owes(), Duration::from_millis(100));
        assert!(pace.takes(ms(1), false));
    }

    #[test]
    fn an_encoder_opened_anew_knows_the_line_and_what_is_owed() {
        let mut pace = Pace::new(FULL_HD, 60, 1_000_000).goes_on(Duration::from_millis(150));
        let first = pace.begins();
        assert_eq!(pace.owes(), Duration::from_millis(150));
        assert!(pace.takes(first, true), "its first is a key frame");
        pace.went(12_500);
        let next = |ms| first + Duration::from_millis(ms);
        assert!(!pace.takes(next(16), false), "no free second");
        assert!(pace.takes(next(201), false));
    }

    #[test]
    fn it_says_once_that_nothing_went_for_long() {
        let mut pace = Pace::new(FULL_HD, 60, 1_000_000).goes_on(Duration::ZERO);
        let at = |n: u64| FINDING_OUT + Duration::from_millis(n * 100);
        assert!(pace.takes(at(0), true));
        pace.went(125_000);
        let mut said = Vec::new();
        for n in 1..=6 {
            assert!(!pace.takes(at(n), false));
            said.extend(pace.held_up());
        }
        let held = HeldUp {
            left_out: 3,
            allowed_bps: 1_000_000,
            owed_bits: 700_000,
        };
        assert_eq!(said, [held]);
        // A screen where nothing moves sends nothing either, and that's not the rule's doing.
        assert!(pace.takes(at(50), false));
        pace.went(1_000);
        assert!(pace.takes(at(99), false));
        assert_eq!(pace.held_up(), None);
    }

    #[test]
    fn a_clock_that_jumps_as_after_a_sleep_holds_up_nothing() {
        let mut pace = Pace::new(FULL_HD, 60, 2_000_000);
        let hours = |hours: u64, ms| Duration::from_secs(hours * 3_600) + Duration::from_millis(ms);
        assert!(pace.takes(hours(1, 0), true));
        pace.went(150_000);
        assert!(
            !pace.takes(hours(1, 16), false),
            "a large one went out before it"
        );
        assert!(pace.takes(hours(9, 0), false), "it's long gone");
        pace.went(4_000);
        assert!(pace.takes(hours(9, 16), false));
        // Back a little, should a clock ever do that: as if no time had passed.
        assert!(pace.takes(hours(9, 0), false));
    }

    #[test]
    fn a_picture_alone_gets_more_but_not_a_whole_second() {
        let mut pace = Pace::new(FULL_HD, 60, 6_000_000);
        assert_eq!(pace.allow(6_000_000, 60.0), 6_000_000);
        assert_eq!(pace.allow(6_000_000, 30.0), 12_000_000);
        assert_eq!(pace.allow(6_000_000, 1.0), 24_000_000);
        assert_eq!(pace.allow(6_000_000, 0.0), 6_000_000, "not known yet");
    }
}
