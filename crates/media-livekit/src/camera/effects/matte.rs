//! From a coarse mask to an edge that follows the picture's own: a guided filter (He,
//! Sun and Tang, "Guided Image Filtering") on light and colour.
//!
//! Round each small pixel, over a window of [`RADIUS`], the mask is fitted by a line
//! through the picture's own values: how much is person = a·(light, colours) + b. Where the
//! picture has an edge there, the fit has it too, in the same place; where it has none, the
//! fit is the mask's mean, a smooth line instead of teeth. The fits, averaged and scaled
//! up, are then applied to the frame's own pixels.
//!
//! Away from the edge ([`Block`]) nothing is fitted: room is room, whatever is in it.

use super::carry::{BLOCK, Block, PERSON, ROOM};
use super::frame::I420;
use super::scale::{RowCache, SHRINK, Small, Taps, around, step};

/// The window's radius, in small pixels: masks are this far off at times.
const RADIUS: usize = 8;
const WINDOW: f32 = ((2 * RADIUS + 1) * (2 * RADIUS + 1)) as f32;
/// How much light and colour must vary in a window (as variance, in levels²) to count as
/// an edge rather than noise. Colour is quieter than light, and flatter.
const LIGHT_NOISE: f32 = 12.0;
const COLOUR_NOISE: f32 = LIGHT_NOISE * 0.3;
/// The radius fits are averaged over.
const AVERAGED: usize = 2;

/// Sums over a window of the mask (`m`), light and colours, and their products: m, y, u, v,
/// my, mu, mv, yy, yu, yv, uu, uv, vv, and three unused, which make it whole registers.
type Sums = [i32; 16];

/// How much a pixel is person: `[0]`·y + `[1]`·u + `[2]`·v + `[3]`, of 255.
type Fit = [f32; 4];

pub(super) struct Matte {
    w: usize,
    h: usize,
    across: usize,
    blocks: Vec<Block>,
    fits: Vec<Fit>,
    raw: Vec<Fit>,
    columns: Vec<Sums>,
    /// How much of each small pixel is person, no less than its neighbours'.
    small: Vec<u8>,
    small_raw: Vec<u8>,
    cols: Taps,
    rows: Taps,
    stretched: RowCache<Fit>,
}

impl Matte {
    /// At a small size of `w`×`h`, `across` blocks along.
    pub(super) fn new(w: usize, h: usize, across: usize) -> Self {
        Self {
            w,
            h,
            across,
            blocks: Vec::new(),
            fits: vec![[0.0; 4]; w * h],
            raw: vec![[0.0; 4]; w * h],
            columns: vec![[0; 16]; w],
            small: vec![0; w * h],
            small_raw: vec![0; w * h],
            cols: Taps::new(w, 2 * w),
            rows: Taps::new(h, 2 * h),
            stretched: RowCache::new(2 * w),
        }
    }

    /// Fits `mask` to `small`.
    pub(super) fn fit(&mut self, small: &Small, mask: &[f32], blocks: &[Block]) {
        self.blocks.clear();
        self.blocks.extend_from_slice(blocks);
        self.stretched.reset();
        let (w, h) = (self.w, self.h);
        self.columns.fill([0; 16]);
        for y in around(0, RADIUS, h) {
            for (column, more) in self.columns.iter_mut().zip(row(small, mask, y)) {
                add(column, &more);
            }
        }
        for y in 0..h {
            let blocks = &self.blocks[y / BLOCK * self.across..][..self.across];
            let out = &mut self.raw[y * w..][..w];
            for (n, (out, block)) in out.chunks_mut(BLOCK).zip(blocks).enumerate() {
                match block {
                    Block::Room => out.fill([0.0; 4]),
                    Block::Person => out.fill([0.0, 0.0, 0.0, 255.0]),
                    Block::Edge => solve_along(&self.columns, n * BLOCK, out),
                }
            }
            let (more, less) = step(y, RADIUS, h);
            let change = row(small, mask, more).zip(row(small, mask, less));
            for (column, (more, less)) in self.columns.iter_mut().zip(change) {
                add(column, &more);
                take(column, &less);
            }
        }
        self.average();
    }

