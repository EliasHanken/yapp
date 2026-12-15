//! How a ring repeats: the loop period and level by how long it has rung
//! (docs/design/sounds.md, "The ring over time"). Spacing out and softening is what
//! keeps thirty seconds of ringing from grating.

use std::time::Duration;

use super::Sound;

/// A sound that loops until stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ring {
    /// Someone is calling you.
    Incoming,
    /// You are calling; it rings on their side.
    Outgoing,
}

impl Ring {
    pub fn sound(self) -> Sound {
        match self {
            Ring::Incoming => Sound::RingIncoming,
            Ring::Outgoing => Sound::RingOutgoing,
        }
    }

    /// Loop number `index` (from 0), starting `elapsed` after the ring began.
    pub fn nth_loop(self, index: u32, elapsed: Duration) -> Loop {
        let secs = elapsed.as_secs_f32();
        let (period, mut db) = match self {
            Ring::Outgoing => (3.0, 0.0),
            Ring::Incoming if secs < 15.0 => (3.0, 0.0),
            Ring::Incoming if secs < 30.0 => (4.5, -3.0),
            Ring::Incoming => (6.0, -6.0),
        };
        // Fade in over the first two loops, so the first ring never jolts.
        db += match index {
            0 => -6.0,
            1 => -3.0,
            _ => 0.0,
        };
        Loop {
            period: Duration::from_secs_f32(period),
            gain: 10f32.powf(db / 20.0),
        }
    }
}

/// One repetition of a ring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loop {
    /// From this loop's start to the next's.
    pub period: Duration,
    /// Linear gain on top of the volume.
    pub gain: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ring: Ring, index: u32, secs: u64) -> Loop {
        ring.nth_loop(index, Duration::from_secs(secs))
    }

    fn db(gain: f32) -> f32 {
        (20.0 * gain.log10() * 10.0).round() / 10.0
    }

    #[test]
    fn a_ring_fades_in_over_its_first_two_loops() {
        assert_eq!(db(at(Ring::Incoming, 0, 0).gain), -6.0);
        assert_eq!(db(at(Ring::Incoming, 1, 3).gain), -3.0);
        assert_eq!(db(at(Ring::Incoming, 2, 6).gain), 0.0);
        assert_eq!(db(at(Ring::Outgoing, 0, 0).gain), -6.0);
    }

    #[test]
    fn the_incoming_ring_spaces_out_and_softens_the_longer_it_rings() {
        let early = at(Ring::Incoming, 3, 9);
        let later = at(Ring::Incoming, 6, 16);
        let last = at(Ring::Incoming, 9, 31);
        assert_eq!(early.period, Duration::from_secs(3));
        assert_eq!(later.period, Duration::from_millis(4500));
        assert_eq!(last.period, Duration::from_secs(6));
        assert!(early.gain > later.gain && later.gain > last.gain);
    }

    #[test]
    fn the_outgoing_ring_stays_steady() {
        assert_eq!(at(Ring::Outgoing, 3, 9), at(Ring::Outgoing, 9, 29));
    }
}
