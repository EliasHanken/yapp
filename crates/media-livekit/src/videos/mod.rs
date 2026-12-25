//! Videos that play in a message (docs/plans/2026-12-24-videos-in-chat.md): a file's
//! pictures and sound, decoded by the system a little ahead ([`Decoder`]), and each handed
//! out when it's due ([`Player`]). Nothing here opens a device or draws: whoever does asks
//! for the sound the speakers play and the picture to show.
//!
//! The system only ever reads a file our own reader wrote ([`Prepared`]), so nothing a
//! stranger put together reaches its parser.

pub mod apart;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(all(test, target_os = "macos"))]
mod mac_tests;
mod player;
#[cfg(test)]
mod tests;
mod turned;
#[cfg(windows)]
mod win;

use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tempfile::{NamedTempFile, TempPath};
use yapp_client_core::call::ShareFrame;
use yapp_protocol::videos::MAX_BYTES;
use yapp_video_file::{About, Error, Turn, Video};

pub use player::{Open, Player, Speakers};
pub use yapp_video_file::Sound as Heard;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub from: Duration,
    /// Its pictures in this size, turned the way they're shown. Both even.
    pub width: u32,
    pub height: u32,
    /// How many samples of sound a second; `None` for none.
    pub rate: Option<u32>,
}

impl Wanted {
    /// The size its pictures are decoded in, before they're turned by `turn`.
    fn encoded(&self, turn: Turn) -> (u32, u32) {
        match turn.on_its_side {
            true => (self.height, self.width),
            false => (self.width, self.height),
        }
    }
}

/// Why a video doesn't play.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// This computer has nothing to decode it with.
    #[error("this computer can't play it: {0}")]
    Here(String),
    #[error("the video is damaged: {0}")]
    Damaged(String),
    /// Something that has nothing to do with it, and may pass. Shown to people.
    #[error("it doesn't play now: {0}")]
    Failed(&'static str),
}

/// Decodes a video's file from one place on, as fast as it's asked to.
pub trait Decoder {
    /// The next picture; `None` once there's no more.
    fn frame(&mut self) -> Result<Option<Frame>, Refused>;
    /// The next stretch of sound; `None` once there's no more.
    fn sound(&mut self) -> Result<Option<Sound>, Refused>;
    /// Whether it goes on once the video is opened anew, as for a jump. It's let go of after
    /// that then, and otherwise before, so that there's only one.
    fn goes_on(&self) -> bool;
}

/// A video ready to be decoded: a file our own reader wrote, deleted when this is dropped.
#[derive(Debug)]
pub struct Prepared {
    /// Held for as long as it's used: no other YAPP sweeps the file up meanwhile. Before
    /// it, so it's let go of first.
    _in_use: File,
    file: TempPath,
    about: About,
    /// How its pictures are turned once they're decoded: the copy doesn't say.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only a Mac decodes in YAPP itself")
    )]
    turn: Turn,
    /// What decodes it, if that's another process.
    apart: Option<Arc<apart::Kept>>,
}

/// What the copies are called: this, a few letters and digits, and what a video ends in.
const COPY: &str = "yapp-video-";
const LETTERS: usize = 6;

/// A new file in `folder` for a copy, filled by `fill` and then marked as in use: once it's
/// marked, Windows lets nobody write to it, not even us.
fn copy_in<E: From<io::Error>>(
    folder: &Path,
    ending: &str,
    mut fill: impl FnMut(&mut NamedTempFile) -> Result<(), E>,
) -> Result<NamedTempFile, E> {
    loop {
        let mut copy = tempfile::Builder::new()
            .prefix(COPY)
            .rand_bytes(LETTERS)
            // What the system's reader goes by.
            .suffix(ending)
            .tempfile_in(folder)?;
        fill(&mut copy)?;
        copy.as_file().lock_shared()?;
        // Another YAPP that just started may have swept it up before it was marked.
        if copy.path().exists() {
            return Ok(copy);
        }
    }
}

/// Deletes the copies a YAPP that crashed left behind. Those still in use, by this one or
/// another, stay. Reads the folder for temporary files: not on a thread that mustn't wait.
pub fn sweep() {
    if let Err(e) = sweep_in(&std::env::temp_dir()) {
        tracing::warn!("copies of videos may be left behind: {e}");
    }
}

fn sweep_in(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // A link isn't followed, and what isn't a plain file isn't opened.
        if !is_copy(&entry.file_name()) || !entry.file_type()?.is_file() {
            continue;
        }
        let swept = File::open(entry.path()).and_then(|file| match file.try_lock() {
            Ok(()) => fs::remove_file(entry.path()),
            Err(TryLockError::WouldBlock) => Ok(()),
            Err(TryLockError::Error(e)) => Err(e),
        });
        // Gone already, or somebody else's: the others are still looked at.
        if let Err(e) = swept {
            tracing::debug!("a copy of a video stays: {e}");
        }
    }
    Ok(())
}

