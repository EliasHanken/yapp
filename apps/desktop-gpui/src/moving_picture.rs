//! A picture that may have more than one frame (GIF, WebP), playing.
//!
//! GPUI plays one too, but asks for the next refresh of the screen each time it draws it:
//! a GIF of 10 frames a second had the whole window drawn 240 times a second on a 240 Hz
//! screen (#872). So here a timer waits for the picture's next frame. It can go once
//! GPUI does the same (zed-industries/gpui#801).

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Element, ElementId, Global, GlobalElementId, Hitbox, ImageSource, Img,
    ImgResourceLoader, InspectorElementId, InteractiveElement as _, LayoutId, ObjectFit, Pixels,
    RenderImage, Window, img,
};

use crate::in_sight::is_seen;
use crate::wake::Wake;

#[cfg(test)]
mod tests;

/// The picture at `source`, `dressed`, playing if it moves: while it's in sight, in a
/// window that's in front, and unless the system asks for less motion. One that moves is
/// always shown whole ([`ObjectFit::Contain`]).
///
/// Use this and not `img(…).id(…)`, which plays at every refresh. `img(…)` without an id is
/// right for a picture that stands still: it shows the first frame.
pub(crate) fn moving_picture(
    id: impl Into<ElementId>,
    source: impl Into<ImageSource>,
    dressed: impl FnOnce(Img) -> Img,
) -> MovingPicture {
    let source = source.into();
    MovingPicture {
        id: id.into(),
        picture: dressed(img(source.clone())),
        source,
    }
}

/// See [`moving_picture`].
pub(crate) struct MovingPicture {
    id: ElementId,
    source: ImageSource,
    /// Places it, and draws all but the frames: one that stands still, is on its way or
    /// is damaged.
    picture: Img,
}

/// The picture at `source`, if it's here and has more than one frame.
fn with_frames(
    source: &ImageSource,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let picture = match source {
        ImageSource::Resource(file) => window.use_asset::<ImgResourceLoader>(file, cx)?.ok(),
        ImageSource::Custom(load) => load(window, cx)?.ok(),
        ImageSource::Render(picture) => Some(picture.clone()),
        ImageSource::Image(image) => image.clone().use_render_image(window, cx),
    };
    picture.filter(|picture| picture.frame_count() > 1)
}

/// How long frame `ix` of `picture` stays. One that says 10 ms or less stays for 100, as in
/// Chrome, Firefox and Safari, for a GIF and a WebP alike: whoever made it set no speed, or
/// never saw it at that one.
pub(crate) fn stays(picture: &RenderImage, ix: usize) -> Duration {
    let says = Duration::from(picture.delay(ix));
    match says <= Duration::from_millis(10) {
        true => Duration::from_millis(100),
        false => says,
    }
}

/// So far behind that it goes on from here: the computer slept, or the app stood still.
const FAR_BEHIND: Duration = Duration::from_secs(1);

/// The longest a picture waits before it begins, to be in step with the others.
const WAITS: u128 = 100;

/// When the first picture began to play. The others begin in step with it.
struct Began(Instant);

impl Global for Began {}

/// The first moment from `now` on that's in step with what plays since `began`: a whole number
/// of beats after it, and all frames of `picture` last whole beats. So those that came one after
/// the other, as files do, are drawn in the same pictures of the window, and not each in its own.
fn in_step(picture: &RenderImage, began: Instant, now: Instant) -> Instant {
    let lasts = |frame| stays(picture, frame).as_millis();
    let all = (0..picture.frame_count()).map(lasts).fold(0, divides_both);
    let all = all.max(1);
    let beat = all * 1_000_000 / all.div_ceil(WAITS);
    let into = now.saturating_duration_since(began).as_nanos() % beat;
    match into {
        0 => now,
        _ => now + Duration::from_nanos((beat - into) as u64),
    }
}

/// The greatest number that divides both.
fn divides_both(a: u128, b: u128) -> u128 {
    match b {
        0 => a,
        _ => divides_both(b, a % b),
    }
}

/// The frame a picture is at. Kept from one draw to the next, and dropped with its timer
/// when the picture isn't drawn any more.
#[derive(Default)]
struct Turn {
    frame: usize,
    /// When this frame's time began; nothing while it rests.
    since: Option<Instant>,
    wake: Wake,
}