    /// Averages the fits over their neighbours.
    fn average(&mut self) {
        let (w, h) = (self.w, self.h);
        const SHARE: f32 = 1.0 / (2 * AVERAGED + 1) as f32;
        let mean = |near: [Fit; 2 * AVERAGED + 1]| -> Fit {
            std::array::from_fn(|k| near.iter().map(|fit| fit[k]).sum::<f32>() * SHARE)
        };
        for (row, out) in self.raw.chunks_exact(w).zip(self.fits.chunks_exact_mut(w)) {
            for (x, o) in out.iter_mut().enumerate() {
                let at = |k: usize| row[(x + k).saturating_sub(AVERAGED).min(w - 1)];
                *o = mean(std::array::from_fn(at));
            }
        }
        std::mem::swap(&mut self.fits, &mut self.raw);
        for (y, out) in self.fits.chunks_exact_mut(w).enumerate() {
            let rows: [&[Fit]; 2 * AVERAGED + 1] = std::array::from_fn(|k| {
                let y = (y + k).saturating_sub(AVERAGED).min(h - 1);
                &self.raw[y * w..][..w]
            });
            for (x, o) in out.iter_mut().enumerate() {
                *o = mean(rows.map(|row| row[x]));
            }
        }
    }

    /// How much of each small pixel is person, erring towards the person: what the
    /// blurred room must leave out.
    pub(super) fn at_small_size(&mut self, small: &Small) -> &[u8] {
        let (w, h) = (self.w, self.h);
        for (i, o) in self.small_raw.iter_mut().enumerate() {
            let [y, u, v] = [small.y[i], small.u[i], small.v[i]].map(f32::from);
            let fit = self.fits[i];
            *o = edge(fit[0] * y + fit[1] * u + fit[2] * v + fit[3]);
        }
        // The most of three by three, along and then down.
        for (row, out) in self
            .small_raw
            .chunks_exact(w)
            .zip(self.small.chunks_exact_mut(w))
        {
            out.copy_from_slice(row);
            for (o, &left) in out[1..].iter_mut().zip(row) {
                *o = left.max(*o);
            }
            for (o, &right) in out.iter_mut().zip(&row[1..]) {
                *o = right.max(*o);
            }
        }
        self.small_raw.copy_from_slice(&self.small);
        for (y, out) in self.small.chunks_exact_mut(w).enumerate() {
            for near in [y.saturating_sub(1), (y + 1).min(h - 1)] {
                for (o, &n) in out.iter_mut().zip(&self.small_raw[near * w..][..w]) {
                    *o = n.max(*o);
                }
            }
        }
        &self.small
    }

    /// How much of each pixel is person, for rows `2 * pair` and the one after it of the
    /// frame, and for the row of colour they share. Only blocks with an edge are worked out.
    pub(super) fn rows(
        &mut self,
        frame: &I420,
        pair: usize,
        [first, second]: [&mut [u8]; 2],
        colour: &mut [u8],
    ) {
        /// A block's side in the frame's rows of colour, and in pairs of its pixels.
        const PAIRS: usize = BLOCK * SHRINK / 2;
        let (w, half) = (self.w, frame.width / 2);
        let blocks = &self.blocks[pair / PAIRS * self.across..][..self.across];
        if blocks.contains(&Block::Edge) {
            let row = self.rows.index[pair] as usize;
            self.stretched.around(row, |i, out| {
                stretch(&self.fits[i * w..][..w], &self.cols, out);
            });
        }
        let down = f32::from(self.rows.weight[pair]) / 256.0;
        let [top, low] = self.stretched.kept();
        let (us, vs) = (
            &frame.u[pair * half..][..half],
            &frame.v[pair * half..][..half],
        );
        let ys = |row: usize| &frame.y[(2 * pair + row) * frame.width..][..frame.width];
        let (above, below) = (ys(0).as_chunks::<2>().0, ys(1).as_chunks::<2>().0);
        let (first, second) = (first.as_chunks_mut::<2>().0, second.as_chunks_mut::<2>().0);
        for (n, block) in blocks.iter().enumerate() {
            let at = n * PAIRS..((n + 1) * PAIRS).min(half);
            let all = match block {
                Block::Room => 0,
                Block::Person => 255,
                Block::Edge => {
                    for x in at {
                        let (a, b) = (top[x], low[x]);
                        let fit: Fit = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * down);
                        let rest = fit[1] * f32::from(us[x]) + fit[2] * f32::from(vs[x]) + fit[3];
                        let of = |y: u8| edge(fit[0] * f32::from(y) + rest);
                        (first[x], second[x]) = (above[x].map(of), below[x].map(of));
                        let two = |pair: [u8; 2]| u16::from(pair[0]) + u16::from(pair[1]);
                        colour[x] = ((two(first[x]) + two(second[x]) + 2) / 4) as u8;
                    }
                    continue;
                }
            };
            first[at.clone()].fill([all; 2]);
            second[at.clone()].fill([all; 2]);
            colour[at].fill(all);
        }
    }
}

