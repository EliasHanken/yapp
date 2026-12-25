//! Reads the videos phones and cameras make (MP4 and MOV), and writes them again without
//! the notes hidden in them: where, when and with which device they were made, titles and
//! covers, a drone's path, and every other track nobody sees or hears.
//!
//! The new file is written from what's known here, never by leaving things out of the old
//! one: one picture and one sound, only the bytes those two point to, and how they're to
//! look and play. The pictures and the sound themselves stay as they were, byte for byte.
//!
//! No length in a file is believed: what it says is checked against what's there, and
//! nothing but [`MAX_INDEX`] is held in memory.

mod about;
mod coded;
mod entry;
mod kind;
mod movie;
mod parts;
#[cfg(any(test, feature = "samples"))]
pub mod samples;
mod tables;
mod track;

pub use about::{
    About, Codec, Cut, Cuts, LONG_SIDE, LONGEST, MOST_A_SECOND, SHORT_SIDE, Sound, Turn,
};
pub use kind::{Kind, LOOK_AT};
pub use movie::{MAX_INDEX, Video};

/// Why a file can't be written again without its notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// It has no pictures in it, such as an M4A.
    #[error("this isn't a video")]
    NotAVideo,
    /// It's put together in a way, or uses a codec, that isn't known here.
    #[error("hidden notes can't be taken out of this kind of video")]
    OtherKind,
    /// It isn't what it says it is.
    #[error("the video is damaged")]
    Damaged,
    /// The file couldn't be read, or the new one written.
    #[error("the video couldn't be read or written: {0}")]
    File(std::io::ErrorKind),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::UnexpectedEof => Error::Damaged,
            kind => Error::File(kind),
        }
    }
}
