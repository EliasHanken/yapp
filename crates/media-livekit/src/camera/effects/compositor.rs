//! The compositor (camera plan, "Effects"; docs/research/camera-effects.md).
//!
//! Per frame, with the newest person mask ([`Outline`]):
//! 1. the frame is made four times smaller ([`Small`]), where steps 2 to 4 happen;
//! 2. the mask is moved to where the person is by now, and mixed with the last one so it
//!    doesn't flicker ([`Carrier`]); one made of this very frame is taken as it is;
//! 3. it is fitted to the picture's own edges, which gives how much of every pixel of the
//!    frame is person ([`Matte`]);
//! 4. the background is either the room, blurred without the person in it
//!    ([`BlurredRoom`]), or a prepared image of the frame's size;
//! 5. out = background + (frame − background) × person.
//!
//! [`Compositor::fully`] is the background alone: what goes out without a fresh mask.
//! I420 throughout. Plain Rust, one thread, nothing allocated per frame.

use yapp_client_core::call::BlurStrength;

use super::blur::BlurredRoom;
use super::carry::Carrier;
use super::frame::I420;
use super::masks::Outline;
use super::matte::Matte;
use super::model::{MASK_H, MASK_W};
use super::scale::{RowCache, Small, Upscale};

/// How the background is replaced.
pub(crate) enum Background<'a> {
    /// The frame, blurred in three passes. `radius` is the box radius at quarter size (so
    /// about 4× that in frame pixels) on a 720-line frame; other sizes scale it, so the
    /// picture is as blurred whatever size it's sent at.
    Blur { radius: usize },
    /// A prepared image, the frame's size.
    Image(&'a I420),
}

/// Strong blur, as a box radius at quarter size.
pub(crate) const STRONG: usize = 10;

/// `strength` as a box radius at quarter size: 3 for light, [`STRONG`], 20 at the most.
pub(crate) fn radius(strength: BlurStrength) -> usize {
    usize::from(strength.get()).div_ceil(5)
}

/// `radius` (given for 720 lines) for a frame of `lines`, never less than its share.
fn scaled(radius: usize, lines: usize) -> usize {
    (radius * lines).div_ceil(720).max(1)
}

/// Reusable buffers and tables: made once per frame size, nothing allocated per frame.
pub(crate) struct Compositor {
    w: usize,
    h: usize,
    /// The frame being worked on, or the last one.
    small: Small,
    carrier: Carrier,
    matte: Matte,
    room: BlurredRoom,
    /// The blurred room's way back up, for light and for colour.
    up: [Upscale; 2],
    room_rows: [RowCache<u16>; 3],
    room_row: Vec<u8>,
    /// How much of each pixel is person, for two rows of light and their row of colour.
    light: [Vec<u8>; 2],
    colour: Vec<u8>,
}

impl Compositor {
    /// For frames of `w`×`h`, both multiples of 8 ([`I420::copy_from`] crops to them).
    pub(crate) fn new(w: usize, h: usize) -> Self {
        assert!(
            w.is_multiple_of(8) && h.is_multiple_of(8) && w > 0 && h > 0,
            "frame sizes here are multiples of 8"
        );
        let small = Small::new(w, h);
        let (sw, sh) = (small.w, small.h);
        let carrier = Carrier::new(sw, sh);
        Self {
            w,
            h,
            matte: Matte::new(sw, sh, carrier.across),
            carrier,
            room: BlurredRoom::new(sw, sh),
            up: [Upscale::new(sh, h), Upscale::new(sh, h / 2)],
            small,
            room_rows: [w, w / 2, w / 2].map(RowCache::new),
            room_row: vec![0; w],
            light: [vec![0; w], vec![0; w]],
            colour: vec![0; w / 2],
        }
    }

    /// The frame size this was made for.
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    /// The model was handed the frame just worked on: the next new mask is of it.
    pub(crate) fn asked(&mut self) {
        self.carrier.asked(&self.small.y);
    }

    /// Composites `frame` into `out` with `mask`, the newest, of a frame before this one.
    pub(crate) fn composite(
        &mut self,
        frame: &I420,
        mask: &Outline,
        background: &Background,
        out: &mut I420,
    ) {
        self.small.copy_from(frame);
        let (mask, blocks) = self.carrier.carry(&self.small.y, mask);
        self.matte.fit(&self.small, mask, blocks);
        self.put_together(frame, background, out);
    }

