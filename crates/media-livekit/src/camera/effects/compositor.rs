//! The compositor (camera plan, "Effects"; from the spike, docs/research/camera-effects.md).
//!
//! Per frame, with the newest person mask (`MASK_W`×`MASK_H`, 0 = background, 255 = person):
//! 1. the mask is mixed with the previous one over time (so it doesn't flicker);
//! 2. it is scaled up to the frame (bilinear) and its edge softened with a smooth step
//!    over a narrow band (a 256-entry table);
//! 3. the background is either a blurred copy of the frame (scaled down 4×, three box
//!    passes, scaled back up while blending) or a prepared image of the frame's size;
//! 4. out = background + (frame − background) × alpha.
//!
//! [`Compositor::fully`] is the background alone: what goes out without a fresh mask.
//! I420 throughout (one luma plane, two quarter-size chroma planes); chroma uses the mask
//! scaled to its own size. Plain Rust, fixed point, one thread, nothing allocated per
//! frame.

use super::frame::I420;
use super::model::{MASK_H, MASK_W};

/// How the background is replaced.
pub(crate) enum Background<'a> {
    /// The frame, blurred in three passes. `radius` is the box radius at quarter size (so
    /// about 4× that in frame pixels) on a 720-line frame; other sizes scale it, so the
    /// picture is as blurred whatever size it's sent at.
    Blur { radius: usize },
    /// A prepared image, the frame's size.
    Image(&'a I420),
}

/// Light and strong blur, as box radii at quarter size.
pub(crate) const LIGHT: usize = 3;
pub(crate) const STRONG: usize = 10;

/// `radius` (given for 720 lines) for a frame of `lines`, never less than its share.
fn scaled(radius: usize, lines: usize) -> usize {
    (radius * lines).div_ceil(720).max(1)
}

/// How much of the new mask goes into the smoothed one each frame (of 256).
const TEMPORAL_NEW: u32 = 160;
/// The smooth step's band, in mask units (0..=255): below `EDGE_LO` is background, above
/// `EDGE_HI` is person.
const EDGE_LO: f32 = 80.0;
const EDGE_HI: f32 = 176.0;

/// One plane's bilinear scale-up table: for each output column (or row), the first source
/// index and the weight of the next one (0..=256).
struct Taps {
    index: Vec<u32>,
    weight: Vec<u16>,
}

impl Taps {
    /// Pixel-centre aligned, as libyuv's bilinear does.
    fn new(src: usize, dst: usize) -> Self {
        let mut index = Vec::with_capacity(dst);
        let mut weight = Vec::with_capacity(dst);
        let scale = src as f32 / dst as f32;
        for d in 0..dst {
            let s = ((d as f32 + 0.5) * scale - 0.5).clamp(0.0, (src - 1) as f32);
            let i = (s.floor() as usize).min(src.saturating_sub(2));
            let w = ((s - i as f32) * 256.0).round() as u16;
            index.push(i as u32);
            weight.push(w.min(256));
        }
        Self { index, weight }
    }
}

/// A plane-sized scale-up from a small plane: per-row and per-column taps.
struct Upscale {
    cols: Taps,
    rows: Taps,
}

