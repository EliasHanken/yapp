//! The room, blurred: at a quarter of the frame's size, in three box passes, every pixel
//! weighed by how much of it is room. Without the weights the person's own colours
//! spread into the room round them, as a halo.

use super::scale::{Small, around, rounded, step};

/// A pixel's light, two colours and weight, each times the weight.
type Weighed = [u16; 4];
type Sum = [i32; 4];

pub(super) struct BlurredRoom {
    pub(super) w: usize,
    h: usize,
    pixels: Vec<Weighed>,
    /// A pass's half-way result.
    scratch: Vec<Weighed>,
    /// A row with its ends repeated, as far as a box reaches past them.
    padded: Vec<Weighed>,
    /// The sums of a row's boxes.
    sums: Vec<Sum>,
    /// The result, as planes of the small size.
    pub(super) planes: [Vec<u8>; 3],
}

impl BlurredRoom {
    pub(super) fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            pixels: vec![[0; 4]; w * h],
            scratch: vec![[0; 4]; w * h],
            padded: Vec::new(),
            sums: vec![[0; 4]; w],
            planes: std::array::from_fn(|_| vec![0; w * h]),
        }
    }

    /// Blurs `small`, each pixel weighing what `person` leaves of it (0 = all room). One
    /// that is all person still weighs 1 of 256: far inside them, where there's no room
    /// within reach, that's what the blur is made of.
    pub(super) fn blur(&mut self, small: &Small, radius: usize, person: impl Fn(usize) -> u8) {
        let (pixels, scratch) = (&mut self.pixels, &mut self.scratch);
        for (i, px) in pixels.iter_mut().enumerate() {
            let weight = 256 - u16::from(person(i));
            let [y, u, v] = [small.y[i], small.u[i], small.v[i]].map(|c| u16::from(c) * weight);
            *px = [y, u, v, weight << 7];
        }
        for _ in 0..3 {
            box_rows(pixels, scratch, &mut self.padded, &mut self.sums, radius);
            box_cols(scratch, pixels, &mut self.sums, self.h, radius);
        }
        let [ys, us, vs] = &mut self.planes;
        for (((px, y), u), v) in pixels.iter().zip(ys).zip(us).zip(vs) {
            let by = 128.0 / f32::from(px[3]);
            [*y, *u, *v, _] = px.map(|c| rounded(f32::from(c) * by) as u8);
        }
    }
}

/// `sum` over a window of `1 / share` pixels, as their mean.
fn mean(sum: Sum, share: f32) -> Weighed {
    sum.map(|s| rounded(s as f32 * share) as u16)
}

fn add(sum: Sum, more: Weighed, less: Weighed) -> Sum {
    std::array::from_fn(|k| sum[k] + i32::from(more[k]) - i32::from(less[k]))
}

/// A horizontal box of radius `r` (edges clamped), running sums. In three plain loops, of
/// which only the short one in the middle goes pixel by pixel.
fn box_rows(
    src: &[Weighed],
    dst: &mut [Weighed],
    padded: &mut Vec<Weighed>,
    sums: &mut [Sum],
    r: usize,
) {
    let (w, reach) = (sums.len(), 2 * r + 1);
    let share = 1.0 / reach as f32;
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        padded.clear();
        padded.extend(std::iter::repeat_n(row[0], r));
        padded.extend_from_slice(row);
        padded.extend(std::iter::repeat_n(row[w - 1], r + 1));
        // What each box has more than the one before it, for the next.
        for ((change, &more), &less) in sums.iter_mut().zip(&padded[reach..]).zip(&*padded) {
            *change = add([0; 4], more, less);
        }
        let first = padded[..reach].iter();
        let mut sum = first.fold([0; 4], |sum, &px| add(sum, px, [0; 4]));
        for change in sums.iter_mut() {
            let next = std::array::from_fn(|k| sum[k] + change[k]);
            *change = std::mem::replace(&mut sum, next);
        }
        for (o, &sum) in out.iter_mut().zip(&*sums) {
            *o = mean(sum, share);
        }
    }
}

/// A vertical box of radius `r`, a row of running sums at a time (cache friendly).
fn box_cols(src: &[Weighed], dst: &mut [Weighed], sums: &mut [Sum], h: usize, r: usize) {
    let share = 1.0 / (2 * r + 1) as f32;
    let w = sums.len();
    let row = |y: usize| &src[y * w..][..w];
    sums.fill([0; 4]);
    for y in around(0, r, h) {
        for (sum, &px) in sums.iter_mut().zip(row(y)) {
            *sum = add(*sum, px, [0; 4]);
        }
    }
    for (y, out) in dst.chunks_exact_mut(w).enumerate() {
        let (more, less) = step(y, r, h);
        for (((o, sum), &more), &less) in
            out.iter_mut().zip(&mut *sums).zip(row(more)).zip(row(less))
        {
            *o = mean(*sum, share);
            *sum = add(*sum, more, less);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, y: u8) -> Small {
        let mut small = Small::new(w * 4, h * 4);
        small.y.fill(y);
        small.u.fill(90);
        small.v.fill(150);
        small
    }

    #[test]
    fn a_flat_room_stays_as_it_is() {
        let mut room = BlurredRoom::new(40, 20);
        for person in [0, 128, 255] {
            room.blur(&flat(40, 20, 77), 3, |_| person);
            assert!(room.planes[0].iter().all(|&v| v == 77), "{person}");
            assert!(room.planes[1].iter().all(|&v| v == 90));
            assert!(room.planes[2].iter().all(|&v| v == 150));
        }
    }

    #[test]
    fn a_bright_person_leaves_no_halo_in_a_dark_room() {
        let mut small = flat(40, 20, 30);
        let person = |i: usize| (15..25).contains(&(i % 40));
        for (i, y) in small.y.iter_mut().enumerate() {
            if person(i) {
                *y = 230;
            }
        }
        let mut room = BlurredRoom::new(40, 20);
        room.blur(&small, 3, |i| if person(i) { 255 } else { 0 });
        let beside = room.planes[0][10 * 40 + 14];
        assert!(beside <= 33, "{beside}, in a room of 30");
        // Weighed alike, they spread into it.
        room.blur(&small, 3, |_| 0);
        assert!(room.planes[0][10 * 40 + 14] > 80);
    }
}
