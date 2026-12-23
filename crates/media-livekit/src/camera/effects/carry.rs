//! The mask carried along with the person. A mask is made ten times a second, from a
//! frame that's one to four frames old when it's used; someone who moves has left it by
//! then. So each frame finds where the picture near the mask's edge was in the mask's own
//! frame, and moves the mask by as much.
//!
//! Blocks of [`BLOCK`]² pixels are looked for by their detail (light less the light round
//! about), so a room getting brighter isn't taken for movement. All at the size of
//! [`Small`](super::scale::Small), into which a new mask is scaled once.

use super::model::{MASK_H, MASK_W};
use super::scale::{Taps, around, step};

/// A block's side. The picture compared is twice as wide, so neighbours agree.
pub(super) const BLOCK: usize = 8;
const COMPARED: usize = 2 * BLOCK;
/// How far a block is looked for from where it was expected: at 30 frames a second,
/// people up to about 960 pixels a second at 720p.
const REACH: i32 = 8;
/// The farthest a mask is carried.
const FARTHEST: i32 = 40;
/// A block this alike in place (the sum of its differences) hasn't moved: sensor noise.
const ALIKE: u32 = (COMPARED * COMPARED) as u32;
/// How much better than staying, or than the last place, another must be.
const STAYS: u32 = 128;
const FARTHER: u32 = 2;
/// The radius of what "round about" means for detail.
const ROUND: usize = 4;

/// How much of the newest mask goes into the smoothed one each frame (of 1): little where
/// they nearly agree, so the edge is steady; more the more they differ, so what comes and
/// goes does so within a few frames.
const NEW_LEAST: f32 = 0.25;
const NEW_MOST: f32 = 0.62;

/// What the mask says within a block and those round it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Block {
    Room,
    Person,
    Edge,
}

/// A mask value up to which a pixel is surely room, and from which surely the person.
pub(super) const ROOM: f32 = 96.0;
pub(super) const PERSON: f32 = 184.0;

type Vector = (i32, i32);

pub(super) struct Carrier {
    w: usize,
    h: usize,
    /// Blocks along and down.
    pub(super) across: usize,
    down: usize,
    /// The newest mask as it came, and scaled.
    given: Vec<u8>,
    mask: Vec<f32>,
    cols: Taps,
    rows: Taps,
    /// The detail of the frame last handed to the model, of the mask's, and of this one.
    asked: Vec<u8>,
    /// Asked, and no new mask since.
    waiting: bool,
    from: Vec<u8>,
    now: Vec<u8>,
    sums: Vec<u32>,
    /// Where each block of this frame was in the mask's, and what that was a frame ago.
    moved: Vec<Vector>,
    moved_before: Vec<Vector>,
    /// As found, before neighbours agree.
    found: Vec<Vector>,
    /// The smoothed mask, in place for this frame, and the one before.
    smooth: Vec<f32>,
    smooth_before: Vec<f32>,
    blocks: Vec<Block>,
    /// The same, of each block alone.
    alone: Vec<Block>,
    /// Nothing smoothed yet.
    first: bool,
}

impl Carrier {
    /// At a small size of `w`×`h`.
    pub(super) fn new(w: usize, h: usize) -> Self {
        let (across, down) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
        Self {
            w,
            h,
            across,
            down,
            given: Vec::new(),
            mask: vec![0.0; w * h],
            cols: Taps::new(MASK_W, w),
            rows: Taps::new(MASK_H, h),
            asked: vec![0; w * h],
            waiting: false,
            from: vec![0; w * h],
            now: vec![0; w * h],
            sums: vec![0; w],
            moved: vec![(0, 0); across * down],
            moved_before: vec![(0, 0); across * down],
            found: vec![(0, 0); across * down],
            smooth: vec![0.0; w * h],
            smooth_before: vec![0.0; w * h],
            blocks: vec![Block::Edge; across * down],
            alone: vec![Block::Edge; across * down],
            first: true,
        }
    }

    /// The model was handed the frame with this light: the next new mask is of it.
    pub(super) fn asked(&mut self, light: &[u8]) {
        detail(light, self.w, self.h, &mut self.sums, &mut self.asked);
        self.waiting = true;
    }

    /// Forgets the smoothed mask: the next one is taken as it comes.
    pub(super) fn start_over(&mut self) {
        self.first = true;
        self.given.clear();
    }