impl Upscale {
    fn new(src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Self {
        Self {
            cols: Taps::new(src_w, dst_w),
            rows: Taps::new(src_h, dst_h),
        }
    }

    /// Output row `y` of `src` (`src_w` wide), scaled up into `out`, as 8-bit values.
    /// Horizontal first, once per source row (kept in `cache`), then vertical per output
    /// row: the vertical step is plain arithmetic over two rows, which vectorises.
    fn row(&self, src: &[u8], src_w: usize, y: usize, cache: &mut RowCache, out: &mut [u8]) {
        let i = self.rows.index[y] as usize;
        let wy = u32::from(self.rows.weight[y]);
        let n = out.len();
        if cache.keys != [i, i + 1] {
            if cache.keys[1] == i {
                cache.rows.swap(0, 1);
            } else {
                self.horizontal(&src[i * src_w..][..src_w], &mut cache.rows[0][..n]);
            }
            self.horizontal(&src[(i + 1) * src_w..][..src_w], &mut cache.rows[1][..n]);
            cache.keys = [i, i + 1];
        }
        let (a, b) = (&cache.rows[0][..n], &cache.rows[1][..n]);
        for ((o, &a), &b) in out.iter_mut().zip(a).zip(b) {
            *o = ((u32::from(a) * (256 - wy) + u32::from(b) * wy + (1 << 15)) >> 16) as u8;
        }
    }

    /// One source row scaled to the output width, 8.8 fixed point (at most 255 × 256).
    fn horizontal(&self, src: &[u8], out: &mut [u16]) {
        for ((o, &x), &wx) in out.iter_mut().zip(&self.cols.index).zip(&self.cols.weight) {
            let x = x as usize;
            let wx = u32::from(wx);
            *o = (u32::from(src[x]) * (256 - wx) + u32::from(src[x + 1]) * wx) as u16;
        }
    }
}

/// The two horizontally scaled source rows an output row lies between.
struct RowCache {
    rows: [Vec<u16>; 2],
    keys: [usize; 2],
}

impl RowCache {
    fn new(width: usize) -> Self {
        Self {
            rows: [vec![0; width], vec![0; width]],
            keys: [usize::MAX; 2],
        }
    }
    fn reset(&mut self) {
        self.keys = [usize::MAX; 2];
    }
}

/// Reusable buffers and tables: made once per frame size, nothing allocated per frame.
pub(crate) struct Compositor {
    w: usize,
    h: usize,
    /// The smoothed mask, 8.8 fixed point.
    smooth: Vec<u16>,
    smooth_u8: Vec<u8>,
    first: bool,
    edge: [u8; 256],
    mask_luma: Upscale,
    mask_chroma: Upscale,
    /// The quarter-size background planes and a blur scratch plane.
    small: [Vec<u8>; 3],
    scratch: Vec<u8>,
    bg_luma: Upscale,
    bg_chroma: Upscale,
    mask_rows: RowCache,
    bg_rows: RowCache,
    alpha_row: Vec<u8>,
    bg_row: Vec<u8>,
}

impl Compositor {
    /// For frames of `w`×`h`, both multiples of 8 ([`I420::copy_from`] crops to them).
    pub(crate) fn new(w: usize, h: usize) -> Self {
        assert!(
            w.is_multiple_of(8) && h.is_multiple_of(8) && w > 0 && h > 0,
            "frame sizes here are multiples of 8"
        );
        let mut edge = [0u8; 256];
        for (i, e) in edge.iter_mut().enumerate() {
            let t = ((i as f32 - EDGE_LO) / (EDGE_HI - EDGE_LO)).clamp(0.0, 1.0);
            *e = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
        }
        let (sw, sh) = (w / 4, h / 4);
        Self {
            w,
            h,
            smooth: vec![0; MASK_W * MASK_H],
            smooth_u8: vec![0; MASK_W * MASK_H],
            first: true,
            edge,
            mask_luma: Upscale::new(MASK_W, MASK_H, w, h),
            mask_chroma: Upscale::new(MASK_W, MASK_H, w / 2, h / 2),
            small: [vec![0; sw * sh], vec![0; sw * sh / 4], vec![0; sw * sh / 4]],
            scratch: vec![0; sw * sh],
            bg_luma: Upscale::new(sw, sh, w, h),
            bg_chroma: Upscale::new(sw / 2, sh / 2, w / 2, h / 2),
            mask_rows: RowCache::new(w),
            bg_rows: RowCache::new(w),
            alpha_row: vec![0; w],
            bg_row: vec![0; w],
        }
    }