/// Row `y`'s part of the sums, pixel by pixel.
fn row(small: &Small, mask: &[f32], y: usize) -> impl Iterator<Item = Sums> {
    let at = y * small.w..(y + 1) * small.w;
    let colours = small.u[at.clone()].iter().zip(&small.v[at.clone()]);
    let light = small.y[at.clone()].iter();
    mask[at]
        .iter()
        .zip(light)
        .zip(colours)
        .map(|((&m, &y), (&u, &v))| products(m, y, u, v))
}

/// The fits of the pixels from `start` on along a row, from its `columns`.
fn solve_along(columns: &[Sums], start: usize, out: &mut [Fit]) {
    let mut window = [0; 16];
    for x in around(start, RADIUS, columns.len()) {
        add(&mut window, &columns[x]);
    }
    for (x, o) in (start..).zip(out) {
        *o = solve(&window);
        let (more, less) = step(x, RADIUS, columns.len());
        add(&mut window, &columns[more]);
        take(&mut window, &columns[less]);
    }
}

/// A row of fits, twice as wide.
fn stretch(fits: &[Fit], cols: &Taps, out: &mut [Fit]) {
    for ((o, &x), &along) in out.iter_mut().zip(&cols.index).zip(&cols.weight) {
        let (x, along) = (x as usize, f32::from(along) / 256.0);
        let (a, b) = (fits[x], fits[x + 1]);
        *o = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * along);
    }
}

/// The soft edge: nothing up to [`ROOM`], all from [`PERSON`], a smooth step between. Its
/// middle is above the mask's: a pixel that may be either is room.
#[inline]
fn edge(person: f32) -> u8 {
    let t = ((person - ROOM) * (1.0 / (PERSON - ROOM))).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t) * 255.0 + 0.5) as u8
}

#[inline]
fn add(sums: &mut Sums, more: &Sums) {
    for (s, m) in sums.iter_mut().zip(more) {
        *s += m;
    }
}

#[inline]
fn take(sums: &mut Sums, less: &Sums) {
    for (s, l) in sums.iter_mut().zip(less) {
        *s -= l;
    }
}

/// One pixel's part of [`Sums`]; light and colours less 128, which keeps them small.
#[inline]
fn products(mask: f32, y: u8, u: u8, v: u8) -> Sums {
    let m = (mask + 0.5) as i32;
    let [y, u, v] = [y, u, v].map(|c| i32::from(c) - 128);
    [
        m,
        y,
        u,
        v,
        m * y,
        m * u,
        m * v,
        y * y,
        y * u,
        y * v,
        u * u,
        u * v,
        v * v,
        0,
        0,
        0,
    ]
}

/// The line that fits a window best: least squares, held back where the picture hardly
/// varies.
fn solve(sums: &Sums) -> Fit {
    let of: [f32; 13] = std::array::from_fn(|k| sums[k] as f32 * (1.0 / WINDOW));
    let [m, y, u, v, my, mu, mv, yy, yu, yv, uu, uv, vv] = of;
    let with = [my - m * y, mu - m * u, mv - m * v];
    // The picture's covariance, symmetric, and its inverse by cofactors.
    let (a, b, c) = (yy - y * y + LIGHT_NOISE, yu - y * u, yv - y * v);
    let (d, e) = (uu - u * u + COLOUR_NOISE, uv - u * v);
    let f = vv - v * v + COLOUR_NOISE;
    let (ia, ib, ic) = (d * f - e * e, c * e - b * f, b * e - c * d);
    let (id, ie, inf) = (a * f - c * c, b * c - a * e, a * d - b * b);
    let by = 1.0 / (a * ia + b * ib + c * ic);
    let fit = [[ia, ib, ic], [ib, id, ie], [ic, ie, inf]]
        .map(|row| (row[0] * with[0] + row[1] * with[1] + row[2] * with[2]) * by);
    let rest = m - fit[0] * (y + 128.0) - fit[1] * (u + 128.0) - fit[2] * (v + 128.0);
    [fit[0], fit[1], fit[2], rest]
}
