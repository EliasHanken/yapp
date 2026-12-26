//! Zoom and pan in the image viewer (#147): how far in an image is, where it sits, and
//! what a wheel, a pinch, a drag or a key does to that. No drawing here, so it can be
//! tested on its own; `image_viewer.rs` draws it.
//!
//! Sizes are in px. A point "on the stage" is measured from the stage's centre: the
//! stage is the room between the viewer's arrows, toolbar and caption.

use yapp_protocol::http::ImageInfo;

use crate::gallery::{SIDE_ROOM, TOP_ROOM, fitted_size};

/// How far past its own pixels an image can be magnified: 4 means one image pixel can
/// cover 4×4 screen pixels.
pub const MOST_MAGNIFIED: f32 = 4.0;
/// One step of the zoom keys and buttons.
pub const KEY_STEP: f32 = 1.25;
/// How far a wheel or trackpad scroll of this many px zooms: twice as far in (or out)
/// per this many px.
const WHEEL_PX_PER_DOUBLING: f32 = 240.0;
/// How far the pointer can move between press and release and still be a click.
pub const CLICK_SLOP: f32 = 4.0;

/// Where an image is drawn on the stage: its size fitted to the window, the stage, and
/// its own size, which bound the zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Its size fitted beside the controls (`gallery::fitted_size`).
    pub fitted: (f32, f32),
    /// The stage's size.
    pub stage: (f32, f32),
    /// Its own size in pixels.
    pub natural: (f32, f32),
}

impl Frame {
    /// The frame for an image of `info`'s size in a `window_w`×`window_h` window.
    pub fn new(info: ImageInfo, window_w: f32, window_h: f32) -> Frame {
        Frame {
            fitted: fitted_size(info, window_w, window_h),
            stage: (
                (window_w - 2.0 * SIDE_ROOM).max(1.0),
                (window_h - 2.0 * TOP_ROOM).max(1.0),
            ),
            natural: (info.width.max(1) as f32, info.height.max(1) as f32),
        }
    }

    /// The zoom (times the fitted size) at which one image pixel is one screen pixel.
    /// 1 for an image that already fits at its own size.
    pub fn actual(&self) -> f32 {
        (self.natural.0 / self.fitted.0).max(1.0)
    }

    /// The most it zooms in, times the fitted size.
    fn most(&self) -> f32 {
        self.actual() * MOST_MAGNIFIED
    }

    /// Where the image is drawn at `zoom`: its left and top edge on the stage (from the
    /// stage's top left, not its centre), and its width and height.
    pub fn placed(&self, zoom: Zoom) -> (f32, f32, f32, f32) {
        let zoom = zoom.within(self);
        let (w, h) = (self.fitted.0 * zoom.scale, self.fitted.1 * zoom.scale);
        let left = (self.stage.0 - w) / 2.0 + zoom.x;
        let top = (self.stage.1 - h) / 2.0 + zoom.y;
        (left, top, w, h)
    }

    /// Whether `at` (from the stage's top left) is on the image drawn at `zoom`.
    pub fn hits_image(&self, zoom: Zoom, at: (f32, f32)) -> bool {
        let (left, top, w, h) = self.placed(zoom);
        (left..=left + w).contains(&at.0) && (top..=top + h).contains(&at.1)
    }

    /// `at` (from the stage's top left), measured from the stage's centre instead.
    pub fn centred(&self, at: (f32, f32)) -> (f32, f32) {
        (at.0 - self.stage.0 / 2.0, at.1 - self.stage.1 / 2.0)
    }
}

/// How far in the viewer is and where the image sits: `scale` times its fitted size,
/// its centre `x`, `y` px from the stage's centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    scale: f32,
    x: f32,
    y: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom::FIT
    }
}

impl Zoom {
    /// Fitted to the window, centred: how every image opens.
    pub const FIT: Zoom = Zoom {
        scale: 1.0,
        x: 0.0,
        y: 0.0,
    };

