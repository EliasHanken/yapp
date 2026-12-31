//! The newest picture of each share or camera you watch, ready to draw (M2b slice 3).
//!
//! On macOS a frame is the decoder's own `CVPixelBuffer`, which GPUI's `surface` draws
//! as it is: no copy, no conversion. Elsewhere the engine hands over BGRA, converted
//! off this thread, and its bytes become a GPUI image as they are, uploaded to the GPU
//! once drawn. Each replaced image is given back to GPUI (`drop_image`), or the GPU
//! keeps it.
//!
//! Each is a view of its own ([`Video`]): a picture comes up to 30 times a second from
//! each of nine cameras, and draws that video, not the app around it.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Bounds, Context, Corners, Entity, IntoElement, ObjectFit, Pixels, Render,
    RenderImage, Styled as _, Window, canvas,
};
#[cfg(target_os = "macos")]
use gpui::{div, surface};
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

/// One share's or camera's video: a view of its own, so a new picture redraws it and not
/// the shell around it (`sections.rs`).
pub(crate) struct Video {
    shown: Shown,
    /// How it fills the place it's drawn in, set by whoever draws it there.
    fit: Fit,
}

impl Video {
    /// A view showing `frame`, if it can be drawn.
    pub(crate) fn showing(frame: ShareFrame, cx: &mut App) -> Option<Entity<Video>> {
        let (shown, fit) = (drawable(frame)?, Fit::Whole);
        Some(cx.new(|_| Video { shown, fit }))
    }

    /// `video` shows `frame` from now on; one that can't be drawn is passed over.
    pub(crate) fn show(video: &Entity<Video>, frame: ShareFrame, cx: &mut App) {
        let Some(shown) = drawable(frame) else {
            return;
        };
        let replaced = video.update(cx, |video, cx| {
            cx.notify();
            std::mem::replace(&mut video.shown, shown)
        });
        drop_picture(&replaced, cx);
    }

    /// How large its picture is, in pixels.
    #[cfg(test)]
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.shown.width, self.shown.height)
    }

    /// `video` isn't drawn any more.
    pub(crate) fn end(video: &Entity<Video>, cx: &mut App) {
        let shown = video.read(cx).shown.clone();
        drop_picture(&shown, cx);
    }
}

/// How a video fills the place it's drawn in, its shape kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    /// All of it, with bars beside it if the shapes differ.
    Whole,
    /// All of the place, the video's edges cut off if the shapes differ.
    Filled,
}

impl Render for Video {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let fit = match self.fit {
            Fit::Whole => ObjectFit::Contain,
            Fit::Filled => ObjectFit::Cover,
        };
        match &self.shown.picture {
            #[cfg(target_os = "macos")]
            Drawable::Surface(frame) => match yapp_media_livekit::pixel_buffer(frame) {
                Some(buffer) => surface(buffer)
                    .size_full()
                    .object_fit(fit)
                    .into_any_element(),
                None => div().size_full().into_any_element(),
            },
            Drawable::Image(image) => painted(image.clone(), fit).into_any_element(),
        }
    }
}

/// `image` in all the room it's given. GPUI's `img` takes the picture's own shape instead: as
/// wide as its place it was higher than that, and lost its lower edge.
fn painted(image: Arc<RenderImage>, fit: ObjectFit) -> impl IntoElement {
    let paint = move |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let whole = fit.get_bounds(place, image.size(0));
        if let Err(e) = window.paint_image(place, whole, Corners::default(), image, 0, false) {
            log::warn!("drawing a video: {e:#}");
        }
    };
    canvas(|_, _, _| (), paint).size_full()
}

/// The video of each share or camera drawn, by which share it is, or whose camera.
pub(crate) struct Videos<K = UserId>(HashMap<K, Entity<Video>>);

impl<K> Default for Videos<K> {
    fn default() -> Self {
        Videos(HashMap::new())
    }
}

impl<K: Copy + Eq + Hash> Videos<K> {
    /// Show `frame` as the newest picture of `of`, in place of the last one. Returns
    /// whether it's its first: until then nothing is drawn that would show it, so
    /// whoever draws it must be told.
    pub(crate) fn put(&mut self, of: K, frame: ShareFrame, cx: &mut App) -> bool {
        if let Some(video) = self.0.get(&of) {
            Video::show(video, frame, cx);
            return false;
        }
        let video = Video::showing(frame, cx);
        let is_first = video.is_some();
        self.0.extend(video.map(|video| (of, video)));
        is_first
    }

