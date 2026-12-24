//! How good an edge is, against the drawn person's true outline.

use super::super::frame::I420;
use super::scene::{H, Shot, W};

/// How far from the outline an edge is looked for, in pixels.
const REACH: i32 = 24;
/// Outline this close to the frame's sides isn't judged.
const MARGIN: usize = 32;

/// Sums over the frames of a scene; all but `flicker` in pixels per pixel of outline, or
/// in levels (of 255).
#[derive(Default, Clone, Copy)]
pub(super) struct Score {
    /// How far the edge drawn is from the true one.
    pub(super) off: f64,
    /// How far each place of it is from its neighbours' average: the teeth.
    pub(super) jagged: f64,
    /// Room shown sharp beyond the true edge: the width of the strip let through.
    pub(super) shown: f64,
    /// Person taken away inside the true edge, as a strip.
    pub(super) lost: f64,
    /// Levels the blurred room differs from the room blurred alone, 4 to 40 px outside.
    pub(super) halo: f64,
    /// Levels of colour (chroma) the edge itself is off, over a drawn background.
    pub(super) fringe: f64,
    /// Levels the matte changes from frame to frame at the edge, beyond the true change.
    pub(super) flicker: f64,
}

impl Score {
    pub(super) fn add(&mut self, other: Score) {
        for (a, b) in self.fields().into_iter().zip(other.values()) {
            *a += b;
        }
    }

    pub(super) fn over(mut self, frames: usize) -> Score {
        for a in self.fields() {
            *a /= frames.max(1) as f64;
        }
        self
    }

    pub(super) fn values(&self) -> [f64; 7] {
        [
            self.off,
            self.jagged,
            self.shown,
            self.lost,
            self.halo,
            self.fringe,
            self.flicker,
        ]
    }

    fn fields(&mut self) -> [&mut f64; 7] {
        [
            &mut self.off,
            &mut self.jagged,
            &mut self.shown,
            &mut self.lost,
            &mut self.halo,
            &mut self.fringe,
            &mut self.flicker,
        ]
    }
}

/// What a compositor made of one frame.
pub(super) struct Made<'a> {
    /// The matte it used, worked out from what it gave over a black and a white image.
    pub(super) matte: Vec<f32>,
    pub(super) blurred: &'a I420,
    pub(super) pictured: &'a I420,
}

/// The matte behind two composites of the same frame over luma 16 and luma 235.
pub(super) fn matte_of(black: &I420, white: &I420) -> Vec<f32> {
    black
        .y
        .iter()
        .zip(&white.y)
        .map(|(&b, &w)| 1.0 - (f32::from(w) - f32::from(b)) / 219.0)
        .collect()
}

/// `made` against `shot`. `room` is the room alone, blurred; `image` the drawn
/// background; `before` the frame before and its matte.
pub(super) fn score(
    shot: &Shot,
    made: &Made,
    room: &I420,
    image: &I420,
    before: Option<(&Shot, &[f32])>,
) -> Score {
    let outline = outline(shot);
    let long = outline.len() as f64;
    let offsets = offsets(shot, &made.matte, &outline);
    let mut out = Score {
        off: offsets.iter().map(|o| f64::from(o.abs())).sum::<f64>() / long,
        jagged: jagged(&outline, &offsets),
        ..Score::default()
    };
    let (mut halo, mut outside, mut flicker, mut edge) = (0.0, 0u32, 0.0, 0u32);
    for i in 0..W * H {
        let (matte, d) = (f64::from(made.matte[i]), shot.distance[i]);
        if shot.matte[i] == 0.0 {
            out.shown += matte / long;
        } else if shot.matte[i] == 1.0 {
            out.lost += (1.0 - matte) / long;
        }
        if (4.0..40.0).contains(&d) {
            halo += f64::from(made.blurred.y[i].abs_diff(room.y[i]));
            outside += 1;
        }
        if let (Some((past, was)), true) = (before, d.abs() < REACH as f32) {
            let truly = shot.matte[i] - past.matte[i];
            flicker += f64::from((made.matte[i] - was[i] - truly).abs()) * 255.0;
            edge += 1;
        }
    }
    let (mut fringe, mut chroma) = (0.0, 0u32);
    for i in 0..W * H / 4 {
        let at = (i / (W / 2)) * 2 * W + (i % (W / 2)) * 2;
        if shot.distance[at].abs() < 6.0 {
            for p in 1..3 {
                let (a, b) = (shot.matte[at], 1.0 - shot.matte[at]);
                let truth =
                    f32::from(shot.person.plane(p)[i]) * a + f32::from(image.plane(p)[i]) * b;
                fringe += f64::from((f32::from(made.pictured.plane(p)[i]) - truth).abs());
                chroma += 1;
            }
        }
    }
    out.halo = halo / f64::from(outside.max(1));
    out.fringe = fringe / f64::from(chroma.max(1));
    out.flicker = flicker / f64::from(edge.max(1));
    out
}

/// The pixels the outline runs through.
fn outline(shot: &Shot) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for y in MARGIN..H - MARGIN {
        for x in MARGIN..W - MARGIN {
            if shot.distance[y * W + x].abs() < 0.5 {
                out.push((x, y));
            }
        }
    }
    out
}

/// For each place on the outline, how far out (or in, below zero) the matte passes half.
fn offsets(shot: &Shot, matte: &[f32], outline: &[(usize, usize)]) -> Vec<f32> {
    let d = |x: usize, y: usize| shot.distance[y * W + x];
    let of = |&(x, y): &(usize, usize)| {
        let (gx, gy) = (d(x + 1, y) - d(x - 1, y), d(x, y + 1) - d(x, y - 1));
        let long = gx.hypot(gy).max(1e-3);
        let (nx, ny) = (gx / long, gy / long);
        let at = |step: i32| {
            let px = (x as f32 + nx * step as f32).clamp(0.0, (W - 2) as f32);
            let py = (y as f32 + ny * step as f32).clamp(0.0, (H - 2) as f32);
            let (ix, iy, fx, fy) = (px as usize, py as usize, px.fract(), py.fract());
            let m = |x: usize, y: usize| matte[y * W + x];
            let top = m(ix, iy) * (1.0 - fx) + m(ix + 1, iy) * fx;
            let low = m(ix, iy + 1) * (1.0 - fx) + m(ix + 1, iy + 1) * fx;
            top * (1.0 - fy) + low * fy
        };
        // The nearest crossing from person to room, looking both ways.
        (0..REACH)
            .flat_map(|k| [k, -k - 1])
            .find_map(|k| {
                let (a, b) = (at(k), at(k + 1));
                (a >= 0.5 && b < 0.5).then(|| k as f32 + (a - 0.5) / (a - b))
            })
            .unwrap_or(REACH as f32)
    };
    outline.iter().map(of).collect()
}

/// The mean distance of each offset from the average of those within 10 pixels.
fn jagged(outline: &[(usize, usize)], offsets: &[f32]) -> f64 {
    let mut at = vec![f32::NAN; W * H];
    for (&(x, y), &o) in outline.iter().zip(offsets) {
        at[y * W + x] = o;
    }
    let mut sum = 0.0;
    for (&(x, y), &o) in outline.iter().zip(offsets) {
        let (mut total, mut n) = (0.0, 0.0);
        for ny in y - 10..=y + 10 {
            for near in &at[ny * W + x - 10..=ny * W + x + 10] {
                if !near.is_nan() {
                    total += near;
                    n += 1.0;
                }
            }
        }
        sum += f64::from((o - total / n).abs());
    }
    sum / outline.len() as f64
}