    /// The same with `frame`'s own mask.
    pub(crate) fn composite_own(
        &mut self,
        frame: &I420,
        mask: &Outline,
        background: &Background,
        out: &mut I420,
    ) {
        self.small.copy_from(frame);
        let (mask, blocks) = self.carrier.own(&self.small.y, mask);
        self.matte.fit(&self.small, mask, blocks);
        self.put_together(frame, background, out);
    }

    /// The person as the matte has them, before the background.
    fn put_together(&mut self, frame: &I420, background: &Background, out: &mut I420) {
        assert_eq!((frame.width, frame.height), (self.w, self.h));
        assert_eq!((out.width, out.height), (self.w, self.h));
        if let Background::Blur { radius } = *background {
            let person = self.matte.at_small_size(&self.small);
            self.room
                .blur(&self.small, scaled(radius, self.h), |i| person[i]);
        }
        self.room_rows.iter_mut().for_each(RowCache::reset);
        for pair in 0..self.h / 2 {
            let [first, second] = &mut self.light;
            self.matte
                .rows(frame, pair, [&mut *first, &mut *second], &mut self.colour);
            for (p, y, person) in [
                (0, 2 * pair, &self.light[0]),
                (0, 2 * pair + 1, &self.light[1]),
                (1, pair, &self.colour),
                (2, pair, &self.colour),
            ] {
                let width = person.len();
                let behind: &[u8] = match background {
                    Background::Image(image) => &image.plane(p)[y * width..][..width],
                    Background::Blur { .. } => {
                        let row = &mut self.room_row[..width];
                        room_row(&self.room, &self.up, &mut self.room_rows[p], p, y, row);
                        row
                    }
                };
                let from = &frame.plane(p)[y * width..][..width];
                blend(
                    from,
                    behind,
                    person,
                    &mut out.plane_mut(p)[y * width..][..width],
                );
            }
        }
    }

    /// The background alone, nothing of the frame kept: the whole frame blurred, or the
    /// image. What goes out when there's no fresh mask. The next mask starts afresh,
    /// not mixed with one from before.
    pub(crate) fn fully(&mut self, frame: &I420, background: &Background, out: &mut I420) {
        assert_eq!((frame.width, frame.height), (self.w, self.h));
        assert_eq!((out.width, out.height), (self.w, self.h));
        self.carrier.start_over();
        self.small.copy_from(frame);
        match *background {
            Background::Image(image) => {
                out.y.copy_from_slice(&image.y);
                out.u.copy_from_slice(&image.u);
                out.v.copy_from_slice(&image.v);
            }
            Background::Blur { radius } => {
                self.room.blur(&self.small, scaled(radius, self.h), |_| 0);
                self.room_rows.iter_mut().for_each(RowCache::reset);
                for (p, width) in [(0, self.w), (1, self.w / 2), (2, self.w / 2)] {
                    let cache = &mut self.room_rows[p];
                    for (y, row) in out.plane_mut(p).chunks_exact_mut(width).enumerate() {
                        room_row(&self.room, &self.up, cache, p, y, row);
                    }
                }
            }
        }
    }
}

/// Row `y` of the blurred room's plane `p`, at the frame's size.
fn room_row(
    room: &BlurredRoom,
    up: &[Upscale; 2],
    cache: &mut RowCache<u16>,
    p: usize,
    y: usize,
    out: &mut [u8],
) {
    up[p.min(1)].row(&room.planes[p], room.w, y, cache, out);
}

/// out = bg + (fg − bg) × alpha / 255, rounded.
#[inline]
fn blend(fg: &[u8], bg: &[u8], alpha: &[u8], out: &mut [u8]) {
    for (((o, &f), &b), &a) in out.iter_mut().zip(fg).zip(bg).zip(alpha) {
        let a = u32::from(a);
        // (f*a + b*(255-a)) / 255 via the usual +128, *257 >> 16 trick.
        let v = u32::from(f) * a + u32::from(b) * (255 - a) + 128;
        *o = ((v + (v >> 8)) >> 8) as u8;
    }
}