    /// The smoothed mask for the frame with this light, `mask` being the newest, and what
    /// it says block by block.
    pub(super) fn carry(&mut self, light: &[u8], mask: &[u8]) -> (&[f32], &[Block]) {
        detail(light, self.w, self.h, &mut self.sums, &mut self.now);
        if self.given != mask {
            self.take(mask);
        } else {
            self.moved_before.copy_from_slice(&self.moved);
        }
        self.track();
        self.mix();
        self.first = false;
        self.sort_blocks();
        (&self.smooth, &self.blocks)
    }

    /// A new mask, of the frame last asked about (of this one, if none was).
    fn take(&mut self, mask: &[u8]) {
        self.given.clear();
        self.given.extend_from_slice(mask);
        for y in 0..self.h {
            let (j, down) = (
                self.rows.index[y] as usize,
                f32::from(self.rows.weight[y]) / 256.0,
            );
            let (top, low) = (
                &mask[j * MASK_W..][..MASK_W],
                &mask[(j + 1) * MASK_W..][..MASK_W],
            );
            for (x, m) in self.mask[y * self.w..][..self.w].iter_mut().enumerate() {
                let (i, along) = (
                    self.cols.index[x] as usize,
                    f32::from(self.cols.weight[x]) / 256.0,
                );
                let of = |row: &[u8]| between(row[i].into(), row[i + 1].into(), along);
                *m = between(of(top), of(low), down);
            }
        }
        let of = if self.waiting { &self.asked } else { &self.now };
        self.from.copy_from_slice(of);
        self.waiting = false;
        // It's a frame old, most often: people go on as they were going.
        for (moved, before) in self.moved.iter_mut().zip(&mut self.moved_before) {
            *moved = (moved.0 - before.0, moved.1 - before.1);
            *before = (0, 0);
        }
        if self.first {
            self.moved.fill((0, 0));
            self.blocks.fill(Block::Edge);
        }
    }

    /// Finds where each block with an edge near it was in the mask's frame.
    fn track(&mut self) {
        for i in 0..self.blocks.len() {
            self.found[i] = match self.blocks[i] {
                Block::Edge => self.find(i % self.across, i / self.across, self.moved[i]),
                _ => (0, 0),
            };
        }
        for i in 0..self.blocks.len() {
            self.moved[i] = self.agreed(i % self.across, i / self.across);
        }
    }

    fn find(&self, bx: usize, by: usize, expected: Vector) -> Vector {
        if self.w < COMPARED || self.h < COMPARED {
            return (0, 0);
        }
        let corner =
            |b: usize, len: usize| (b * BLOCK).saturating_sub(BLOCK / 2).min(len - COMPARED) as i32;
        let (x, y) = (corner(bx, self.w), corner(by, self.h));
        let (right, bottom) = ((self.w - COMPARED) as i32, (self.h - COMPARED) as i32);
        let at = |x: i32, y: i32| y as usize * self.w + x as usize;
        let here = &self.now[at(x, y)..];
        let differ = |v: Vector| {
            let (fx, fy) = (x + v.0, y + v.1);
            let near = v.0.abs() <= FARTHEST && v.1.abs() <= FARTHEST;
            (near && (0..=right).contains(&fx) && (0..=bottom).contains(&fy))
                .then(|| difference(here, &self.from[at(fx, fy)..], self.w))
        };
        let stayed = difference(here, &self.from[at(x, y)..], self.w);
        if stayed <= ALIKE {
            return (0, 0);
        }
        let mut best = (stayed.saturating_sub(STAYS), (0, 0));
        // Every other place first, then those right beside the best.
        let mut look = |middle: Vector, reach: i32, apart: usize| {
            for dy in (-reach..=reach).step_by(apart) {
                for dx in (-reach..=reach).step_by(apart) {
                    let v = (middle.0 + dx, middle.1 + dy);
                    if let Some(d) = differ(v) {
                        let far = (v.0 - expected.0).abs() + (v.1 - expected.1).abs();
                        let cost = d + FARTHER * far.unsigned_abs();
                        if cost < best.0 {
                            best = (cost, v);
                        }
                    }
                }
            }
            best.1
        };
        let near = look(expected, REACH, 2);
        look(near, 1, 1)
    }

    /// Each block moves as the middle one of its neighbours with an edge does: one that
    /// was mistaken is outvoted, and blocks beside the edge go along with it.
    fn agreed(&self, bx: usize, by: usize) -> Vector {
        let (mut xs, mut ys, mut n) = ([0; 9], [0; 9], 0);
        for near in self.around(bx, by) {
            if self.blocks[near] == Block::Edge {
                (xs[n], ys[n]) = self.found[near];
                n += 1;
            }
        }
        if n == 0 {
            return (0, 0);
        }
        xs[..n].sort_unstable();
        ys[..n].sort_unstable();
        (xs[n / 2], ys[n / 2])
    }

