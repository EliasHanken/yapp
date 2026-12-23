//! Making planes smaller and larger: the frame at a quarter of its size ([`Small`]),
//! which the mask, its motion and the blur are all worked out at, and the way back up
//! ([`Upscale`]).

use std::ops::Range;

use super::frame::I420;

/// How much smaller [`Small`] is than the frame, along each side.
pub(super) const SHRINK: usize = 4;

/// A frame at a quarter of its size, with as much colour as light: every plane is
/// `w`×`h`.
pub(super) struct Small {
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) y: Vec<u8>,
    pub(super) u: Vec<u8>,
    pub(super) v: Vec<u8>,
}

impl Small {
    /// For frames of `w`×`h`.
    pub(super) fn new(w: usize, h: usize) -> Self {
        let (w, h) = (w / SHRINK, h / SHRINK);
        let plane = || vec![0; w * h];
        Self {
            w,
            h,
            y: plane(),
            u: plane(),
            v: plane(),
        }
    }

    pub(super) fn copy_from(&mut self, frame: &I420) {
        shrink::<4>(&frame.y, self.w, &mut self.y);
        shrink::<2>(&frame.u, self.w, &mut self.u);
        shrink::<2>(&frame.v, self.w, &mut self.v);
    }
}

/// The mean of each `N`×`N` block of `src`, `width` of them to a row.
pub(super) fn shrink<const N: usize>(src: &[u8], width: usize, dst: &mut [u8]) {
    let half = (N * N / 2) as u16;
    for (out, rows) in dst
        .chunks_exact_mut(width)
        .zip(src.chunks_exact(width * N * N))
    {
        let mut rows = rows.chunks_exact(width * N);
        let rows: [&[u8]; N] = std::array::from_fn(|_| rows.next().unwrap_or_default());
        for (x, o) in out.iter_mut().enumerate() {
            let mut sum = half;
            for row in rows {
                for &v in &row[x * N..][..N] {
                    sum += u16::from(v);
                }
            }
            *o = (sum / (N * N) as u16) as u8;
        }
    }
}

/// One side's bilinear scale-up table: for each output column (or row), the first source
/// index and the weight of the next one (0..=256).
pub(super) struct Taps {
    pub(super) index: Vec<u32>,
    pub(super) weight: Vec<u16>,
}

impl Taps {
    /// Pixel-centre aligned, as libyuv's bilinear does.
    pub(super) fn new(src: usize, dst: usize) -> Self {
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
pub(super) struct Upscale {
    cols: Taps,
    rows: Taps,
}

impl Upscale {
    pub(super) fn new(src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Self {
        Self {
            cols: Taps::new(src_w, dst_w),
            rows: Taps::new(src_h, dst_h),
        }
    }

    /// Output row `y` of `src` (`src_w` wide), scaled up into `out`, as 8-bit values.
    /// Horizontal first, once per source row (kept in `cache`), then vertical per output
    /// row: the vertical step is plain arithmetic over two rows, which vectorises.
    pub(super) fn row(
        &self,
        src: &[u8],
        src_w: usize,
        y: usize,
        cache: &mut RowCache<u16>,
        out: &mut [u8],
    ) {
        let n = out.len();
        let wy = u32::from(self.rows.weight[y]);
        let [a, b] = cache.around(self.rows.index[y] as usize, |i, row| {
            self.horizontal(&src[i * src_w..][..src_w], &mut row[..n]);
        });
        for ((o, &a), &b) in out.iter_mut().zip(&a[..n]).zip(&b[..n]) {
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
pub(super) struct RowCache<T> {
    rows: [Vec<T>; 2],
    keys: [usize; 2],
}

impl<T: Clone + Default> RowCache<T> {
    pub(super) fn new(width: usize) -> Self {
        Self {
            rows: [vec![T::default(); width], vec![T::default(); width]],
            keys: [usize::MAX; 2],
        }
    }

    pub(super) fn reset(&mut self) {
        self.keys = [usize::MAX; 2];
    }

    /// Source rows `i` and `i + 1` scaled; `scale` makes one that isn't kept yet.
    pub(super) fn around(&mut self, i: usize, scale: impl Fn(usize, &mut [T])) -> [&[T]; 2] {
        if self.keys != [i, i + 1] {
            if self.keys[1] == i {
                self.rows.swap(0, 1);
            } else {
                scale(i, &mut self.rows[0]);
            }
            scale(i + 1, &mut self.rows[1]);
            self.keys = [i, i + 1];
        }
        self.kept()
    }

    /// The two rows last asked for.
    pub(super) fn kept(&self) -> [&[T]; 2] {
        [&self.rows[0], &self.rows[1]]
    }
}

/// The rows (or columns) `r` around `at`, those past the sides repeating the last.
pub(super) fn around(at: usize, r: usize, len: usize) -> impl Iterator<Item = usize> {
    let span: Range<isize> = at as isize - r as isize..(at + r) as isize + 1;
    span.map(move |i| i.clamp(0, len as isize - 1) as usize)
}

/// What a running window of radius `r` gains and loses as it moves on from `at`.
pub(super) fn step(at: usize, r: usize, len: usize) -> (usize, usize) {
    ((at + r + 1).min(len - 1), at.saturating_sub(r))
}
