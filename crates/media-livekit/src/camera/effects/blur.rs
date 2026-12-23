//! The room, blurred: at a quarter of the frame's size, in three box passes, every pixel
//! weighed by how much of it is room. Without the weights the person's own colours
//! spread into the room round them, as a halo.

use super::scale::{Small, around, step};

/// A pixel's light, two colours and weight, each times the weight.
type Weighed = [u16; 4];

pub(super) struct BlurredRoom {
    pub(super) w: usize,
    h: usize,
    pixels: Vec<Weighed>,
    scratch: Vec<Weighed>,
    /// A running sum for each column.
    columns: Vec<[u32; 4]>,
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
            columns: vec![[0; 4]; w],
            planes: std::array::from_fn(|_| vec![0; w * h]),
        }
    }

    /// Blurs `small`, each pixel weighing what `person` leaves of it (0 = all room). One
    /// that is all person still weighs 1 of 256: far inside them, where there's no room
    /// within reach, that's what the blur is made of.
    pub(super) fn blur(&mut self, small: &Small, radius: usize, person: impl Fn(usize) -> u8) {
        for (i, px) in self.pixels.iter_mut().enumerate() {
            let weight = 256 - u16::from(person(i));
            let [y, u, v] = [small.y[i], small.u[i], small.v[i]].map(|c| u16::from(c) * weight);
            *px = [y, u, v, weight << 7];
        }
        for _ in 0..3 {
            box_rows(&self.pixels, &mut self.scratch, self.w, radius);
            box_cols(
                &self.scratch,
                &mut self.pixels,
                &mut self.columns,
                self.h,
                radius,
            );
        }
        let [ys, us, vs] = &mut self.planes;
        for (((px, y), u), v) in self.pixels.iter().zip(ys).zip(us).zip(vs) {
            let by = 128.0 / f32::from(px[3]);
            let of = |c: u16| (f32::from(c) * by + 0.5) as u8;
            (*y, *u, *v) = (of(px[0]), of(px[1]), of(px[2]));
        }
    }
}

/// `sum` over a window of `1 / share` pixels, as their mean.
fn mean(sum: [u32; 4], share: f32) -> Weighed {
    sum.map(|s| (s as f32 * share + 0.5) as u16)
}

fn add(sum: &mut [u32; 4], more: Weighed, less: Weighed) {
    for ((s, more), less) in sum.iter_mut().zip(more).zip(less) {
        *s = *s + u32::from(more) - u32::from(less);
    }
}

/// A horizontal box of radius `r` (edges clamped), running sums.
fn box_rows(src: &[Weighed], dst: &mut [Weighed], w: usize, r: usize) {
    let share = 1.0 / (2 * r + 1) as f32;
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        let mut sum = [0; 4];
        for x in around(0, r, w) {
            add(&mut sum, row[x], [0; 4]);
        }
        for (x, o) in out.iter_mut().enumerate() {
            *o = mean(sum, share);
            let (more, less) = step(x, r, w);
            add(&mut sum, row[more], row[less]);
        }
    }
}

/// A vertical box of radius `r`, a row of running sums at a time (cache friendly).
fn box_cols(src: &[Weighed], dst: &mut [Weighed], sums: &mut [[u32; 4]], h: usize, r: usize) {
    let share = 1.0 / (2 * r + 1) as f32;
    let w = sums.len();
    let row = |y: usize| &src[y * w..][..w];
    sums.fill([0; 4]);
    for y in around(0, r, h) {
        for (sum, &px) in sums.iter_mut().zip(row(y)) {
            add(sum, px, [0; 4]);
        }
    }
    for (y, out) in dst.chunks_exact_mut(w).enumerate() {
        let (more, less) = step(y, r, h);
        for (((o, sum), &more), &less) in
            out.iter_mut().zip(&mut *sums).zip(row(more)).zip(row(less))
        {
            *o = mean(*sum, share);
            add(sum, more, less);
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
