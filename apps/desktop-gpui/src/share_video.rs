//! The newest picture of each share you watch, ready to draw (M2b slice 3).
//!
//! On macOS a frame is the decoder's own `CVPixelBuffer`, which GPUI's `surface` draws
//! as it is: no copy, no conversion. Elsewhere the engine hands over BGRA, converted
//! off this thread, and its bytes become a GPUI image as they are, uploaded to the GPU
//! once drawn. Each replaced
//! image has to be given back to GPUI (`drop_image`), or the GPU keeps it: [`put`] and
//! [`keep_only`] return those for the caller to drop.
//!
//! [`put`]: ShareVideos::put
//! [`keep_only`]: ShareVideos::keep_only

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::RenderImage;
use yapp_client_core::call::{Picture, ShareFrame};
use yapp_domain::UserId;

/// A share's picture, as GPUI draws it.
#[derive(Clone)]
pub(crate) enum Drawable {
    /// macOS: a frame holding the decoder's buffer, for `surface`
    /// (`yapp_media_livekit::pixel_buffer` hands it over when drawn).
    #[cfg(target_os = "macos")]
    Surface(ShareFrame),
    /// Pixels in memory, for `img`.
    Image(Arc<RenderImage>),
}

/// The newest picture of a share, and its size in pixels.
#[derive(Clone)]
pub(crate) struct Shown {
    pub picture: Drawable,
    pub width: u32,
    pub height: u32,
}

/// `frame` ready to draw; `None` when it can't be (an engine's picture this app
/// doesn't know, or pixels that don't fill the frame). The engine converted the pixels
/// already, off this thread; they become the image as they are, without a copy.
pub(crate) fn drawable(frame: ShareFrame) -> Option<Shown> {
    let (width, height) = (frame.width, frame.height);
    let shown = |picture| Shown {
        picture,
        width,
        height,
    };
    #[cfg(target_os = "macos")]
    if yapp_media_livekit::pixel_buffer(&frame).is_some() {
        return Some(shown(Drawable::Surface(frame)));
    }
    let Picture::Bgra(pixels) = frame.picture else {
        return None;
    };
    // The only reference, once taken from client-core: no copy then.
    let pixels = Arc::try_unwrap(pixels).unwrap_or_else(|shared| shared.to_vec());
    let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
    let image = RenderImage::new(vec![image::Frame::new(buffer)]);
    Some(shown(Drawable::Image(Arc::new(image))))
}

/// `frame` flipped left to right, as your own camera is shown to you (a mirror is what
/// people expect to see of themselves); never what's sent. Only pixels in memory are
/// flipped: an engine's own picture is left as it is.
pub(crate) fn mirrored(frame: ShareFrame) -> ShareFrame {
    let ShareFrame {
        width,
        height,
        picture,
    } = frame;
    let picture = match picture {
        Picture::Bgra(pixels) if pixels.len() == (width as usize) * (height as usize) * 4 => {
            // The only reference, once taken from client-core: flipped in place then.
            let mut pixels = Arc::try_unwrap(pixels).unwrap_or_else(|shared| shared.to_vec());
            for row in pixels.chunks_exact_mut(width as usize * 4) {
                flip_row(row);
            }
            Picture::Bgra(Arc::new(pixels))
        }
        other => other,
    };
    ShareFrame {
        width,
        height,
        picture,
    }
}

/// A row of BGRA pixels, flipped left to right, each pixel's bytes kept in order.
fn flip_row(row: &mut [u8]) {
    let pixels = row.len() / 4;
    for i in 0..pixels / 2 {
        let (left, right) = (i * 4, (pixels - 1 - i) * 4);
        for b in 0..4 {
            row.swap(left + b, right + b);
        }
    }
}

/// The newest picture of each share or camera drawn, by whose it is.
#[derive(Default)]
pub(crate) struct ShareVideos {
    shown: HashMap<UserId, Shown>,
}

impl ShareVideos {
    /// Show `frame` for `user`'s share. Returns the image it replaces, for the caller to
    /// give back to GPUI.
    pub(crate) fn put(&mut self, user: UserId, frame: ShareFrame) -> Option<Arc<RenderImage>> {
        let shown = drawable(frame)?;
        self.shown.insert(user, shown).and_then(image_of)
    }

    /// The newest picture of `user`'s share, if one came.
    pub(crate) fn get(&self, user: UserId) -> Option<&Shown> {
        self.shown.get(&user)
    }

    /// Forget the picture of `user`'s share, so a share opened again starts afresh
    /// instead of showing the last one's. Returns its image, for the caller to give back
    /// to GPUI.
    pub(crate) fn forget(&mut self, user: UserId) -> Option<Arc<RenderImage>> {
        self.shown.remove(&user).and_then(image_of)
    }

    /// Forget the pictures of shares no longer watched. Returns their images, for the
    /// caller to give back to GPUI.
    pub(crate) fn keep_only(&mut self, watched: &HashSet<UserId>) -> Vec<Arc<RenderImage>> {
        let gone: Vec<UserId> = (self.shown.keys())
            .filter(|user| !watched.contains(user))
            .copied()
            .collect();
        gone.into_iter()
            .filter_map(|user| self.shown.remove(&user).and_then(image_of))
            .collect()
    }
}