/// Whether a file's name is one [`copy_in`] gives.
fn is_copy(name: &OsStr) -> bool {
    let letters = name.to_str().and_then(|name| {
        let rest = name.strip_prefix(COPY)?;
        rest.strip_suffix(".mp4")
            .or_else(|| rest.strip_suffix(".mov"))
    });
    letters.is_some_and(|l| l.len() == LETTERS && l.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl Prepared {
    /// Writes the video at `file`, which may be anyone's bytes, again as our own reader
    /// knows it. Refused if it's damaged, or longer or larger than what plays.
    pub fn new(file: &Path) -> Result<Prepared, Refused> {
        let (turn, prepared) = Prepared::with(file, Video::read_unturned)?;
        Ok(Prepared { turn, ..prepared })
    }

    /// The same, to be decoded in a process of its own, which `program` is. It's open in one
    /// place at a time: whoever opened it before gets nothing more.
    pub fn apart(file: &Path, program: apart::Program) -> Result<Prepared, Refused> {
        let read = |file: &mut File| {
            let (video, turn, cuts) = Video::read_plain(file)?;
            Ok((video, (turn, cuts)))
        };
        let ((turn, cuts), prepared) = Prepared::with(file, read)?;
        // Trying again won't help: it can only be saved.
        let joined = || Refused::Here("it's put together from several parts".into());
        let cuts = cuts.ok_or_else(joined)?;
        let changes = apart::Changes { turn, cuts };
        let apart = Some(Arc::new(apart::Kept::new(program, changes)));
        Ok(Prepared { apart, ..prepared })
    }

    /// What's written is what `read` makes of it, beside what the copy doesn't say.
    fn with<T>(
        file: &Path,
        read: impl FnOnce(&mut File) -> Result<(Video, T), Error>,
    ) -> Result<(T, Prepared), Refused> {
        // No disk to write to is this computer's trouble, not the file's.
        let here = |e: std::io::Error| {
            tracing::warn!("a copy of a video wasn't made: {e}");
            Refused::Failed("it couldn't be got ready")
        };
        let mut file = File::open(file).map_err(here)?;
        // One kept from an earlier "Save…" had no limit.
        if file.metadata().map_err(here)?.len() > MAX_BYTES {
            return Err(Refused::Damaged("it's larger than one that plays".into()));
        }
        let refused = |e: Error| match e {
            Error::File(kind) => here(kind.into()),
            e => Refused::Damaged(e.to_string()),
        };
        let (video, unsaid) = read(&mut file).map_err(refused)?;
        let about = video.about();
        if !about.plays() {
            return Err(Refused::Damaged(
                "it's longer or larger than it said".into(),
            ));
        }
        let folder = std::env::temp_dir();
        let written = copy_in(&folder, video.ending(), |copy| video.write(&mut file, copy))
            .map_err(refused)?;
        let (in_use, file) = written.into_parts();
        let prepared = Prepared {
            _in_use: in_use,
            file,
            about,
            turn: Turn::default(),
            apart: None,
        };
        Ok((unsaid, prepared))
    }

    pub fn about(&self) -> About {
        self.about
    }

    /// Decodes it `from` this far in, with its sound at `rate` samples a second if that's
    /// wanted.
    pub fn open(&self, from: Duration, rate: Option<u32>) -> Result<Box<dyn Decoder>, Refused> {
        // One without any isn't asked for it.
        let rate = rate.filter(|_| self.about.sound != Heard::None);
        let wanted = |most| {
            let (width, height) = drawn_at(self.about.width, self.about.height, most);
            Wanted {
                from,
                width,
                height,
                rate,
            }
        };
        if let Some(apart) = &self.apart {
            return apart.open(&self.file, wanted(LONG_SIDE_APART));
        }
        #[cfg(target_os = "macos")]
        return Ok(Box::new(mac::Reader::open(
            &self.file,
            wanted(LONG_SIDE),
            self.turn,
        )?));
        #[cfg(not(target_os = "macos"))]
        Err(Refused::Here("nothing here decodes it".into()))
    }
}

/// The most pixels along a picture's longer side: 1080p.
#[cfg(any(test, target_os = "macos"))]
const LONG_SIDE: u32 = 1920;
/// The same where each picture goes through a pipe and is drawn as an image: as large as a
/// message shows one on a display at 250 %.
const LONG_SIDE_APART: u32 = 960;

/// The size pictures of `width` by `height` are decoded at: their own up to `most` along the
/// longer side, and even, since colours are kept for two by two.
fn drawn_at(width: u32, height: u32, most: u32) -> (u32, u32) {
    let long = width.max(height).max(1);
    let side = |side: u32| {
        let side = u64::from(side) * u64::from(long.min(most)) / u64::from(long);
        (side as u32).next_multiple_of(2).max(2)
    };
    (side(width), side(height))
}