    /// Mixes the mask, moved to where the person is now, into the smoothed one, moved on
    /// from the last frame.
    fn mix(&mut self) {
        std::mem::swap(&mut self.smooth, &mut self.smooth_before);
        for by in 0..self.down {
            for bx in 0..self.across {
                let still = self
                    .around(bx, by)
                    .all(|i| self.moved[i] == (0, 0) && self.moved_before[i] == (0, 0));
                for y in by * BLOCK..((by + 1) * BLOCK).min(self.h) {
                    for x in bx * BLOCK..((bx + 1) * BLOCK).min(self.w) {
                        let i = y * self.w + x;
                        let (new, old) = if still {
                            (self.mask[i], self.smooth_before[i])
                        } else {
                            let [mx, my, before_x, before_y] = self.moved_at(x, y);
                            (
                                self.sample(&self.mask, x, y, mx, my),
                                self.sample(
                                    &self.smooth_before,
                                    x,
                                    y,
                                    mx - before_x,
                                    my - before_y,
                                ),
                            )
                        };
                        self.smooth[i] = if self.first {
                            new
                        } else {
                            let differ = (new - old).abs() / 255.0;
                            between(old, new, NEW_LEAST + (NEW_MOST - NEW_LEAST) * differ)
                        };
                    }
                }
            }
        }
    }

    /// How far the picture at `x`, `y` moved since the mask's frame, and had a frame ago:
    /// between the four blocks nearest.
    fn moved_at(&self, x: usize, y: usize) -> [f32; 4] {
        let place = |at: usize, blocks: usize| {
            let at = ((at as f32 + 0.5) / BLOCK as f32 - 0.5).clamp(0.0, (blocks - 1) as f32);
            let first = at as usize;
            (first, (first + 1).min(blocks - 1), at - first as f32)
        };
        let (x0, x1, along) = place(x, self.across);
        let (y0, y1, down) = place(y, self.down);
        let of = |bx: usize, by: usize| {
            let i = by * self.across + bx;
            let (a, b) = (self.moved[i], self.moved_before[i]);
            [a.0, a.1, b.0, b.1].map(|v| v as f32)
        };
        let (a, b, c, d) = (of(x0, y0), of(x1, y0), of(x0, y1), of(x1, y1));
        std::array::from_fn(|k| {
            between(between(a[k], b[k], along), between(c[k], d[k], along), down)
        })
    }

    /// `of` at `x`, `y` moved by `dx`, `dy`, between its pixels.
    fn sample(&self, of: &[f32], x: usize, y: usize, dx: f32, dy: f32) -> f32 {
        let px = (x as f32 + dx).clamp(0.0, (self.w - 1) as f32);
        let py = (y as f32 + dy).clamp(0.0, (self.h - 1) as f32);
        let (i, j) = ((px as usize).min(self.w - 2), (py as usize).min(self.h - 2));
        let row = |j: usize| {
            let row = &of[j * self.w + i..][..2];
            between(row[0], row[1], px - i as f32)
        };
        between(row(j), row(j + 1), py - j as f32)
    }

    /// Sorts the blocks by what the smoothed mask says in and round them.
    fn sort_blocks(&mut self) {
        let one = |bx: usize, by: usize| {
            let (mut least, mut most) = (f32::MAX, f32::MIN);
            for y in by * BLOCK..((by + 1) * BLOCK).min(self.h) {
                let row = &self.smooth[y * self.w..][..self.w];
                for &m in &row[bx * BLOCK..((bx + 1) * BLOCK).min(self.w)] {
                    (least, most) = (least.min(m), most.max(m));
                }
            }
            match (least, most) {
                (_, most) if most < ROOM => Block::Room,
                (least, _) if least > PERSON => Block::Person,
                _ => Block::Edge,
            }
        };
        for (i, alone) in self.alone.iter_mut().enumerate() {
            *alone = one(i % self.across, i / self.across);
        }
        for i in 0..self.blocks.len() {
            let all = self
                .around(i % self.across, i / self.across)
                .all(|near| self.alone[near] == self.alone[i]);
            self.blocks[i] = if all { self.alone[i] } else { Block::Edge };
        }
    }

