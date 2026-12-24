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
    pub codec: Codec,
    pub pictures: u32,
    pub sound: bool,
}

/// The most that plays in a message. A larger one is a file to save.
pub const LONGEST: Duration = Duration::from_secs(10 * 60);
/// In pixels, whichever way up: 4K as cameras and films have it.
pub const LONG_SIDE: u32 = 4096;
pub const SHORT_SIDE: u32 = 2304;
/// Pictures a second, all in all.
pub const MOST_A_SECOND: u32 = 60;

impl About {
    /// Whether it's within what plays in a message.
    pub fn plays(&self) -> bool {
        let sides = (self.width.min(self.height), self.width.max(self.height));
        // Two more, since a second is seldom cut exactly.
        let most = (self.length.as_secs_f64() * f64::from(MOST_A_SECOND)).ceil() as u64 + 2;
        !self.length.is_zero()
            && self.length <= LONGEST
            && sides.0 > 0
            && sides.0 <= SHORT_SIDE
            && sides.1 <= LONG_SIDE
            && u64::from(self.pictures) <= most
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
            codec: Codec::Hevc,
            pictures: 601,
            sound: true,
        };
        assert!(good.plays());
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
                pictures: 1200,
                ..good
            },
        ] {
            assert!(!too_much.plays(), "{too_much:?}");
        }
    }
}
