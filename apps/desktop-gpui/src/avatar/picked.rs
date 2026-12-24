//! A picture picked on this computer, tried before it can be saved. The server takes
//! larger pictures than the app draws ([`rendition`]), and one nobody would see is
//! better refused where it's picked.

use std::path::PathBuf;

use image::ImageError;
use yapp_client_core::ProfileImage;
use yapp_picture_size::{MAX_PIXELS, NotShown, shown};

use super::DECODES;
use super::rendition::{self, MAX_SOURCE_PIXELS, MAX_SOURCE_SIDE, RenditionError};

/// The side a picked profile picture is tried at: any will do.
const TRIED_SIDE: u32 = 64;

/// Why the file at `path` can't be your picture or banner (`which`), in words; `None` if
/// it can. It's made as a card makes it, off the UI thread.
pub async fn refusal(path: PathBuf, which: ProfileImage) -> Option<String> {
    // Held while decoding; the semaphore is never closed.
    let _turn = DECODES.acquire().await.ok()?;
    let tried = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path).map_err(|e| format!("That file can't be read: {e}"))?;
        let made = match which {
            ProfileImage::Avatar => rendition::rendition(&bytes, TRIED_SIDE).map(drop),
            ProfileImage::Banner => rendition::upright(&bytes).map(drop),
        };
        made.map_err(|e| in_words(&e))?;
        // The editor shows the file itself, every frame of it.
        let whole = shown(std::io::Cursor::new(&bytes), MAX_PIXELS);
        whole.map(drop).map_err(why_not_whole)
    });
    match tried.await {
        Ok(tried) => tried.err(),
        Err(e) => Some(format!("That picture can't be opened: {e}")),
    }
}

/// What's wrong with a picture and what to do about it.
pub(super) fn in_words(e: &RenditionError) -> String {
    const MEGA: u64 = 1_000_000;
    let most = MAX_SOURCE_PIXELS / MEGA;
    match e {
        RenditionError::Unsupported => {
            "YAPP can't show that file. Pick a PNG, JPEG, GIF or WebP picture.".to_owned()
        }
        RenditionError::TooLarge(width, height) => {
            let has = (u64::from(*width) * u64::from(*height)).div_ceil(MEGA);
            format!(
                "That picture is too large to show: it has {has} megapixels, and {most} is the \
                 most. Make it smaller, or pick another."
            )
        }
        RenditionError::Decode(ImageError::Limits(_)) => format!(
            "That picture is too large to show: {MAX_SOURCE_SIDE} pixels a side and {most} \
             megapixels are the most. Make it smaller, or pick another."
        ),
        RenditionError::Damaged | RenditionError::Decode(_) | RenditionError::Empty => {
            DAMAGED.to_owned()
        }
    }
}

const DAMAGED: &str = "That picture can't be opened. It may be damaged: pick another.";

/// What's wrong with a picture that can be made into a card's, and not shown whole.
fn why_not_whole(why: NotShown) -> String {
    match why {
        NotShown::OtherKind | NotShown::Damaged => DAMAGED,
        NotShown::TooLarge => {
            "That picture moves for too long to show. Make it shorter or smaller, or pick another."
        }
        NotShown::OutOfTime => "That picture took too long to open. Try again, or pick another.",
        NotShown::Unreadable(_) => "That picture couldn't be read. Try again, or pick another.",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use yapp_picture_notes::{Kind, samples::cut_off};

    use super::super::rendition::tests::{png, png_claiming};
    use super::*;

    const BOTH: [ProfileImage; 2] = [ProfileImage::Avatar, ProfileImage::Banner];

    /// What's said of a file holding `bytes`, picked as `which`.
    fn said(bytes: &[u8], which: ProfileImage) -> Option<String> {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("picked");
        std::fs::write(&path, bytes).expect("written");
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        rt.block_on(refusal(path, which))
    }

    /// A small GIF of so many frames.
    fn with_frames(frames: u16) -> Vec<u8> {
        use image::codecs::gif::GifEncoder;
        let mut gif = Vec::new();
        let frames = (0..frames).map(|_| image::Frame::new(image::RgbaImage::new(2, 2)));
        let written = GifEncoder::new(&mut gif).encode_frames(frames);
        written.expect("a GIF");
        gif
    }

    #[test]
    fn a_picture_the_app_shows_is_fine() {
        let small = image::RgbaImage::from_pixel(30, 20, image::Rgba([9, 9, 9, 255]));
        for which in BOTH {
            assert_eq!(said(&png(&small), which), None, "{which:?}");
        }
    }

    #[test]
    fn one_the_server_takes_and_the_app_doesnt_show_is_refused() {
        // 36 megapixels, and one side too long for its 9 megapixels.
        for (width, height, why) in [(6000, 6000, "it has 36 megapixels"), (9000, 1000, "a side")] {
            for which in BOTH {
                let said = said(&png_claiming(width, height), which).expect("refused");
                assert!(said.contains(why), "{which:?}: {said}");
            }
        }
    }

    #[test]
    fn what_isnt_a_picture_or_is_a_broken_one_is_refused() {
        for which in BOTH {
            let words = said(b"a shopping list", which).expect("refused");
            assert!(words.contains("PNG, JPEG, GIF or WebP"), "{words}");
            let broken = said(&png_claiming(300, 200), which).expect("refused");
            assert!(broken.contains("damaged"), "{broken}");
            let broken = said(&cut_off(Kind::Gif), which).expect("refused");
            assert!(broken.contains("damaged"), "{which:?}: {broken}");
            let long = said(&with_frames(10_001), which).expect("refused");
            assert!(long.contains("too long to show"), "{which:?}: {long}");
            assert_eq!(said(&with_frames(150), which), None, "{which:?}");
        }
        for (why, words) in [
            (NotShown::TooLarge, "too long to show"),
            (NotShown::OutOfTime, "Try again"),
            (NotShown::Unreadable(std::io::ErrorKind::Other), "Try again"),
        ] {
            assert!(why_not_whole(why).contains(words), "{why:?}");
        }
    }
}