    /// Whether it's fitted to the window (nothing to pan).
    pub fn is_fitted(&self) -> bool {
        self.scale <= 1.0
    }

    /// Whether it can go further in: not at [`MOST_MAGNIFIED`] yet.
    pub fn can_grow(&self, frame: &Frame) -> bool {
        self.within(frame).scale < frame.most()
    }

    /// Whether it can go back out: not fitted already.
    pub fn can_shrink(&self) -> bool {
        !self.is_fitted()
    }

    /// The zoom, times the fitted size.
    #[cfg(test)]
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// How large it's drawn against its own pixels, as a percentage: "100%" is pixel
    /// for pixel.
    pub fn percent(&self, frame: &Frame) -> String {
        let percent = self.within(frame).scale / frame.actual() * 100.0;
        format!("{}%", percent.round() as i64)
    }

    /// Zoom by `factor` (above 1 goes in), keeping the image point under `at` (from
    /// the stage's centre) where it is. It stops at the fitted size and at
    /// [`MOST_MAGNIFIED`] times its own size. Returns whether anything changed.
    pub fn zoom_by(&mut self, factor: f32, at: (f32, f32), frame: &Frame) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let before = *self;
        let to = (self.scale * factor).clamp(1.0, frame.most());
        let grew = to / self.scale;
        // The image point under `at` was at `at - offset` (scaled); keep it under `at`.
        self.x = at.0 - (at.0 - self.x) * grew;
        self.y = at.1 - (at.1 - self.y) * grew;
        self.scale = to;
        *self = self.within(frame);
        *self != before
    }

    /// Zoom for a wheel or trackpad scroll of `dy` px (up, positive, goes in) with the
    /// pointer at `at` (from the stage's centre).
    pub fn wheel(&mut self, dy: f32, at: (f32, f32), frame: &Frame) -> bool {
        self.zoom_by((dy / WHEEL_PX_PER_DOUBLING).exp2(), at, frame)
    }

    /// Move the image by `dx`, `dy` px, as far as it has room to go: it never leaves a
    /// gap at an edge it's larger than the stage on, and doesn't move where it's
    /// smaller. Returns whether it moved.
    pub fn pan_by(&mut self, dx: f32, dy: f32, frame: &Frame) -> bool {
        let before = *self;
        self.x += dx;
        self.y += dy;
        *self = self.within(frame);
        *self != before
    }

    /// Pixel for pixel, centred on `at` (from the stage's centre), from any zoom.
    pub fn zoom_to_actual(&mut self, at: (f32, f32), frame: &Frame) -> bool {
        self.zoom_by(frame.actual() / self.scale, at, frame)
    }

    /// The 1:1 / fit switch: from fitted to pixel for pixel, centred on `at` (from the
    /// stage's centre), and from any zoom back to fitted. An image that fits at its own
    /// size is already 1:1, so it stays.
    pub fn toggle_actual(&mut self, at: (f32, f32), frame: &Frame) -> bool {
        if self.is_fitted() {
            let to = frame.actual();
            self.zoom_by(to / self.scale, at, frame)
        } else {
            let moved = *self != Zoom::FIT;
            *self = Zoom::FIT;
            moved
        }
    }

    /// This zoom kept inside `frame`'s bounds: the scale between fitted and the most,
    /// the offset no further than the image's overhang on each side.
    fn within(self, frame: &Frame) -> Zoom {
        let scale = self.scale.clamp(1.0, frame.most());
        let room = |fitted: f32, stage: f32| ((fitted * scale - stage) / 2.0).max(0.0);
        let (rx, ry) = (
            room(frame.fitted.0, frame.stage.0),
            room(frame.fitted.1, frame.stage.1),
        );
        Zoom {
            scale,
            x: self.x.clamp(-rx, rx),
            y: self.y.clamp(-ry, ry),
        }
    }
}

