//! What a video is, and whether it's one that plays in a message.

use std::time::Duration;

/// How its pictures are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

/// What a video says of itself. Its pictures can still turn out to be otherwise: whoever
/// decodes them checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct About {
    pub length: Duration,
    /// Its size as it's shown: turned the way it's to be.
    pub width: u32,
    pub height: u32,
    /// The size its pictures are encoded in, before cropping: the largest its codec's
    /// settings name. `None` if they name none, if what the file says of their size is
    /// another, or if they're shown in some other way than upright, turned or mirrored.
    pub coded: Option<(u32, u32)>,
    pub codec: Codec,
    pub pictures: u32,
    /// How many of those are only there still from before it was cut: they don't show. None,
    /// unless each has had its time, no more of them a second than may play, and few have to be
    /// decoded before the first that shows.
    pub left_over: u32,
    pub sound: Sound,
    /// Whether it plays at the speed it was recorded at. Edits can say another, or that it
    /// stands still.
    pub own_speed: bool,
}

/// How decoded pictures are to be turned, for whoever does that themselves
/// ([`crate::Video::read_unturned`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Turn {
    /// Each row becomes a column, the topmost one the leftmost. Before the others.
    pub on_its_side: bool,
    pub right_to_left: bool,
    pub upside_down: bool,
}

/// Which stretch of a track plays, for whoever leaves the rest out themselves
/// ([`crate::Video::read_plain`]). All of it, unless it says otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cut {
    /// Where that begins, in the track.
    pub begins: Duration,
    /// How far into the video it's then.
    pub after: Duration,
    /// How long it plays; `None` to the track's end.
    pub length: Option<Duration>,
}

/// Those of a video's two tracks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cuts {
    pub pictures: Cut,
    pub sound: Cut,
}

/// What's heard with a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    None,
    /// AAC-LC or HE-AAC, 1 to 8 channels at 8 to 96 kHz, and the same wherever it says so.
    Plain,
    /// Something else, which a decoder may know: that isn't tried.
    Other,
}

/// The most that plays in a message. A larger one is a file to save.
pub const LONGEST: Duration = Duration::from_secs(10 * 60);
/// In pixels, whichever way up: 4K as cameras and films have it.
pub const LONG_SIDE: u32 = 4096;
pub const SHORT_SIDE: u32 = 2304;
/// Pictures a second, all in all, as a camera calls it.
pub const MOST_A_SECOND: u32 = 60;
/// What that can be by the times it writes: 5 % more. Phones' clocks are uneven, and one that
/// films 60 a second often has a hair more.
const MOST_WRITTEN: u32 = MOST_A_SECOND * 21 / 20;

/// The most pictures in as long as this.
pub(crate) fn most_in(length: Duration) -> u64 {
    // Two more, since a second is seldom cut exactly.
    (length.as_secs_f64() * f64::from(MOST_WRITTEN)).ceil() as u64 + 2
}

impl About {
    /// Whether it's within what plays in a message.
    pub fn plays(&self) -> bool {
        let fits = |(width, height): (u32, u32)| {
            let (short, long) = (width.min(height), width.max(height));
            short > 0 && short <= SHORT_SIDE && long <= LONG_SIDE
        };
        let shown = u64::from(self.pictures.saturating_sub(self.left_over));
        !self.length.is_zero()
            && self.length <= LONGEST
            && fits((self.width, self.height))
            && self.coded.is_some_and(fits)
            && shown <= most_in(self.length)
            && u64::from(self.pictures) <= most_in(LONGEST)
            && self.sound != Sound::Other
            && self.own_speed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_so_much_plays() {
        let good = About {
            length: Duration::from_secs(10),
            width: 1080,
            height: 1920,
            coded: Some((1920, 1088)),
            codec: Codec::Hevc,
            pictures: 601,
            left_over: 0,
            sound: Sound::Plain,
            own_speed: true,
        };
        assert!(good.plays());
        let cut = About {
            pictures: 1200,
            left_over: 600,
            ..good
        };
        assert!(cut.plays());
        for too_much in [
            About {
                length: Duration::ZERO,
                pictures: 1,
                ..good
            },
            About {
                length: LONGEST + Duration::from_millis(1),
                ..good
            },
            About { width: 0, ..good },
            About {
                height: LONG_SIDE + 1,
                ..good
            },
            About {
                width: SHORT_SIDE + 1,
                height: SHORT_SIDE + 1,
                ..good
            },
            About {
                coded: None,
                ..good
            },
            About {
                coded: Some((16_384, 16_384)),
                ..good
            },
            About {
                pictures: 1200,
                ..good
            },
            About {
                left_over: 500,
                ..cut
            },
            About {
                pictures: 37_803,
                left_over: 37_800,
                ..good
            },
            About {
                sound: Sound::Other,
                ..good
            },
            About {
                own_speed: false,
                ..good
            },
        ] {
            assert!(!too_much.plays(), "{too_much:?}");
        }
    }
}
