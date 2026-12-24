//! Videos that play in a message (docs/plans/2026-12-24-videos-in-chat.md): a file's
//! pictures and sound, decoded by the system a little ahead ([`Decoder`]), and each handed
//! out when it's due ([`Player`]). Nothing here opens a device or draws: whoever does asks
//! for the sound the speakers play and the picture to show.
//!
//! The system only ever reads a file our own reader wrote ([`Prepared`]), so nothing a
//! stranger put together reaches its parser.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(all(test, target_os = "macos"))]
mod mac_tests;
mod player;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use tempfile::TempPath;
use yapp_client_core::call::ShareFrame;
use yapp_video_file::{About, Error, Video};

pub use player::{Open, Player, Speakers};

/// Whether YAPP can play videos on this system at all.
pub const PLAYS: bool = cfg!(target_os = "macos");

/// A picture of a video, and when it's due.
#[derive(Debug, Clone)]
pub struct Frame {
    pub at: Duration,
    pub picture: ShareFrame,
}

/// A stretch of a video's sound, and when it's due: left and right in turn, at the rate
/// asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub at: Duration,
    pub samples: Vec<f32>,
}

/// How a video's file is to be decoded.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wanted {
    from: Duration,
    /// Its pictures in this size, turned the way they're shown. Both even.
    width: u32,
    height: u32,
    /// How many samples of sound a second; `None` for none.
    rate: Option<u32>,
}

/// Why a video doesn't play.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// This computer has nothing to decode it with.
    #[error("this computer can't play it: {0}")]
    Here(String),
    #[error("the video is damaged: {0}")]
    Damaged(String),
}

/// Decodes a video's file from one place on, as fast as it's asked to.
pub trait Decoder {
    /// The next picture; `None` once there's no more.
    fn frame(&mut self) -> Result<Option<Frame>, Refused>;
    /// The next stretch of sound; `None` once there's no more.
    fn sound(&mut self) -> Result<Option<Sound>, Refused>;
}

/// A video ready to be decoded: a file our own reader wrote, deleted when this is dropped.
#[derive(Debug)]
pub struct Prepared {
    file: TempPath,
    about: About,
}

impl Prepared {
    /// Writes the video at `file`, which may be anyone's bytes, again as our own reader
    /// knows it. Refused if it's damaged, or longer or larger than what plays.
    pub fn new(file: &Path) -> Result<Prepared, Refused> {
        // No disk to write to is this computer's trouble, not the file's.
        let here = |e: std::io::Error| Refused::Here(e.to_string());
        let mut file = File::open(file).map_err(here)?;
        let refused = |e: Error| match e {
            Error::File(kind) => here(kind.into()),
            e => Refused::Damaged(e.to_string()),
        };
        let video = Video::read(&mut file).map_err(refused)?;
        let about = video.about();
        if !about.plays() {
            return Err(Refused::Damaged(
                "it's longer or larger than it said".into(),
            ));
        }
        let mut written = tempfile::Builder::new()
            .prefix("yapp-video-")
            // What the system's reader goes by.
            .suffix(video.ending())
            .tempfile()
            .map_err(here)?;
        video.write(&mut file, &mut written).map_err(refused)?;
        Ok(Prepared {
            file: written.into_temp_path(),
            about,
        })
    }

    pub fn about(&self) -> About {
        self.about
    }

    /// Decodes it `from` this far in, with its sound at `rate` samples a second if that's
    /// wanted.
    #[cfg(target_os = "macos")]
    pub fn open(&self, from: Duration, rate: Option<u32>) -> Result<Box<dyn Decoder>, Refused> {
        let (width, height) = drawn_at(self.about.width, self.about.height);
        let wanted = Wanted {
            from,
            width,
            height,
            rate,
        };
        Ok(Box::new(mac::Reader::open(&self.file, wanted)?))
    }

    /// Not on this system yet: [`PLAYS`] says so before anyone asks.
    #[cfg(not(target_os = "macos"))]
    pub fn open(&self, _from: Duration, _rate: Option<u32>) -> Result<Box<dyn Decoder>, Refused> {
        let file = self.file.display();
        Err(Refused::Here(format!("nothing here decodes {file}")))
    }
}

/// The size pictures of `width` by `height` are decoded at: their own up to 1080p, and even,
/// since colours are kept for two by two.
#[cfg(any(test, target_os = "macos"))]
fn drawn_at(width: u32, height: u32) -> (u32, u32) {
    const LONG_SIDE: u32 = 1920;
    let long = width.max(height).max(1);
    let side = |side: u32| {
        let side = u64::from(side) * u64::from(long.min(LONG_SIDE)) / u64::from(long);
        (side as u32).next_multiple_of(2).max(2)
    };
    (side(width), side(height))
}