impl Turn {
    /// Go to the next frame if this one's time is over. When the one it's at then ends. The
    /// first picture of all `began` to play then.
    fn go_on(&mut self, picture: &RenderImage, began: Instant, now: Instant) -> Instant {
        let lasts = |frame| stays(picture, frame);
        let Some(since) = self.since else {
            let begins = in_step(picture, began, now);
            self.since = Some(begins);
            return begins + lasts(self.frame);
        };
        let ends = since + lasts(self.frame);
        if now < ends {
            return ends;
        }
        // One at a time, as GPUI does it: frames quicker than the screen all show, only
        // slower. Its time began when the last one's ended, so being late doesn't add up.
        // Not after a sleep: all it missed would race by.
        self.frame = (self.frame + 1) % picture.frame_count();
        let begins = match now - ends > FAR_BEHIND {
            true => in_step(picture, began, now),
            false => ends,
        };
        self.since = Some(begins);
        begins + lasts(self.frame)
    }

    /// Play on, and see to it that the view is drawn when the next frame is due.
    fn play(&mut self, picture: &RenderImage, window: &mut Window, cx: &mut App) {
        let now = cx.background_executor().now();
        if !cx.has_global::<Began>() {
            cx.set_global(Began(now));
        }
        let due = self.go_on(picture, cx.global::<Began>().0, now);
        self.wake.at(due, window, cx);
    }

    /// Stay at this frame. It gets its whole time again afterwards.
    fn rest(&mut self) {
        self.since = None;
        self.wake.never();
    }
}

impl Element for MovingPicture {
    /// The picture if it moves, and what GPUI's own keeps.
    type RequestLayoutState = (
        Option<Arc<RenderImage>>,
        <Img as Element>::RequestLayoutState,
    );
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.picture.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let moves = with_frames(&self.source, window, cx);
        // Without an id, GPUI's own doesn't play it.
        let id = id.filter(|_| moves.is_none());
        let (layout, still) = self.picture.request_layout(id, inspector_id, window, cx);
        (layout, (moves, still))
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (moves, still): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let id = id.filter(|_| moves.is_none());
        (self.picture).prepaint(id, inspector_id, bounds, still, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (moves, still): &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (Some(moves), Some(id)) = (moves, id) else {
            (self.picture).paint(id, inspector_id, bounds, still, hitbox, window, cx);
            return;
        };
        let plays = is_seen(bounds, window) && !cx.reduce_motion();
        let frame = window.with_element_state(id, |turn: Option<Turn>, window| {
            let mut turn = turn.unwrap_or_default();
            // Another picture may have come in its place.
            turn.frame = turn.frame.min(moves.frame_count() - 1);
            match plays {
                true => turn.play(moves, window, cx),
                false => turn.rest(),
            }
            (turn.frame, turn)
        });
        let hitbox = hitbox.as_ref();
        (self.picture.interactivity()).paint(
            None,
            inspector_id,
            bounds,
            hitbox,
            window,
            cx,
            |style, window, _| {
                let whole = ObjectFit::Contain.get_bounds(bounds, moves.size(frame));
                let corners = style.corner_radii.to_pixels(window.rem_size());
                // GPUI keeps each frame on the graphics card by the picture and its number, so
                // going round again sends nothing there.
                let drawn = window.paint_image(bounds, whole, corners, moves.clone(), frame, false);
                if let Err(e) = drawn {
                    log::warn!("drawing a frame of a picture: {e:#}");
                }
            },
        );
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, Rgba, RgbaImage};

    /// Frames that stay for `delays`, in milliseconds.
    pub(crate) fn frames(delays: &[u32]) -> Vec<Frame> {
        let frame = |(shade, ms): (u8, &u32)| {
            let picture = RgbaImage::from_pixel(4, 3, Rgba([shade, 90, 90, 255]));
            Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(*ms, 1))
        };
        (0..).step_by(8).zip(delays).map(frame).collect()
    }

    /// The same as a GIF file.
    pub(crate) fn gif_file(delays: &[u32]) -> Vec<u8> {
        let mut file = Vec::new();
        let written = GifEncoder::new(&mut file).encode_frames(frames(delays));
        written.expect("a GIF");
        file
    }
}