    /// The frame size this was made for.
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    /// Composites `frame` into `out` with `mask` (the newest, `MASK_W`×`MASK_H`).
    pub(crate) fn composite(
        &mut self,
        frame: &I420,
        mask: &[u8],
        background: &Background,
        out: &mut I420,
    ) {
        assert_eq!((frame.width, frame.height), (self.w, self.h));
        assert_eq!((out.width, out.height), (self.w, self.h));
        assert_eq!(mask.len(), MASK_W * MASK_H);
        self.mix_mask(mask);

        if let Background::Blur { radius } = *background {
            self.blur_background(frame, radius);
        }
        let image = match background {
            Background::Image(image) => Some(*image),
            Background::Blur { .. } => None,
        };
        let planes = [
            (
                &frame.y,
                &mut out.y,
                self.w,
                self.h,
                &self.mask_luma,
                &self.bg_luma,
                0,
            ),
            (
                &frame.u,
                &mut out.u,
                self.w / 2,
                self.h / 2,
                &self.mask_chroma,
                &self.bg_chroma,
                1,
            ),
            (
                &frame.v,
                &mut out.v,
                self.w / 2,
                self.h / 2,
                &self.mask_chroma,
                &self.bg_chroma,
                2,
            ),
        ];
        for (src, dst, pw, ph, mask_up, bg_up, p) in planes {
            self.mask_rows.reset();
            self.bg_rows.reset();
            for y in 0..ph {
                let alpha = &mut self.alpha_row[..pw];
                mask_up.row(&self.smooth_u8, MASK_W, y, &mut self.mask_rows, alpha);
                for a in alpha.iter_mut() {
                    *a = self.edge[*a as usize];
                }
                let bg: &[u8] = match image {
                    Some(image) => &image.plane(p)[y * pw..][..pw],
                    None => {
                        let small_w = pw / 4;
                        bg_up.row(
                            &self.small[p],
                            small_w,
                            y,
                            &mut self.bg_rows,
                            &mut self.bg_row[..pw],
                        );
                        &self.bg_row[..pw]
                    }
                };
                let fg = &src[y * pw..][..pw];
                let row = &mut dst[y * pw..][..pw];
                blend(fg, bg, alpha, row);
            }
        }
    }

    /// The background alone, nothing of the frame kept: the whole frame blurred, or the
    /// image. What goes out when there's no fresh mask. The next mask starts afresh,
    /// not mixed with one from before.
    pub(crate) fn fully(&mut self, frame: &I420, background: &Background, out: &mut I420) {
        assert_eq!((frame.width, frame.height), (self.w, self.h));
        assert_eq!((out.width, out.height), (self.w, self.h));
        self.first = true;
        match *background {
            Background::Image(image) => {
                out.y.copy_from_slice(&image.y);
                out.u.copy_from_slice(&image.u);
                out.v.copy_from_slice(&image.v);
            }
            Background::Blur { radius } => {
                self.blur_background(frame, radius);
                let planes = [
                    (&mut out.y, self.w, self.h, &self.bg_luma, 0),
                    (&mut out.u, self.w / 2, self.h / 2, &self.bg_chroma, 1),
                    (&mut out.v, self.w / 2, self.h / 2, &self.bg_chroma, 2),
                ];
                for (dst, pw, ph, bg_up, p) in planes {
                    self.bg_rows.reset();
                    for y in 0..ph {
                        let row = &mut dst[y * pw..][..pw];
                        bg_up.row(&self.small[p], pw / 4, y, &mut self.bg_rows, row);
                    }
                }
            }
        }
    }

    fn mix_mask(&mut self, mask: &[u8]) {
        if self.first {
            for (s, &m) in self.smooth.iter_mut().zip(mask) {
                *s = u16::from(m) << 8;
            }
            self.first = false;
        } else {
            for (s, &m) in self.smooth.iter_mut().zip(mask) {
                let new = u32::from(m) << 8;
                *s = ((u32::from(*s) * (256 - TEMPORAL_NEW) + new * TEMPORAL_NEW) >> 8) as u16;
            }
        }
        for (o, &s) in self.smooth_u8.iter_mut().zip(&self.smooth) {
            *o = ((u32::from(s) + 128) >> 8).min(255) as u8;
        }
    }