/// The model's input from a frame: `MASK_W`×`MASK_H` RGB as floats in 0..=1 (BT.601
/// limited range), nearest sample per output pixel. What the capture thread hands the
/// mask thread.
pub(crate) fn model_input(frame: &I420, out: &mut [f32]) {
    assert_eq!(out.len(), MASK_W * MASK_H * 3);
    let (w, h) = (frame.width, frame.height);
    for my in 0..MASK_H {
        let y = (my * h + h / 2) / MASK_H;
        let (luma, cy) = (&frame.y[y * w..][..w], y / 2);
        let (u, v) = (
            &frame.u[cy * (w / 2)..][..w / 2],
            &frame.v[cy * (w / 2)..][..w / 2],
        );
        for (mx, px) in out[my * MASK_W * 3..][..MASK_W * 3]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .enumerate()
        {
            let x = (mx * w + w / 2) / MASK_W;
            let c = 1.164 * (f32::from(luma[x]) - 16.0);
            let d = f32::from(u[x / 2]) - 128.0;
            let e = f32::from(v[x / 2]) - 128.0;
            px[0] = ((c + 1.596 * e) / 255.0).clamp(0.0, 1.0);
            px[1] = ((c - 0.392 * d - 0.813 * e) / 255.0).clamp(0.0, 1.0);
            px[2] = ((c + 2.017 * d) / 255.0).clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(w: usize, h: usize, seed: u32) -> I420 {
        let mut f = I420::new(w, h);
        f.fill_pattern(seed);
        f
    }

    fn all(of: u8) -> Outline {
        Outline::new(MASK_W, MASK_H, vec![of; MASK_W * MASK_H])
    }

    #[test]
    fn all_person_is_the_frame() {
        let frame = noisy(320, 176, 1);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(
            &frame,
            &all(255),
            &Background::Blur { radius: STRONG },
            &mut out,
        );
        assert_eq!(out, frame);
    }

    #[test]
    fn all_background_is_the_image() {
        let frame = noisy(320, 176, 1);
        let image = noisy(320, 176, 9);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(&frame, &all(0), &Background::Image(&image), &mut out);
        assert_eq!(out, image);
    }

    #[test]
    fn all_background_blurred_is_smoother_than_the_frame() {
        let frame = noisy(320, 176, 1);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(
            &frame,
            &all(0),
            &Background::Blur { radius: STRONG },
            &mut out,
        );
        let roughness = |p: &[u8]| {
            p.windows(2)
                .map(|w| w[0].abs_diff(w[1]) as u64)
                .sum::<u64>()
        };
        assert!(roughness(&out.y) * 4 < roughness(&frame.y));
        // The mean brightness survives the blur (within rounding).
        let mean = |p: &[u8]| p.iter().map(|&v| v as u64).sum::<u64>() / p.len() as u64;
        assert!(mean(&out.y).abs_diff(mean(&frame.y)) <= 2);
    }

    /// The contrast left of upright bars, a sixteenth of the width each, once fully
    /// blurred at `w`×`h`.
    fn bars_left(w: usize, h: usize, radius: usize) -> u8 {
        let mut frame = I420::new(w, h);
        for (n, px) in frame.y.iter_mut().enumerate() {
            *px = if ((n % w) * 16 / w).is_multiple_of(2) {
                40
            } else {
                210
            };
        }
        let mut out = I420::new(w, h);
        Compositor::new(w, h).fully(&frame, &Background::Blur { radius }, &mut out);
        // Away from the edges, which are clamped.
        let middle = &out.y[h / 2 * w..][w / 4..w * 3 / 4];
        middle.iter().max().unwrap() - middle.iter().min().unwrap()
    }

    #[test]
    fn a_blur_is_as_strong_at_every_size_sent() {
        let light = radius(BlurStrength::LIGHT);
        let most = radius(BlurStrength::MOST);
        assert_eq!((light, radius(BlurStrength::STRONG), most), (3, STRONG, 20));
        for radius in [light, STRONG, most] {
            let (large, small) = (bars_left(1280, 720, radius), bars_left(640, 352, radius));
            assert!(
                large.abs_diff(small) <= 24,
                "radius {radius}: {large} left at 720p, {small} at 360p"
            );
        }
        // Strong leaves next to nothing of bars that a light blur still shows.
        assert!(bars_left(1280, 720, STRONG) <= 60);
        assert!(bars_left(1280, 720, light) >= 100);
    }

    #[test]
    fn the_mask_settles_over_frames() {
        let frame = noisy(320, 176, 1);
        let image = I420::new(320, 176);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(&frame, &all(0), &Background::Image(&image), &mut out);
        // A person appears: not all at once, but within a handful of frames.
        c.composite(&frame, &all(255), &Background::Image(&image), &mut out);
        assert_ne!(out, frame);
        for _ in 0..8 {
            c.composite(&frame, &all(255), &Background::Image(&image), &mut out);
        }
        assert_eq!(out, frame);
    }

    /// Half of `w`×`h` lit like a face, half like a wall, the edge at `edge`.
    fn halves(w: usize, h: usize, edge: usize, wall: u8) -> I420 {
        let mut frame = I420::new(w, h);
        for (i, y) in frame.y.iter_mut().enumerate() {
            *y = if i % w < edge { 160 } else { wall };
        }
        frame
    }

    /// A mask of the left half of 320 pixels, up to `edge` with teeth two mask pixels deep.
    fn toothed(edge: usize) -> Outline {
        let edge = edge * MASK_W / 320;
        let pixels = (0..MASK_W * MASK_H)
            .map(|i| {
                let tooth = if (i / MASK_W / 3).is_multiple_of(2) {
                    2
                } else {
                    0
                };
                if i % MASK_W < edge + tooth { 255 } else { 0 }
            })
            .collect();
        Outline::new(MASK_W, MASK_H, pixels)
    }

    /// Composited over black: how far each row's person reaches.
    fn reaches(frame: &I420, mask: &Outline) -> Vec<usize> {
        let (w, h) = (frame.width, frame.height);
        let (image, mut out) = (I420::new(w, h), I420::new(w, h));
        Compositor::new(w, h).composite(frame, mask, &Background::Image(&image), &mut out);
        out.y
            .chunks_exact(w)
            .zip(frame.y.chunks_exact(w))
            .map(|(out, frame)| {
                let kept = |(o, f): (&u8, &u8)| i32::from(*o) - 16 > (i32::from(*f) - 16) / 2;
                out.iter().zip(frame).rposition(kept).map_or(0, |x| x + 1)
            })
            .collect()
    }

    #[test]
    fn the_edge_follows_the_picture_not_the_masks_teeth() {
        // The mask is a few pixels off, and toothed.
        let reaches = reaches(&halves(320, 176, 160, 60), &toothed(164));
        assert!(reaches.iter().all(|x| x.abs_diff(160) <= 1), "{reaches:?}");
    }

    #[test]
    fn without_an_edge_in_the_picture_the_masks_teeth_are_smoothed() {
        let reaches = reaches(&halves(320, 176, 160, 160), &toothed(160));
        let middle = &reaches[40..136];
        let teeth = middle.iter().max().unwrap() - middle.iter().min().unwrap();
        assert!(teeth <= 1, "{middle:?}");
    }

    /// "When in doubt a pixel is room": a busy room beside the person stays all hidden.
    #[test]
    fn nothing_of_the_room_shows_away_from_the_masks_edge() {
        let (frame, image) = (noisy(320, 176, 1), noisy(320, 176, 9));
        let width = frame.width;
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(&frame, &toothed(160), &Background::Image(&image), &mut out);
        for (out, image) in out.y.chunks_exact(width).zip(image.y.chunks_exact(width)) {
            assert_eq!(out[232..], image[232..]);
        }
    }

    #[test]
    fn the_smallest_pictures_are_composited_too() {
        let small = [
            (8, 8),
            (64, 8),
            (8, 64),
            (72, 40),
            (64, 72),
            (72, 64),
            (72, 88),
        ];
        for (w, h) in small {
            let mut out = I420::new(w, h);
            let mut c = Compositor::new(w, h);
            // Each frame another, so where things went is looked for.
            for (seed, edge) in [(1, 100), (40, 100), (80, 200), (3, 200)] {
                let look = Background::Blur { radius: STRONG };
                c.composite(&noisy(w, h, seed), &toothed(edge), &look, &mut out);
                c.asked();
            }
        }
    }
}
