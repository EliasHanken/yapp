//! The mask carried along with the person. A mask is made ten times a second, from a
//! frame that's one to six frames old when it's used; someone who moves has left it by
//! then. So each frame finds where the picture near the mask's edge was in the mask's own
//! frame, and moves the mask by as much.
//!
//! Blocks of [`BLOCK`]² pixels near the mask's edge are looked for by their [`likeness`],
//! which a room getting brighter doesn't change. Those not found again (what's behind
//! someone who moved on wasn't to be seen before) and those away from the edge go along
//! with their neighbours. All at the size of [`Small`](super::scale::Small), into which a
//! new mask is scaled once.

use super::masks::Outline;
use super::scale::{Taps, around, step};

/// A block's side. The picture compared is twice as wide, so neighbours agree.
pub(super) const BLOCK: usize = 8;
const COMPARED: usize = 2 * BLOCK;
/// How far a block is looked for from where it was expected: at 30 frames a second,
/// people up to about 960 pixels a second at 720p.
const REACH: i32 = 8;
/// The farthest a mask is carried.
const FARTHEST: i32 = 64;
/// A block this alike in place (the sum of its differences) hasn't moved: sensor noise.
const ALIKE: u32 = (COMPARED * COMPARED) as u32;
/// A block that differs by more than this everywhere wasn't in the mask's frame. From 8 to
/// 16 times [`ALIKE`] `edge_check` hardly tells the difference.
const FOUND: u32 = 12 * ALIKE;
/// The most a pixel counts for where the room comes out from behind the person: nobody
/// knows what's there.
const HIDDEN: u8 = 12;
/// What says that of a pixel in [`Carrier::behind`].
const UNKNOWN: u8 = 255;
/// How many blocks of the room are asked how far it moved.
const ASKED: usize = 24;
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
    given: Outline,
    mask: Vec<f32>,
    cols: Taps,
    rows: Taps,
    /// The likeness of the frame last handed to the model, of the mask's, and of this one.
    asked: Vec<u8>,
    /// Asked, and no new mask since.
    waiting: bool,
    from: Vec<u8>,
    now: Vec<u8>,
    /// Where the person is in the mask's frame: 255, and 0 for the room.
    person: Vec<u8>,
    /// Where the room as a whole was in the mask's frame, when the model was last handed
    /// one, and in the frame before; `None` where its parts don't agree.
    room: Option<Vector>,
    room_asked: Vector,
    room_step: Vector,
    /// How far each pixel of this frame is from what the room would have there, or
    /// [`UNKNOWN`].
    behind: Vec<u8>,
    sums: Vec<u32>,
    /// Where each block of this frame was in the mask's, and what that was when the model
    /// was last handed a frame, so many frames ago.
    moved: Vec<Vector>,
    moved_asked: Vec<Vector>,
    frames_since: i32,
    /// Where each block of this frame was in the one before.
    step: Vec<Vector>,
    /// `moved` as it is being worked out; `None` where it isn't known (yet).
    found: Vec<Option<Vector>>,
    agreed: Vec<Option<Vector>>,
    /// How far each block along a row of pixels moved, `moved` and `step` together.
    along: Vec<[f32; 4]>,
    /// For each pixel along a row: the two blocks it lies between, and how far.
    between: Vec<(usize, usize, f32)>,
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
            given: Outline::default(),
            mask: vec![0.0; w * h],
            // For a mask of the small size, until one of another comes.
            cols: Taps::new(w, w),
            rows: Taps::new(h, h),
            asked: vec![0; w * h],
            waiting: false,
            from: vec![0; w * h],
            now: vec![0; w * h],
            person: vec![0; w * h],
            room: Some((0, 0)),
            room_asked: (0, 0),
            room_step: (0, 0),
            behind: vec![0; w * h],
            sums: vec![0; w],
            moved: vec![(0, 0); across * down],
            moved_asked: vec![(0, 0); across * down],
            frames_since: 0,
            step: vec![(0, 0); across * down],
            found: vec![None; across * down],
            agreed: vec![None; across * down],
            along: vec![[0.0; 4]; across],
            between: (0..w).map(|x| between_blocks(x, across)).collect(),
            smooth: vec![0.0; w * h],
            smooth_before: vec![0.0; w * h],
            blocks: vec![Block::Edge; across * down],
            alone: vec![Block::Edge; across * down],
            first: true,
        }
    }

    /// The model was handed the last frame, with this light: the next new mask is of it.
    pub(super) fn asked(&mut self, light: &[u8]) {
        likeness(light, self.w, self.h, &mut self.sums, &mut self.asked);
        self.moved_asked.copy_from_slice(&self.moved);
        self.room_asked = self.room.unwrap_or_default();
        self.frames_since = 0;
        self.waiting = true;
    }

    /// Forgets the smoothed mask: the next one is taken as it comes.
    pub(super) fn start_over(&mut self) {
        self.first = true;
        self.given = Outline::default();
    }

    /// The smoothed mask for the frame with this light, `mask` being the newest, and what
    /// it says block by block.
    pub(super) fn carry(&mut self, light: &[u8], mask: &Outline) -> (&[f32], &[Block]) {
        likeness(light, self.w, self.h, &mut self.sums, &mut self.now);
        self.frames_since += 1;
        if self.given != *mask {
            // Places are counted from another frame now: the last step is what this one's
            // is taken to be, as people go on as they were going.
            let of_the_last_frame = self.waiting && self.frames_since == 1;
            self.take(mask);
            self.track();
            if of_the_last_frame && !self.first {
                // Then it's no guess: with a mask for every frame there's nothing else to tell.
                self.step.copy_from_slice(&self.moved);
                self.room_step = self.room.unwrap_or_default();
            }
        } else {
            let room = self.room;
            self.step.copy_from_slice(&self.moved);
            self.track();
            if let (Some(was), Some(is)) = (room, self.room) {
                self.room_step = (is.0 - was.0, is.1 - was.1);
            }
            for (step, now) in self.step.iter_mut().zip(&self.moved) {
                *step = (now.0 - step.0, now.1 - step.1);
            }
        }
        self.mix();
        self.first = false;
        self.sort_blocks();
        (&self.smooth, &self.blocks)
    }

    /// The mask of this very frame, with this light: nothing to move, and nothing older to
    /// mix in. The frames after it go on from here if theirs is late.
    pub(super) fn own(&mut self, light: &[u8], mask: &Outline) -> (&[f32], &[Block]) {
        likeness(light, self.w, self.h, &mut self.sums, &mut self.now);
        self.scale(mask);
        self.from.copy_from_slice(&self.now);
        self.waiting = false;
        self.frames_since = 0;
        // As far as it's known the person stays where they are; whoever doesn't is looked
        // for round that.
        self.moved.fill((0, 0));
        self.step.fill((0, 0));
        (self.room, self.room_step) = (Some((0, 0)), (0, 0));
        self.smooth.copy_from_slice(&self.mask);
        self.first = false;
        self.sort_blocks();
        (&self.smooth, &self.blocks)
    }

    /// Takes `mask` in, at the small size.
    fn scale(&mut self, mask: &Outline) {
        if (self.given.w, self.given.h) != (mask.w, mask.h) {
            self.cols = Taps::new(mask.w, self.w);
            self.rows = Taps::new(mask.h, self.h);
        }
        self.given.clone_from(mask);
        let line = |j: usize| &mask.pixels[j * mask.w..][..mask.w];
        for y in 0..self.h {
            let (j, down) = (
                self.rows.index[y] as usize,
                f32::from(self.rows.weight[y]) / 256.0,
            );
            let (top, low) = (line(j), line(j + 1));
            for (x, m) in self.mask[y * self.w..][..self.w].iter_mut().enumerate() {
                let (i, along) = (
                    self.cols.index[x] as usize,
                    f32::from(self.cols.weight[x]) / 256.0,
                );
                let of = |row: &[u8]| between(row[i].into(), row[i + 1].into(), along);
                *m = between(of(top), of(low), down);
                self.person[y * self.w + x] = if *m > 128.0 { 255 } else { 0 };
            }
        }
    }

    /// A new mask, of the frame last asked about (of this one, if none was).
    fn take(&mut self, mask: &Outline) {
        self.scale(mask);
        let of = if self.waiting { &self.asked } else { &self.now };
        self.from.copy_from_slice(of);
        self.waiting = false;
        for i in 0..self.moved.len() {
            self.moved[i] = self.since_asked(i);
        }
        let (now, then, step) = (
            self.room.unwrap_or_default(),
            self.room_asked,
            self.room_step,
        );
        self.room = Some((now.0 - then.0 + step.0, now.1 - then.1 + step.1));
        if self.first {
            (self.room, self.room_step) = (Some((0, 0)), (0, 0));
            self.step.fill((0, 0));
            self.moved.fill((0, 0));
            self.blocks.fill(Block::Edge);
        }
    }

    /// Where a block of this frame ought to have been when the model was last handed one:
    /// as far back as its steps go, corrected by what was seen since.
    fn since_asked(&self, i: usize) -> Vector {
        let (step, frames) = (self.step[i], self.frames_since - 1);
        let guess = (step.0 * frames, step.1 * frames);
        let then = |at: usize, back: i32, blocks: usize| {
            let back = (back as f32 / BLOCK as f32).round() as i32;
            (at as i32 + back).clamp(0, blocks as i32 - 1) as usize
        };
        let was = then(i / self.across, guess.1, self.down) * self.across
            + then(i % self.across, guess.0, self.across);
        let (now, then) = (self.moved[i], self.moved_asked[was]);
        let seen = (now.0 - then.0, now.1 - then.1);
        let agrees = (seen.0 - guess.0).abs().max((seen.1 - guess.1).abs()) <= REACH;
        let since = if agrees { seen } else { guess };
        (since.0 + step.0, since.1 + step.1)
    }

    /// Finds where each block was in the mask's frame.
    fn track(&mut self) {
        self.room = self.room_moved(self.room.unwrap_or_default());
        self.look_behind();
        for i in 0..self.blocks.len() {
            self.found[i] = match self.blocks[i] {
                Block::Edge => self.find(i % self.across, i / self.across, self.moved[i]),
                Block::Room | Block::Person => None,
            };
        }
        for i in 0..self.blocks.len() {
            self.agreed[i] = self.found[i].map(|own| self.outvoted(i, own));
        }
        // Outwards from the blocks found, as far as a mask is carried.
        for _ in 0..FARTHEST as usize / BLOCK {
            self.found.copy_from_slice(&self.agreed);
            for i in 0..self.blocks.len() {
                self.agreed[i] = self.found[i].or_else(|| self.beside(i));
            }
        }
        for (moved, agreed) in self.moved.iter_mut().zip(&self.agreed) {
            *moved = agreed.unwrap_or((0, 0));
        }
    }

    /// How far the room as a whole moved: what most of its blocks say that can tell. All at
    /// once, as it does when it's the camera that moves. A plain one can't, and needn't.
    fn room_moved(&self, expected: Vector) -> Option<Vector> {
        let of_room = |&i: &usize| self.blocks[i] == Block::Room;
        let rooms = (0..self.blocks.len()).filter(of_room).count();
        let mut said: [Vector; ASKED] = [(0, 0); ASKED];
        let mut n = 0;
        // Spread over the room, those with something to know them by.
        let apart = (rooms / (4 * ASKED)).max(1);
        for i in (0..self.blocks.len()).filter(of_room).step_by(apart) {
            let Some((x, y)) = self.corner(i % self.across, i / self.across) else {
                return Some((0, 0));
            };
            let here = &self.now[y * self.w + x..];
            let beside = (x + 3).min(self.w - COMPARED);
            if difference(here, &self.now[y * self.w + beside..], self.w) < 4 * ALIKE {
                continue;
            }
            let differ = |from: usize, _: u32| difference(here, &self.from[from..], self.w);
            if let Some(v) = self.look_for((x, y), expected, differ) {
                said[n] = v;
                n += 1;
                if n == ASKED {
                    break;
                }
            }
        }
        let said = &said[..n];
        let alike = |a: &Vector| {
            let near = |b: &&Vector| (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1;
            said.iter().filter(near).count()
        };
        match said.iter().max_by_key(|v| alike(v)) {
            Some(most) => (3 * alike(most) >= n).then_some(*most),
            None => Some((0, 0)),
        }
    }

    /// What this frame would look like without the person, as far as that's known.
    fn look_behind(&mut self) {
        self.behind.fill(UNKNOWN);
        let Some((dx, dy)) = self.room else {
            return;
        };
        let w = self.w as i32;
        let (from, to) = ((-dx).clamp(0, w), (w - dx).clamp(0, w));
        for y in 0..self.h as i32 {
            if !(0..self.h as i32).contains(&(y + dy)) || from >= to {
                continue;
            }
            let here = (y * w + from) as usize..(y * w + to) as usize;
            let there = ((y + dy) * w + from + dx) as usize..((y + dy) * w + to + dx) as usize;
            let was = self.from[there.clone()].iter().zip(&self.person[there]);
            let seen = self.behind[here.clone()].iter_mut().zip(&self.now[here]);
            for ((behind, now), (from, person)) in seen.zip(was) {
                *behind = now.abs_diff(*from).min(UNKNOWN - 1) | person;
            }
        }
    }

    /// Where the picture compared for a block begins; `None` in too small a one.
    fn corner(&self, bx: usize, by: usize) -> Option<(usize, usize)> {
        let along = |b: usize, len: usize| {
            let last = len.checked_sub(COMPARED)?;
            Some((b * BLOCK).saturating_sub(BLOCK / 2).min(last))
        };
        Some((along(bx, self.w)?, along(by, self.h)?))
    }

    /// Where the person was who is in this block now. Each place is judged by both: its
    /// person as they were there, and round them the room, which moved its own way. Judged
    /// as one picture, a block with more room than person goes where the room does.
    fn find(&self, bx: usize, by: usize, expected: Vector) -> Option<Vector> {
        let (x, y) = self.corner(bx, by)?;
        let at = y * self.w + x;
        let differ = |from: usize, most: u32| {
            let was = (&self.from[from..], &self.person[from..]);
            layered(&self.now[at..], &self.behind[at..], was, self.w, most)
        };
        self.look_for((x, y), expected, differ)
    }

    /// The place in the mask's frame that differs least from the block at `x`, `y`, as
    /// `differ` says of the pixel it begins at; past a cost, that it's at least that.
    fn look_for(
        &self,
        (x, y): (usize, usize),
        expected: Vector,
        differ: impl Fn(usize, u32) -> u32,
    ) -> Option<Vector> {
        let (x, y) = (x as i32, y as i32);
        let (right, bottom) = ((self.w - COMPARED) as i32, (self.h - COMPARED) as i32);
        let at = |x: i32, y: i32| y as usize * self.w + x as usize;
        let place = |v: Vector, most: u32| {
            let (fx, fy) = (x + v.0, y + v.1);
            let near = v.0.abs() <= FARTHEST && v.1.abs() <= FARTHEST;
            (near && (0..=right).contains(&fx) && (0..=bottom).contains(&fy))
                .then(|| differ(at(fx, fy), most))
        };
        let stayed = differ(at(x, y), u32::MAX);
        if stayed <= ALIKE {
            return Some((0, 0));
        }
        let mut best = (stayed.saturating_sub(STAYS), (0, 0));
        // Every other place first, then those right beside the best.
        let mut look = |middle: Vector, reach: i32, apart: usize| {
            for dy in (-reach..=reach).step_by(apart) {
                for dx in (-reach..=reach).step_by(apart) {
                    let v = (middle.0 + dx, middle.1 + dy);
                    if let Some(d) = place(v, best.0) {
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
        look(near, 1, 1);
        (best.0 <= FOUND).then_some(best.1)
    }

    /// A block's `own` move if two neighbours moved alike, or else the middle one of all
    /// of theirs: alone, it was mistaken.
    fn outvoted(&self, i: usize, own: Vector) -> Vector {
        let (mut xs, mut ys, mut n, mut alike) = ([0; 9], [0; 9], 0, 0);
        for near in self.around(i % self.across, i / self.across) {
            if let Some((x, y)) = self.found[near] {
                (xs[n], ys[n]) = (x, y);
                n += 1;
                alike += u32::from((x - own.0).abs() <= 2 && (y - own.1).abs() <= 2);
            }
        }
        // Itself, and two more.
        if alike >= 3 {
            return own;
        }
        xs[..n].sort_unstable();
        ys[..n].sort_unstable();
        (xs[n / 2], ys[n / 2])
    }

    /// The farthest move of a block's neighbours: what isn't found was hidden by, or is
    /// part of, the one who moves, not the room that stays.
    fn beside(&self, i: usize) -> Option<Vector> {
        self.around(i % self.across, i / self.across)
            .filter_map(|near| self.found[near])
            .max_by_key(|v| v.0.abs() + v.1.abs())
    }

    /// Mixes the mask, moved to where the person is now, into the smoothed one, moved on
    /// from the last frame.
    fn mix(&mut self) {
        std::mem::swap(&mut self.smooth, &mut self.smooth_before);
        for y in 0..self.h {
            self.moves_along(y);
            for bx in 0..self.across {
                let still = self
                    .around(bx, y / BLOCK)
                    .all(|i| self.moved[i] == (0, 0) && self.step[i] == (0, 0));
                for x in bx * BLOCK..((bx + 1) * BLOCK).min(self.w) {
                    let i = y * self.w + x;
                    let (new, old) = if still {
                        (self.mask[i], self.smooth_before[i])
                    } else {
                        let (left, right, part) = self.between[x];
                        let (left, right) = (self.along[left], self.along[right]);
                        let [mx, my, step_x, step_y] =
                            std::array::from_fn(|k| between(left[k], right[k], part));
                        (
                            self.sample(&self.mask, x, y, mx, my),
                            self.sample(&self.smooth_before, x, y, step_x, step_y),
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

    /// How far each block moved since the mask's frame, and since the last one, at the
    /// height of row `y`: between the two rows of blocks nearest.
    fn moves_along(&mut self, y: usize) {
        let (above, below, part) = between_blocks(y, self.down);
        for (bx, along) in self.along.iter_mut().enumerate() {
            let of = |by: usize| {
                let i = by * self.across + bx;
                let (a, b) = (self.moved[i], self.step[i]);
                [a.0, a.1, b.0, b.1].map(|v| v as f32)
            };
            let (a, b) = (of(above), of(below));
            *along = std::array::from_fn(|k| between(a[k], b[k], part));
        }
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

/// Of `blocks` in a line, the two whose middles the pixel `at` lies between, and how far
/// from the first to the second.
fn between_blocks(at: usize, blocks: usize) -> (usize, usize, f32) {
    let at = ((at as f32 + 0.5) / BLOCK as f32 - 0.5).clamp(0.0, (blocks - 1) as f32);
    let first = at as usize;
    (first, (first + 1).min(blocks - 1), at - first as f32)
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

/// The same, `was` being a place in the mask's frame and who is the person there: their
/// pixels against `now`, and `behind` for the rest. Where that's unknown, what was beside
/// them there may do as well: it does on a plain wall. Past `most` it's not worked out.
fn layered(now: &[u8], behind: &[u8], was: (&[u8], &[u8]), w: usize, most: u32) -> u32 {
    let mut sum = 0;
    for row in 0..COMPARED {
        if sum >= most {
            break;
        }
        let of = |a: &[u8]| {
            let mut pixels = [0; COMPARED];
            pixels.copy_from_slice(&a[row * w..][..COMPARED]);
            pixels
        };
        let (now, behind, from, person) = (of(now), of(behind), of(was.0), of(was.1));
        let mut costs = [0u8; COMPARED];
        for x in 0..COMPARED {
            let differs = now[x].abs_diff(from[x]);
            let unknown = differs.min(HIDDEN);
            let room = if behind[x] == UNKNOWN {
                unknown
            } else {
                behind[x]
            };
            costs[x] = if person[x] == 0 { room } else { differs };
        }
        sum += costs.iter().map(|&cost| u32::from(cost)).sum::<u32>();
    }
    sum
}

/// What a block is known again by, 128 being nothing special: its detail, which is light
/// less the mean light round about, and a quarter of how it differs from the whole frame,
/// which tells one flat thing from another.
fn likeness(light: &[u8], w: usize, h: usize, sums: &mut [u32], out: &mut [u8]) {
    let row = |y: usize| &light[y * w..][..w];
    let whole: u32 = light.iter().map(|&v| u32::from(v)).sum();
    let whole = whole as i32 / light.len() as i32;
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
            let (v, near) = (i32::from(v), (sum as i32 + N / 2) / N);
            *o = (128 + v - near + (v - whole) / 4).clamp(0, 255) as u8;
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
    use super::super::model::{MASK_H, MASK_W};
    use super::*;

    const W: usize = 160;
    const H: usize = 88;

    /// A room of fine patches with a brighter, patched box, its left side at `left`.
    fn light(left: usize, brighter: u8) -> Vec<u8> {
        room_off_by(0, left, brighter)
    }

    /// The same with the camera turned: the room, not the box, is `off` further right.
    fn room_off_by(off: usize, left: usize, brighter: u8) -> Vec<u8> {
        // No two places alike: what repeats is found again in the wrong place.
        let patch = |x: usize, y: usize| {
            let v =
                (x as u32 / 3).wrapping_mul(374_761_393) ^ (y as u32 / 3).wrapping_mul(668_265_263);
            ((v ^ (v >> 13)).wrapping_mul(1_274_126_177) >> 16) as u8 % 41
        };
        (0..W * H)
            .map(|i| match (i % W, i / W) {
                (x, y) if (left..left + 48).contains(&x) && y > 24 => 150 + patch(x - left, y),
                (x, y) => 50 + patch(x + 300 - off, y),
            })
            .map(|v| v + brighter)
            .collect()
    }

    /// The mask of that box.
    fn mask(left: usize) -> Outline {
        let inside = |x: usize, y: usize| {
            let (x, y) = (x * W / MASK_W, y * H / MASK_H);
            (left..left + 48).contains(&x) && y > 24
        };
        let pixels = (0..MASK_W * MASK_H)
            .map(|i| {
                if inside(i % MASK_W, i / MASK_W) {
                    255
                } else {
                    0
                }
            })
            .collect();
        Outline::new(MASK_W, MASK_H, pixels)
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

    /// A laptop carried about, a phone in the hand, a train: at the outline there's often
    /// more room than person in a block, and the room is not to take the outline along.
    #[test]
    fn a_room_that_moves_leaves_the_outline_where_the_person_is() {
        for (room, walks, first) in [(3, 0, 45), (6, 0, 45), (6, 2, 45), (6, 0, 42), (5, 0, 47)] {
            let mut carrier = Carrier::new(W, H);
            let shot = |n: usize| room_off_by(room * n, first + walks * n, 0);
            carrier.asked(&shot(0));
            for n in 1..=4 {
                let left = first + walks * n;
                let smooth = carrier.carry(&shot(n), &mask(first)).0;
                let off = (32..H)
                    .map(|y| {
                        let row = &smooth[y * W..][..W];
                        let is = |x: &usize| row[*x] > 128.0;
                        let begins = (0..W).find(is).unwrap_or(W);
                        let ends = (0..W).rfind(is).unwrap_or(0) + 1;
                        begins.abs_diff(left).max(ends.abs_diff(left + 48))
                    })
                    .max()
                    .unwrap();
                assert!(
                    off <= 2,
                    "the room {room} and the box {walks} a frame: off by {off}"
                );
            }
        }
    }

    /// Someone moving on steadily at 6 pixels a frame: a second mask, three frames old, is
    /// 18 behind, more than is looked for from where things were.
    #[test]
    fn a_mask_that_took_several_frames_is_still_put_where_the_person_is() {
        let mut carrier = Carrier::new(W, H);
        let at = |n: usize| 10 + 6 * n;
        carrier.carry(&light(at(0), 0), &mask(at(0)));
        for n in 1..=3 {
            carrier.carry(&light(at(n), 0), &mask(at(0)));
        }
        carrier.asked(&light(at(3), 0));
        for n in 4..=5 {
            carrier.carry(&light(at(n), 0), &mask(at(0)));
        }
        let begins = begins(carrier.carry(&light(at(6), 0), &mask(at(3))).0);
        assert!(
            begins.abs_diff(at(6)) <= 1,
            "at {begins}, the box at {}",
            at(6)
        );
    }

    /// A mask for every frame, there one frame late: what's smoothed goes along too, or the
    /// side someone moves to is half theirs and half the room's.
    #[test]
    fn with_a_mask_for_every_frame_nothing_is_lost_of_who_moves() {
        let mut carrier = Carrier::new(W, H);
        let at = |n: usize| 10 + 6 * n;
        carrier.asked(&light(at(0), 0));
        for n in 1..=8 {
            let now = light(at(n), 0);
            let smooth = carrier.carry(&now, &mask(at(n - 1))).0;
            let inside = &smooth[60 * W..][at(n) + 2..at(n) + 46];
            assert!(inside.iter().all(|&m| m > PERSON), "frame {n}: {inside:?}");
            carrier.asked(&now);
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
            let all = |of| Outline::new(MASK_W, MASK_H, vec![of; MASK_W * MASK_H]);
            carrier.carry(&light, &all(from));
            let now = carrier.carry(&light, &all(to)).0[0];
            (now - f32::from(from)) / (f32::from(to) - f32::from(from))
        };
        assert!(after_one(120, 140) < 0.3);
        assert!(after_one(255, 0) > 0.6);
    }
}