    /// The block and its neighbours.
    fn around(&self, bx: usize, by: usize) -> impl Iterator<Item = usize> + use<> {
        let (across, down) = (self.across, self.down);
        (by.saturating_sub(1)..(by + 2).min(down)).flat_map(move |y| {
            (bx.saturating_sub(1)..(bx + 2).min(across)).map(move |x| y * across + x)
        })
    }
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The sum of the differences of two blocks, each at the start of its slice of rows `w`
/// wide.
fn difference(a: &[u8], b: &[u8], w: usize) -> u32 {
    let mut sum = 0;
    for row in 0..COMPARED {
        let (a, b) = (&a[row * w..][..COMPARED], &b[row * w..][..COMPARED]);
        let row: u16 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u16::from(a.abs_diff(*b)))
            .sum();
        sum += u32::from(row);
    }
    sum
}

/// Light less the mean light round about, 128 being none.
fn detail(light: &[u8], w: usize, h: usize, sums: &mut [u32], out: &mut [u8]) {
    let row = |y: usize| &light[y * w..][..w];
    sums.fill(0);
    for y in around(0, ROUND, h) {
        for (s, &v) in sums.iter_mut().zip(row(y)) {
            *s += u32::from(v);
        }
    }
    const N: i32 = ((2 * ROUND + 1) * (2 * ROUND + 1)) as i32;
    for (y, out) in out.chunks_exact_mut(w).enumerate() {
        let mut sum: u32 = around(0, ROUND, w).map(|x| sums[x]).sum();
        for (x, (o, &v)) in out.iter_mut().zip(row(y)).enumerate() {
            *o = (i32::from(v) - (sum as i32 + N / 2) / N + 128).clamp(0, 255) as u8;
            let (more, less) = step(x, ROUND, w);
            sum = sum + sums[more] - sums[less];
        }
        let (more, less) = step(y, ROUND, h);
        for ((s, &more), &less) in sums.iter_mut().zip(row(more)).zip(row(less)) {
            *s = *s + u32::from(more) - u32::from(less);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 160;
    const H: usize = 88;

    /// A room of fine patches with a brighter, patched box, its left side at `left`.
    fn light(left: usize, brighter: u8) -> Vec<u8> {
        let patch = |x: usize, y: usize| ((x / 3 * 37 + y / 3 * 91) % 41) as u8;
        (0..W * H)
            .map(|i| match (i % W, i / W) {
                (x, y) if (left..left + 48).contains(&x) && y > 24 => 150 + patch(x - left, y),
                (x, y) => 50 + patch(x, y),
            })
            .map(|v| v + brighter)
            .collect()
    }

    /// The mask of that box.
    fn mask(left: usize) -> Vec<u8> {
        let inside = |x: usize, y: usize| {
            let (x, y) = (x * W / MASK_W, y * H / MASK_H);
            (left..left + 48).contains(&x) && y > 24
        };
        (0..MASK_W * MASK_H)
            .map(|i| {
                if inside(i % MASK_W, i / MASK_W) {
                    255
                } else {
                    0
                }
            })
            .collect()
    }

    /// Where the box begins in a smoothed mask, half way down.
    fn begins(smooth: &[f32]) -> usize {
        smooth[60 * W..][..W]
            .iter()
            .position(|&m| m > 128.0)
            .unwrap()
    }

    #[test]
    fn a_mask_goes_along_with_what_it_masks() {
        let mut carrier = Carrier::new(W, H);
        carrier.asked(&light(40, 0));
        for n in 1..=4 {
            let left = 40 + 6 * n;
            let at = begins(carrier.carry(&light(left, 0), &mask(40)).0);
            assert!(at.abs_diff(left) <= 1, "at {at}, the box at {left}");
        }
    }

    #[test]
    fn a_room_getting_brighter_moves_nothing() {
        let mut carrier = Carrier::new(W, H);
        carrier.asked(&light(40, 0));
        carrier.carry(&light(40, 0), &mask(40));
        let still = carrier.smooth.clone();
        for brighter in [10, 25, 40] {
            assert!(carrier.carry(&light(40, brighter), &mask(40)).0 == still);
        }
    }

    #[test]
    fn a_small_change_settles_slower_than_a_large_one() {
        let after_one = |from: u8, to: u8| {
            let mut carrier = Carrier::new(W, H);
            let light = light(40, 0);
            carrier.carry(&light, &vec![from; MASK_W * MASK_H]);
            let now = carrier.carry(&light, &vec![to; MASK_W * MASK_H]).0[0];
            (now - f32::from(from)) / (f32::from(to) - f32::from(from))
        };
        assert!(after_one(120, 140) < 0.3);
        assert!(after_one(255, 0) > 0.6);
    }
}
