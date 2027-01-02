//! Which of the two ways someone's voice reaches you is played, decided frame by frame on
//! the thread that plays them.
//!
//! Both streams keep coming, and exactly one is heard. The way changed to starts first:
//! the change happens on a frame it has brought, so a stream that brings none is never
//! waited for in silence. The other fades out on its next frame, which is in the same
//! 10 ms or the ones after.
//!
//! The two aren't at the same place in what is said: one is some milliseconds behind. A
//! change skips or repeats that much, so it waits for a pause where it can.
//!
//! While the direct way plays, the relay's copy is held against it. Sound there with none
//! here means the direct way has gone wrong, whatever the reason, and the relay takes over
//! at once. So it does when the direct way's beats stop ([`Switch::beats`]): whoever else
//! watches those may be late on a busy computer, and the sound plays on.

/// How someone's voice reaches you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// Through the media server.
    Relay,
    Direct,
}

/// What is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Want {
    /// The relay, now: the direct way is gone or no good.
    RelayAtOnce,
    /// The relay, at the next pause.
    Relay,
    /// The direct way, at the next pause.
    Direct,
}

impl Want {
    fn way(self) -> Way {
        match self {
            Want::RelayAtOnce | Want::Relay => Way::Relay,
            Want::Direct => Way::Direct,
        }
    }
}

/// So many frames of 10 ms without sound are a pause.
const PAUSE: u32 = 10;
/// A change waits for a pause no longer than this: three seconds. Then it comes on the first
/// frame that has sound if the other way has.
const NO_PAUSE: u32 = 300;
/// A way that brought nothing for this many of the other's frames isn't there now.
const ABSENT: u32 = 5;
/// So many frames with sound on the relay and none directly: 150 ms. More than the two
/// are apart where the direct way is worth having.
const UNMATCHED: u32 = 15;

/// One of the two streams.
#[derive(Debug, Clone, Copy)]
struct Stream {
    /// Its frames since the last one with sound.
    quiet: u32,
    /// The other's frames since its last one.
    absent: u32,
}

#[derive(Debug)]
pub(super) struct Switch {
    hears: Way,
    relay: Stream,
    direct: Stream,
    /// The frames the way changed to has brought since the change was asked for.
    waited: u32,
    /// The relay's frames with sound since the direct way last had any.
    unmatched: u32,
    /// The direct way still brings beats, or never said that it does.
    beats: bool,
}

/// What comes of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Heard {
    /// Whether this frame's stream is the one heard.
    pub(super) this: bool,
    /// The relay has just taken over from a direct way without the sound or the beats it
    /// should have.
    pub(super) took_over: bool,
}

impl Default for Switch {
    fn default() -> Self {
        // Neither has brought anything yet.
        let nothing_yet = Stream {
            quiet: 0,
            absent: ABSENT,
        };
        Switch {
            hears: Way::Relay,
            relay: nothing_yet,
            direct: nothing_yet,
            waited: 0,
            unmatched: 0,
            beats: true,
        }
    }
}

impl Switch {
    pub(super) fn hears(&self) -> Way {
        self.hears
    }

    /// Whether the direct way still brings beats, as of the next frame.
    pub(super) fn beats(&mut self, still: bool) {
        self.beats = still;
    }

    /// A frame came by `way`, with sound in it or not (`loud`).
    pub(super) fn frame(&mut self, way: Way, loud: bool, want: Want) -> Heard {
        let (this, other) = match way {
            Way::Relay => (&mut self.relay, &mut self.direct),
            Way::Direct => (&mut self.direct, &mut self.relay),
        };
        this.absent = 0;
        this.quiet = if loud {
            0
        } else {
            this.quiet.saturating_add(1)
        };
        other.absent = other.absent.saturating_add(1);
        let (this, other) = (*this, *other);

        // Whether or not anything is missing yet: for a while the jitter buffer makes up what
        // doesn't come any more.
        let gone = !self.beats
            && want != Want::RelayAtOnce
            && (self.hears, way) == (Way::Direct, Way::Relay);
        let took_over = self.unmatched(way, loud) || gone;
        if took_over {
            self.hears = Way::Relay;
        }
        if want.way() == self.hears {
            self.waited = 0;
        } else if way == want.way() && !took_over {
            self.waited += 1;
            let pause = this.quiet >= PAUSE && other.quiet >= PAUSE;
            // Never from a word into silence: this way may have lost it, or not have it yet.
            let has_what_the_other_has = loud || other.quiet > 0;
            if want == Want::RelayAtOnce
                || pause
                || other.absent >= ABSENT
                || (self.waited >= NO_PAUSE && has_what_the_other_has)
            {
                self.hears = way;
                self.waited = 0;
            }
        }
        Heard {
            this: self.hears == way,
            took_over,
        }
    }

