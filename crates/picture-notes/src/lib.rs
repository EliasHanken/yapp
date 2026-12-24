//! Pictures without their hidden notes. A camera or an editor writes notes beside the
//! pixels: when and where it was taken, the camera and its serial number, a small preview,
//! captions, an editing history. Nobody sees them in the picture, so whoever sends one
//! may not know they're there.
//!
//! [`without_notes`] takes them out of a JPEG, PNG, GIF or WebP. The pixels aren't encoded
//! again: they stay byte for byte. Each format has a list of the parts that draw the
//! picture, and everything else goes, so a kind of note nobody thought of goes too. What
//! stays besides the pixels: which way up it is, its colours (profile, gamma), its density
//! and how an animation plays.
//!
//! It reads files that strangers made. It goes through the bytes once, never decodes
//! pixels, and keeps at most one copy, whatever the file claims.

mod gif;
mod jpeg;
mod kind;
mod orientation;
mod png;
mod reader;
#[cfg(feature = "samples")]
pub mod samples;
mod webp;

pub use kind::{Kind, LOOK_AT};

/// Why a file's notes can't be taken out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not a picture")]
    NotAPicture,
    /// A picture of a kind this can't take apart, such as HEIC or TIFF.
    #[error("a kind of picture whose notes can't be taken out")]
    OtherKind,
    #[error("a damaged picture")]
    Damaged,
}

/// The picture `bytes` without its notes, or `None` if it has none: then it's fine as it
/// is. Doing it again always gives `None`.
pub fn without_notes(bytes: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    let clean = match Kind::of(bytes) {
        None => return Err(Error::NotAPicture),
        Some(Kind::Other) => return Err(Error::OtherKind),
        Some(Kind::Jpeg) => jpeg::clean(bytes)?,
        Some(Kind::Png) => png::clean(bytes)?,
        Some(Kind::Gif) => gif::clean(bytes)?,
        Some(Kind::WebP) => webp::clean(bytes)?,
    };
    Ok((clean != bytes).then_some(clean))
}