/// The GPU image behind `shown`, if it has one.
fn image_of(shown: Shown) -> Option<Arc<RenderImage>> {
    match shown.picture {
        Drawable::Image(image) => Some(image),
        #[cfg(target_os = "macos")]
        Drawable::Surface(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, fill: u8) -> ShareFrame {
        ShareFrame {
            width,
            height,
            picture: Picture::Bgra(Arc::new(vec![fill; (width * height * 4) as usize])),
        }
    }

    fn image(shown: Option<&Shown>) -> Arc<RenderImage> {
        match shown.map(|s| &s.picture) {
            Some(Drawable::Image(image)) => image.clone(),
            _ => panic!("not an image"),
        }
    }

    #[test]
    fn bgra_pixels_become_an_image_of_the_frames_size_as_they_are() {
        let shown = drawable(frame(4, 2, 9)).expect("drawable");
        assert_eq!((shown.width, shown.height), (4, 2));
        let image = image(Some(&shown));
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (4, 2));
        assert_eq!(
            image.as_bytes(0).map(<[u8]>::len),
            Some(4 * 2 * 4),
            "GPUI's images are BGRA too: no conversion"
        );
        assert!(image.as_bytes(0).unwrap().iter().all(|b| *b == 9));
    }

    #[test]
    fn a_mirrored_frame_is_flipped_left_to_right_row_by_row() {
        // Two rows of three pixels, BGRA, each pixel's bytes alike.
        let pixels: Vec<u8> = [1u8, 2, 3, 4, 5, 6].iter().flat_map(|p| [*p; 4]).collect();
        let frame = ShareFrame {
            width: 3,
            height: 2,
            picture: Picture::Bgra(Arc::new(pixels)),
        };
        let Picture::Bgra(flipped) = mirrored(frame).picture else {
            panic!("still pixels")
        };
        let firsts: Vec<u8> = flipped.chunks(4).map(|p| p[0]).collect();
        assert_eq!(firsts, [3, 2, 1, 6, 5, 4]);
        let channels = ShareFrame {
            width: 1,
            height: 1,
            picture: Picture::Bgra(Arc::new(vec![10, 20, 30, 40])),
        };
        let Picture::Bgra(same) = mirrored(channels).picture else {
            unreachable!()
        };
        assert_eq!(
            *same,
            [10, 20, 30, 40],
            "a pixel's channels keep their order"
        );
        let short = ShareFrame {
            width: 4,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![0u8; 8])),
        };
        assert!(drawable(mirrored(short)).is_none(), "still not drawn");
    }

    #[test]
    fn a_frames_pixels_become_its_image_without_a_copy() {
        let frame = frame(64, 32, 7);
        let Picture::Bgra(pixels) = &frame.picture else {
            unreachable!()
        };
        let at = pixels.as_ptr();
        let shown = drawable(frame).expect("drawable");
        let image = image(Some(&shown));
        assert_eq!(image.as_bytes(0).unwrap().as_ptr(), at, "the same bytes");
    }

    #[test]
    fn pixels_that_dont_fill_the_frame_are_not_drawn() {
        let short = ShareFrame {
            width: 4,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![0u8; 8])),
        };
        assert!(drawable(short).is_none());
        let unknown = ShareFrame {
            width: 4,
            height: 2,
            picture: Picture::Native(Arc::new(())),
        };
        assert!(
            drawable(unknown).is_none(),
            "an engine's picture we don't know"
        );
    }

    #[test]
    fn a_replaced_or_forgotten_picture_is_handed_back_for_gpui_to_drop() {
        let (ada, bob) = (UserId::new(), UserId::new());
        let mut videos = ShareVideos::default();
        assert!(videos.put(ada, frame(2, 2, 1)).is_none(), "the first");
        let first = image(videos.get(ada));
        let replaced = videos.put(ada, frame(2, 2, 2)).expect("the old one back");
        assert_eq!(replaced.id, first.id);
        assert_ne!(image(videos.get(ada)).id, first.id, "the new one shows");

        videos.put(bob, frame(2, 2, 3));
        let bobs = image(videos.get(bob));
        let gone = videos.keep_only(&HashSet::from([ada]));
        assert_eq!(gone.iter().map(|i| i.id).collect::<Vec<_>>(), [bobs.id]);
        assert!(videos.get(bob).is_none());
        assert!(videos.get(ada).is_some());

        let adas = image(videos.get(ada));
        let forgotten = videos.forget(ada).expect("ada's back");
        assert_eq!(forgotten.id, adas.id);
        assert!(videos.get(ada).is_none());
        assert!(videos.forget(ada).is_none(), "nothing left");
    }

    #[test]
    fn a_frame_that_cant_be_drawn_keeps_the_last_picture() {
        let ada = UserId::new();
        let mut videos = ShareVideos::default();
        videos.put(ada, frame(2, 2, 1));
        let shown = image(videos.get(ada));
        let broken = ShareFrame {
            width: 2,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![0u8; 3])),
        };
        assert!(videos.put(ada, broken).is_none());
        assert_eq!(image(videos.get(ada)).id, shown.id);
    }
}