    /// The video of `of`, filling its place as `fit` says, if a picture came.
    pub(crate) fn draw(&self, of: K, fit: Fit, cx: &mut App) -> Option<Entity<Video>> {
        let video = self.0.get(&of)?.clone();
        // Drawn right after, by the caller: no need to say so.
        video.update(cx, |video, _| video.fit = fit);
        Some(video)
    }

    /// Whether a picture of `of` came.
    pub(crate) fn has(&self, of: K) -> bool {
        self.0.contains_key(&of)
    }

    /// How the video of `of` was last asked to fill its place.
    #[cfg(test)]
    pub(crate) fn fit(&self, of: K, cx: &App) -> Option<Fit> {
        Some(self.0.get(&of)?.read(cx).fit)
    }

    /// The size of the newest picture of `of`, in pixels.
    pub(crate) fn size(&self, of: K, cx: &App) -> Option<(u32, u32)> {
        let shown = &self.0.get(&of)?.read(cx).shown;
        Some((shown.width, shown.height))
    }

    /// Forget the video of `of`, so one opened again starts afresh instead of showing the
    /// last one's picture.
    pub(crate) fn forget(&mut self, of: K, cx: &mut App) {
        if let Some(video) = self.0.remove(&of) {
            Video::end(&video, cx);
        }
    }

    /// Forget all videos but those in `drawn`.
    pub(crate) fn keep_only(&mut self, drawn: &HashSet<K>, cx: &mut App) {
        let gone: Vec<K> = (self.0.keys())
            .filter(|of| !drawn.contains(of))
            .copied()
            .collect();
        for of in gone {
            self.forget(of, cx);
        }
    }
}

/// Give the image of a picture no longer drawn back to GPUI, or the GPU keeps it.
fn drop_picture(shown: &Shown, cx: &mut App) {
    match &shown.picture {
        Drawable::Image(image) => cx.drop_image(image.clone(), None),
        #[cfg(target_os = "macos")]
        Drawable::Surface(_) => {}
    }
}

#[cfg(all(test, target_os = "macos"))]
mod place_tests;

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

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

    /// The image `videos` shows for `user`.
    fn shows(videos: &Videos, user: UserId, cx: &App) -> Option<gpui::ImageId> {
        let video = videos.0.get(&user)?;
        Some(image(Some(&video.read(cx).shown)).id)
    }

    #[gpui::test]
    fn a_first_picture_is_news_and_the_next_ones_only_to_the_video(cx: &mut TestAppContext) {
        let (ada, bob) = (UserId::new(), UserId::new());
        let mut videos = Videos::default();
        cx.update(|cx| {
            assert!(videos.put(ada, frame(2, 2, 1), cx), "the first");
            let first = shows(&videos, ada, cx);
            assert!(!videos.put(ada, frame(4, 2, 2), cx));
            assert_ne!(shows(&videos, ada, cx), first, "the new one shows");
            assert_eq!(videos.size(ada, cx), Some((4, 2)));

            assert!(videos.put(bob, frame(2, 2, 3), cx));
            videos.keep_only(&HashSet::from([ada]), cx);
            assert!(shows(&videos, bob, cx).is_none());
            assert!(shows(&videos, ada, cx).is_some());

            videos.forget(ada, cx);
            assert!(shows(&videos, ada, cx).is_none());
            assert!(videos.put(ada, frame(2, 2, 1), cx), "afresh");
        });
    }

    #[gpui::test]
    fn a_frame_that_cant_be_drawn_keeps_the_last_picture(cx: &mut TestAppContext) {
        let ada = UserId::new();
        let mut videos = Videos::default();
        let broken = ShareFrame {
            width: 2,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![0u8; 3])),
        };
        cx.update(|cx| {
            videos.put(ada, frame(2, 2, 1), cx);
            let shown = shows(&videos, ada, cx);
            assert!(!videos.put(ada, broken, cx));
            assert_eq!(shows(&videos, ada, cx), shown);
        });
    }
}