    /// Whether the relay has had sound for so long, with none on the direct way that is
    /// heard, that something is wrong with it.
    fn unmatched(&mut self, way: Way, loud: bool) -> bool {
        match (self.hears, way, loud) {
            (Way::Direct, Way::Relay, true) => self.unmatched += 1,
            (Way::Direct, _, false) => {}
            (Way::Relay, ..) | (Way::Direct, Way::Direct, true) => self.unmatched = 0,
        }
        self.unmatched >= UNMATCHED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays both streams for `ticks` of 10 ms, `loud` or not by tick (relay, direct), the
    /// direct one first in each if `direct_first`. Gives back how many were heard in each.
    fn both(
        switch: &mut Switch,
        ticks: u32,
        want: Want,
        direct_first: bool,
        loud: impl Fn(u32) -> (bool, bool),
    ) -> Vec<u32> {
        let mut heard = Vec::new();
        for tick in 0..ticks {
            let (relay, direct) = loud(tick);
            let mut order = [(Way::Relay, relay), (Way::Direct, direct)];
            if direct_first {
                order.reverse();
            }
            let hears = order.map(|(way, loud)| switch.frame(way, loud, want).this);
            heard.push(hears.iter().filter(|h| **h).count() as u32);
        }
        heard
    }

    const TALKING: fn(u32) -> (bool, bool) = |_| (true, true);

    #[test]
    fn a_change_is_never_silent_and_overlaps_for_one_frame_at_most() {
        for direct_first in [true, false] {
            let mut switch = Switch::default();
            for want in [Want::Direct, Want::RelayAtOnce, Want::Direct, Want::Relay] {
                let heard = both(&mut switch, 400, want, direct_first, TALKING);
                assert_eq!(switch.hears(), want.way());
                assert!(heard.iter().all(|n| *n >= 1), "never silent: {want:?}");
                let twice = heard.iter().filter(|n| **n == 2).count();
                assert!(twice <= 1, "{want:?}: twice in {twice} frames");
            }
        }
    }

    #[test]
    fn a_change_waits_for_a_pause_but_not_for_ever() {
        let mut switch = Switch::default();
        both(&mut switch, 100, Want::Direct, false, TALKING);
        assert_eq!(switch.hears(), Way::Relay, "in the middle of a sentence");
        // The relay is 40 ms behind: its last word must be out, too.
        let ending = |tick| (tick < 4, false);
        both(&mut switch, 13, Want::Direct, false, ending);
        assert_eq!(switch.hears(), Way::Relay, "not in a pause of theirs yet");
        both(&mut switch, 2, Want::Direct, false, |_| (false, false));
        assert_eq!(switch.hears(), Way::Direct);

        let mut switch = Switch::default();
        both(&mut switch, NO_PAUSE - 1, Want::Direct, false, TALKING);
        assert_eq!(switch.hears(), Way::Relay);
        both(&mut switch, 1, Want::Direct, false, TALKING);
        assert_eq!(switch.hears(), Way::Direct, "they never pause");
    }

    #[test]
    fn a_change_in_mid_sentence_isnt_into_silence() {
        for (want, back) in [(Want::Direct, false), (Want::Relay, true)] {
            let mut switch = Switch::default();
            if back {
                both(&mut switch, 1, Want::Direct, false, |_| (false, false));
                both(&mut switch, 400, Want::Direct, false, TALKING);
            }
            both(&mut switch, NO_PAUSE - 1, want, false, TALKING);
            // The way changed to has nothing just now, and the other one goes on.
            let heard = both(&mut switch, 10, want, false, |_| (!back, back));
            assert_ne!(switch.hears(), want.way(), "{want:?}");
            assert!(heard.iter().all(|n| *n == 1));
            both(&mut switch, 1, want, false, TALKING);
            assert_eq!(switch.hears(), want.way(), "it has something again");
        }
    }

    #[test]
    fn going_back_at_once_doesnt_wait() {
        let mut switch = Switch::default();
        both(&mut switch, 400, Want::Direct, false, TALKING);
        both(&mut switch, 1, Want::RelayAtOnce, false, TALKING);
        assert_eq!(switch.hears(), Way::Relay);
    }

    #[test]
    fn a_way_that_brings_nothing_isnt_changed_to() {
        let mut switch = Switch::default();
        for _ in 0..1000 {
            let heard = switch.frame(Way::Relay, true, Want::Direct);
            assert!(heard.this, "the relay goes on");
        }
        // And back: the relay is away (reconnecting), the direct way goes on.
        both(&mut switch, 400, Want::Direct, false, TALKING);
        for _ in 0..1000 {
            assert!(switch.frame(Way::Direct, true, Want::RelayAtOnce).this);
        }
        assert!(switch.frame(Way::Relay, true, Want::RelayAtOnce).this);
    }

    #[test]
    fn a_relay_that_has_gone_away_isnt_waited_out() {
        let mut switch = Switch::default();
        both(&mut switch, 20, Want::Relay, false, TALKING);
        // The last frame of all was a direct one: the first without the relay.
        let mut frames = (2..).map(|n| (n, switch.frame(Way::Direct, true, Want::Direct).this));
        let first = frames.find(|(_, heard)| *heard);
        assert_eq!(first, Some((ABSENT, true)));
    }

    #[test]
    fn a_direct_way_without_the_sound_it_should_have_gives_way() {
        let mut switch = Switch::default();
        both(&mut switch, 400, Want::Direct, false, TALKING);
        let mut took_over = None;
        for tick in 0..50 {
            let relay = switch.frame(Way::Relay, true, Want::Direct);
            switch.frame(Way::Direct, false, Want::Direct);
            if relay.took_over {
                assert!(relay.this, "the relay is heard from that very frame");
                took_over = Some(tick);
                break;
            }
        }
        assert_eq!(took_over, Some(UNMATCHED - 1), "after 150 ms");
    }

    #[test]
    fn a_direct_way_without_beats_gives_way_to_a_relay_that_is_there() {
        for direct_first in [true, false] {
            let mut switch = Switch::default();
            both(&mut switch, 400, Want::Direct, direct_first, TALKING);
            switch.beats(false);
            // The relay is away: what the direct way still has is played.
            for _ in 0..10 {
                assert!(switch.frame(Way::Direct, true, Want::Direct).this);
            }
            let relay = switch.frame(Way::Relay, true, Want::Direct);
            assert!(relay.this && relay.took_over, "{relay:?}");
            assert_eq!(switch.hears(), Way::Relay);
        }
        // Asked to, it doesn't do it by itself.
        let mut switch = Switch::default();
        both(&mut switch, 400, Want::Direct, false, TALKING);
        switch.beats(false);
        let relay = switch.frame(Way::Relay, true, Want::RelayAtOnce);
        assert!(relay.this && !relay.took_over, "{relay:?}");
    }

    #[test]
    fn a_direct_way_that_stopped_altogether_gives_way() {
        let mut switch = Switch::default();
        both(&mut switch, 400, Want::Direct, false, TALKING);
        let frames = (0..UNMATCHED).map(|_| switch.frame(Way::Relay, true, Want::Direct));
        assert_eq!(frames.filter(|f| f.took_over).count(), 1);
    }

    #[test]
    fn two_copies_apart_are_no_reason_to_give_way() {
        // Words of 200 ms, the relay 120 ms behind, or ahead.
        for apart in [12_i32, -12] {
            let mut switch = Switch::default();
            both(&mut switch, 20, Want::Direct, false, |_| (false, false));
            assert_eq!(switch.hears(), Way::Direct);
            let word = |tick: i32| tick.rem_euclid(50) < 20;
            for tick in 0..5000 {
                let relay = switch.frame(Way::Relay, word(tick - apart), Want::Direct);
                switch.frame(Way::Direct, word(tick), Want::Direct);
                assert!(!relay.took_over, "at {tick}, {apart} apart");
            }
        }
    }
}