/// Whether a press at `from` released at `to` is a click rather than a drag.
pub fn is_click(from: (f32, f32), to: (f32, f32)) -> bool {
    (to.0 - from.0).hypot(to.1 - from.1) <= CLICK_SLOP
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4000×2000 photo in a 1200×800 window: fitted to 1056×528 on a 1056×672 stage.
    fn photo() -> Frame {
        Frame::new(
            ImageInfo {
                width: 4000,
                height: 2000,
            },
            1200.0,
            800.0,
        )
    }

    /// A 320×200 image that fits at its own size.
    fn small() -> Frame {
        Frame::new(
            ImageInfo {
                width: 320,
                height: 200,
            },
            1200.0,
            800.0,
        )
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn an_image_opens_fitted_and_centred_on_the_stage() {
        let f = photo();
        assert_eq!(f.stage, (1056.0, 672.0));
        assert_eq!(f.fitted, (1056.0, 528.0));
        assert_eq!(f.placed(Zoom::FIT), (0.0, 72.0, 1056.0, 528.0));
        assert!(Zoom::FIT.is_fitted());
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_where_it_was() {
        let f = photo();
        let mut z = Zoom::FIT;
        // A point right of and above the centre, on the image.
        let at = (300.0, -100.0);
        let before = f.placed(z);
        let u = (
            (at.0 + f.stage.0 / 2.0 - before.0) / before.2,
            (at.1 + f.stage.1 / 2.0 - before.1) / before.3,
        );
        assert!(z.zoom_by(2.0, at, &f));
        let after = f.placed(z);
        let v = (
            (at.0 + f.stage.0 / 2.0 - after.0) / after.2,
            (at.1 + f.stage.1 / 2.0 - after.1) / after.3,
        );
        assert!(close(u.0, v.0) && close(u.1, v.1), "{u:?} moved to {v:?}");
        assert!(close(after.2, 2.0 * 1056.0));
    }

    #[test]
    fn zoom_stops_at_the_fitted_size_and_at_four_times_its_own_pixels() {
        let f = photo();
        let mut z = Zoom::FIT;
        assert!(
            !z.zoom_by(0.5, (0.0, 0.0), &f),
            "it doesn't go below fitted"
        );
        assert_eq!(z, Zoom::FIT);
        z.zoom_by(1000.0, (0.0, 0.0), &f);
        assert!(close(z.scale(), f.actual() * MOST_MAGNIFIED));
        assert_eq!(z.percent(&f), "400%");
        assert!(!z.zoom_by(2.0, (0.0, 0.0), &f), "nor past the most");
    }

    #[test]
    fn it_can_go_further_only_until_it_stops() {
        for f in [photo(), small()] {
            let mut z = Zoom::FIT;
            assert!(z.can_grow(&f) && !z.can_shrink());
            let mut steps = 0;
            while z.zoom_by(KEY_STEP, (0.0, 0.0), &f) {
                steps += 1;
                assert!(z.can_shrink());
            }
            assert!(!z.can_grow(&f), "at its largest after {steps} steps");
            while z.zoom_by(1.0 / KEY_STEP, (0.0, 0.0), &f) {
                assert!(z.can_grow(&f));
            }
            assert!(!z.can_shrink(), "at its smallest again");
        }
    }

    #[test]
    fn a_small_image_can_still_be_magnified() {
        let f = small();
        assert_eq!(f.actual(), 1.0);
        let mut z = Zoom::FIT;
        assert_eq!(z.percent(&f), "100%");
        assert!(z.zoom_by(KEY_STEP, (0.0, 0.0), &f));
        assert_eq!(z.percent(&f), "125%");
    }

    #[test]
    fn panning_stops_where_an_edge_of_the_image_reaches_the_stage() {
        let f = photo();
        let mut z = Zoom::FIT;
        assert!(!z.pan_by(50.0, 50.0, &f), "a fitted image doesn't move");
        z.zoom_by(2.0, (0.0, 0.0), &f);
        // 2112×1056 on 1056×672: room to move 528 sideways and 192 up or down.
        assert!(z.pan_by(10_000.0, -10_000.0, &f));
        let (left, top, w, h) = f.placed(z);
        assert!(
            close(left, 0.0),
            "the left edge stops at the stage's: {left}"
        );
        assert!(
            close(top + h, f.stage.1),
            "the bottom edge stops at the stage's"
        );
        assert!(close(w, 2112.0));
        assert!(!z.pan_by(1.0, -1.0, &f), "no further");
    }

    #[test]
    fn an_image_narrower_than_the_stage_stays_centred_across_it() {
        // Tall: zoomed in, it overhangs up and down but not sideways.
        let f = Frame::new(
            ImageInfo {
                width: 1000,
                height: 3000,
            },
            1200.0,
            800.0,
        );
        let mut z = Zoom::FIT;
        z.zoom_by(1.5, (0.0, 0.0), &f);
        z.pan_by(300.0, 0.0, &f);
        let (left, _, w, _) = f.placed(z);
        assert!(close(left, (f.stage.0 - w) / 2.0), "still centred: {left}");
    }

    #[test]
    fn the_one_to_one_switch_goes_to_actual_pixels_and_back_to_fit() {
        let f = photo();
        let mut z = Zoom::FIT;
        assert!(z.toggle_actual((0.0, 0.0), &f));
        assert_eq!(z.percent(&f), "100%");
        assert!(close(f.placed(z).2, 4000.0));
        assert!(z.toggle_actual((0.0, 0.0), &f));
        assert_eq!(z, Zoom::FIT);
        // An image already at its own size has nothing to switch to.
        let mut s = Zoom::FIT;
        assert!(!s.toggle_actual((0.0, 0.0), &small()));
    }

    #[test]
    fn one_to_one_works_from_any_zoom_not_only_from_fitted() {
        let f = photo();
        let mut z = Zoom::FIT;
        z.wheel(120.0, (0.0, 0.0), &f);
        assert_ne!(z.percent(&f), "100%");
        assert!(z.zoom_to_actual((0.0, 0.0), &f));
        assert_eq!(z.percent(&f), "100%");
        assert!(!z.zoom_to_actual((0.0, 0.0), &f), "already there");
    }

    #[test]
    fn scrolling_up_zooms_in_and_down_zooms_out() {
        let f = photo();
        let mut z = Zoom::FIT;
        assert!(z.wheel(120.0, (0.0, 0.0), &f));
        let zoomed = z.scale();
        assert!(zoomed > 1.0);
        assert!(z.wheel(-60.0, (0.0, 0.0), &f));
        assert!(z.scale() < zoomed);
    }

    #[test]
    fn a_window_resized_smaller_keeps_a_panned_image_in_bounds() {
        let big = photo();
        let mut z = Zoom::FIT;
        z.zoom_by(2.0, (0.0, 0.0), &big);
        z.pan_by(-10_000.0, 0.0, &big);
        let smaller = Frame::new(
            ImageInfo {
                width: 4000,
                height: 2000,
            },
            900.0,
            700.0,
        );
        let (left, _, w, _) = smaller.placed(z);
        assert!(
            close(left + w, smaller.stage.0),
            "right edge at the stage's"
        );
    }

    #[test]
    fn a_press_hits_the_image_only_inside_it() {
        let f = photo();
        // Fitted, the image leaves 72 px above and below it.
        assert!(f.hits_image(Zoom::FIT, (500.0, 300.0)));
        assert!(!f.hits_image(Zoom::FIT, (500.0, 20.0)));
        assert!(!f.hits_image(Zoom::FIT, (500.0, 650.0)));
    }

    #[test]
    fn a_small_movement_is_still_a_click() {
        assert!(is_click((10.0, 10.0), (12.0, 13.0)));
        assert!(!is_click((10.0, 10.0), (30.0, 10.0)));
    }
}
