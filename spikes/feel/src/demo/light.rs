//! The light round the field. It lights from one point both ways round, rests without being
//! drawn again, and two bright heads run round in it while there's work.

use gpui::*;

use super::look::{Ink, R, blend, part};
use super::motion::{Pace, Sp, all, plain};
use crate::glow::{edge, on_edge};

const DARK: [u32; 5] = [0x6b7aff, 0x9fd8ff, 0xffffff, 0xffbda8, 0xd79bff];
const LIGHT: [u32; 5] = [0x4656ff, 0x28a8ff, 0x8c6bff, 0xff805c, 0xcc4dff];

/// Laps a second of the two heads.
const LAPS: f32 = 0.42;

pub struct Light {
    lit: Sp,
    runs: Sp,
    at: f32,
}

impl Light {
    pub fn new() -> Light {
        Light {
            lit: Sp::part(0.0),
            runs: Sp::fade(0.0),
            at: 0.0,
        }
    }

    pub fn set(&mut self, on: bool, runs: bool) {
        self.lit
            .go(on as u8 as f32, plain(if on { 0.95 } else { 0.32 }));
        self.runs.go((on && runs) as u8 as f32, plain(0.6));
    }

    /// Whether it changes: by a spring, and by running round.
    pub fn tick(&mut self, time: f32, pace: Pace) -> (bool, bool) {
        let moves = all([&mut self.lit, &mut self.runs], time, pace);
        let runs = self.runs.v > 0.004 && !pace.less;
        if runs {
            self.at = (self.at + time * LAPS * self.runs.v).fract();
        }
        (moves, runs)
    }

    /// Under the field at `at`; `from` is the point on its edge, in px along it, it lights from.
    pub fn paint(
        &self,
        (at, round): (R, f32),
        from: f32,
        ink: Ink,
        strong: f32,
    ) -> impl FnOnce(Point<Pixels>, &mut Window, &mut App) + use<> {
        let (lit, runs, head) = (self.lit.v.clamp(0.0, 1.2), self.runs.v, self.at);
        move |corner, window, _| {
            if lit < 0.004 {
                return;
            }
            let b = at.bounds(corner);
            let long = edge(b, round);
            let tint = |s: f32| {
                let s = s.rem_euclid(1.0) * 5.0;
                let (i, t) = (s as usize % 5, s.fract());
                let pick = |set: [u32; 5]| blend(rgb(set[i]), rgb(set[(i + 1) % 5]), t);
                blend(pick(DARK), pick(LIGHT), ink.light)
            };
            // How bright it is `s` of the way round.
            let bright = |s: f32| {
                let off = (s - from / long).rem_euclid(1.0);
                let way = off.min(1.0 - off) * 2.0;
                let here = part((lit * 1.15 - way) / 0.15);
                let flash = (1.0 - lit).max(0.0).powi(2) * 0.9;
                let run: f32 = [0.0, 0.5]
                    .iter()
                    .map(|half| (-7.5 * (head + half - s).rem_euclid(1.0)).exp())
                    .sum();
                here * (0.42 + flash + runs * (0.85 * run - 0.12))
            };
            let mut blobs = |count: usize, deep: f32, wide: f32, blur: f32, alpha: f32| {
                let (b, round) = (b.dilate(px(-deep)), round - deep);
                let long = edge(b, round);
                for i in 0..count {
                    let s = i as f32 / count as f32;
                    let a = (bright(s) * alpha * strong).min(1.0);
                    if a < 0.004 {
                        continue;
                    }
                    let middle = on_edge(b, round, s * long);
                    let spot = Bounds::centered_at(middle, size(px(wide), px(wide)));
                    let shadow = BoxShadow::new(px(0.0), px(0.0), tint(s + 0.1).opacity(a));
                    window.paint_drop_shadows(
                        spot,
                        Corners::all(px(wide / 2.0)),
                        &[shadow.blur_radius(px(blur))],
                    );
                }
            };
            blobs((long / 24.0) as usize, 0.0, 44.0, 17.0, 0.26);
            // So close, and so far under the field, that they're one even rim.
            blobs((long / 7.0) as usize, 8.0, 18.0, 2.5, 0.7);
        }
    }
}