    /// Quarter-size copies of the frame's planes, each blurred with three box passes.
    fn blur_background(&mut self, frame: &I420, radius: usize) {
        let (w, h) = (self.w, self.h);
        let radius = scaled(radius, h);
        downscale4(&frame.y, w, h, &mut self.small[0]);
        downscale4(&frame.u, w / 2, h / 2, &mut self.small[1]);
        downscale4(&frame.v, w / 2, h / 2, &mut self.small[2]);
        // Chroma at half the luma radius: it is half the resolution.
        let sizes = [
            (w / 4, h / 4, radius),
            (w / 8, h / 8, radius.div_ceil(2)),
            (w / 8, h / 8, radius.div_ceil(2)),
        ];
        for (p, (sw, sh, r)) in sizes.into_iter().enumerate() {
            let scratch = &mut self.scratch[..sw * sh];
            for _ in 0..3 {
                box_rows(&self.small[p], scratch, sw, sh, r);
                box_cols(scratch, &mut self.small[p], sw, sh, r);
            }
        }
    }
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

/// The mean of each 4×4 block.
fn downscale4(src: &[u8], w: usize, h: usize, dst: &mut [u8]) {
    let dw = w / 4;
    let mut sums = vec![0u16; dw];
    for dy in 0..h / 4 {
        sums.iter_mut().for_each(|s| *s = 0);
        for r in 0..4 {
            let row = &src[(dy * 4 + r) * w..][..w];
            for (s, px) in sums.iter_mut().zip(row.as_chunks::<4>().0) {
                *s += u16::from(px[0]) + u16::from(px[1]) + u16::from(px[2]) + u16::from(px[3]);
            }
        }
        for (d, &s) in dst[dy * dw..][..dw].iter_mut().zip(&sums) {
            *d = ((s + 8) >> 4) as u8;
        }
    }
}

/// A horizontal box of radius `r` (edges clamped), running sums.
fn box_rows(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    let at = |row: &[u8], x: isize| u32::from(row[x.clamp(0, w as isize - 1) as usize]);
    for y in 0..h {
        let row = &src[y * w..][..w];
        let out = &mut dst[y * w..][..w];
        let mut sum: u32 = (-(r as isize)..=r as isize).map(|x| at(row, x)).sum();
        for (x, o) in out.iter_mut().enumerate() {
            *o = ((sum + n / 2) / n) as u8;
            let x = x as isize;
            sum += at(row, x + r as isize + 1);
            sum -= at(row, x - r as isize);
        }
    }
}

/// A vertical box of radius `r`, a row of running sums at a time (cache friendly).
fn box_cols(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    let row = |y: isize| &src[y.clamp(0, h as isize - 1) as usize * w..][..w];
    let mut sums = vec![0u32; w];
    for y in -(r as isize)..=r as isize {
        for (s, &v) in sums.iter_mut().zip(row(y)) {
            *s += u32::from(v);
        }
    }
    for y in 0..h {
        for (o, &s) in dst[y * w..][..w].iter_mut().zip(&sums) {
            *o = ((s + n / 2) / n) as u8;
        }
        let (add, sub) = (
            row(y as isize + r as isize + 1),
            row(y as isize - r as isize),
        );
        for ((s, &a), &b) in sums.iter_mut().zip(add).zip(sub) {
            *s = *s + u32::from(a) - u32::from(b);
        }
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

    #[test]
    fn all_person_is_the_frame() {
        let frame = noisy(320, 176, 1);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(
            &frame,
            &[255; MASK_W * MASK_H],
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
        c.composite(
            &frame,
            &[0; MASK_W * MASK_H],
            &Background::Image(&image),
            &mut out,
        );
        assert_eq!(out, image);
    }

    #[test]
    fn all_background_blurred_is_smoother_than_the_frame() {
        let frame = noisy(320, 176, 1);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(
            &frame,
            &[0; MASK_W * MASK_H],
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
        for radius in [LIGHT, STRONG] {
            let (large, small) = (bars_left(1280, 720, radius), bars_left(640, 352, radius));
            assert!(
                large.abs_diff(small) <= 24,
                "radius {radius}: {large} left at 720p, {small} at 360p"
            );
        }
        // Strong leaves next to nothing of bars that a light blur still shows.
        assert!(bars_left(1280, 720, STRONG) <= 60);
        assert!(bars_left(1280, 720, LIGHT) >= 100);
    }

    #[test]
    fn the_mask_settles_over_frames() {
        let frame = noisy(320, 176, 1);
        let image = I420::new(320, 176);
        let mut out = I420::new(320, 176);
        let mut c = Compositor::new(320, 176);
        c.composite(
            &frame,
            &[0; MASK_W * MASK_H],
            &Background::Image(&image),
            &mut out,
        );
        // A person appears: not all at once, but within a handful of frames.
        c.composite(
            &frame,
            &[255; MASK_W * MASK_H],
            &Background::Image(&image),
            &mut out,
        );
        assert_ne!(out, frame);
        for _ in 0..8 {
            c.composite(
                &frame,
                &[255; MASK_W * MASK_H],
                &Background::Image(&image),
                &mut out,
            );
        }
        assert_eq!(out, frame);
    }

    #[test]
    fn box_blur_keeps_a_flat_plane() {
        let src = vec![77u8; 40 * 20];
        let mut a = vec![0u8; 40 * 20];
        let mut b = vec![0u8; 40 * 20];
        box_rows(&src, &mut a, 40, 20, 3);
        box_cols(&a, &mut b, 40, 20, 3);
        assert!(b.iter().all(|&v| v == 77));
    }
}
