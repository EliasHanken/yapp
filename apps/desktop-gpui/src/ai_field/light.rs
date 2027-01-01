//! The light round the field that asks an agent. It runs round the edge both ways from where AI
//! was pressed, and then rests, which costs nothing. While the agent is at work two bright
//! places go round in it.
//!
//! It's soft shadows of small dots along the edge, under the field: the same on every system,
//! and round at the corners.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, BoxShadow, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    LayoutId, Pixels, Point, Position, Style, Window, point, px, relative, rgb, size,
};

use crate::in_sight::is_seen;
use crate::motion::{self, Moving};
use crate::wake::{Wake, in_step};

/// Its colours, one after the other round the edge: on a dark ground and on a light one.
const ON_DARK: [u32; 5] = [0x6b7aff, 0x9fd8ff, 0xffffff, 0xffbda8, 0xd79bff];
const ON_LIGHT: [u32; 5] = [0x4656ff, 0x28a8ff, 0x8c6bff, 0xff805c, 0xcc4dff];

/// How often the bright places go round in a second.
const LAPS: f32 = 0.42;
/// A frame while it comes or goes, and while the bright places go round: then it's as often as
/// an agent's ball is drawn, and in the same frames.
const COMES: Duration = Duration::from_micros(16_667);
const RUNS: Duration = Duration::from_micros(33_333);
/// A frame that comes later than this goes on from where they were.
const LATE: f32 = 0.1;
/// How far from the field's left side it comes from: AI is there, at the bottom.
const FROM: f32 = 76.0;

/// Under the field it's the first child beside, and as large as: with corners `round`, on a
/// `dark` ground. It's `lit` while the field asks an agent, and `runs` while that is at work.
pub(crate) fn light(
    id: impl Into<ElementId>,
    round: f32,
    dark: bool,
    lit: bool,
    runs: bool,
) -> Light {
    Light {
        id: id.into(),
        round,
        dark,
        lit,
        runs: lit && runs,
    }
}

/// See [`light`].
pub(crate) struct Light {
    id: ElementId,
    round: f32,
    dark: bool,
    lit: bool,
    runs: bool,
}

/// What's kept of it from one frame to the next.
struct Kept {
    lit: Moving,
    runs: Moving,
    /// Where the first bright place is, from 0 to 1 of the way round; the other is across.
    head: f32,
    at: Instant,
    wake: Wake,
}

fn share(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

impl Kept {
    fn new(light: &Light, now: Instant) -> Self {
        Kept {
            lit: Moving::share(share(light.lit), now),
            runs: Moving::share(share(light.runs), now),
            head: 0.0,
            at: now,
            wake: Wake::default(),
        }
    }

    /// Lets the time go on until `now`. When the next frame is due, if there's one: none at rest.
    fn go_on(&mut self, light: &Light, now: Instant, seen: bool, less: bool) -> Option<Instant> {
        let passed = now.saturating_duration_since(self.at).as_secs_f32();
        self.at = now;
        for (moving, on) in [(&mut self.lit, light.lit), (&mut self.runs, light.runs)] {
            let to = share(on);
            match moving.goal() == to {
                _ if less => moving.stand(to, now),
                true => {}
                false => moving.go(to, if on { motion::LIGHT } else { motion::LEAVING }, now),
            }
        }
        if less {
            return None;
        }
        let runs = self.runs.at(now);
        if seen {
            self.head = (self.head + passed.min(LATE) * LAPS * runs).fract();
        }
        if self.lit.moves(now) || self.runs.moves(now) {
            return Some(in_step(now, COMES));
        }
        (light.runs && seen).then(|| in_step(now, RUNS))
    }
}

impl Element for Light {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            inset: gpui::Edges::all(px(0.0).into()),
            size: size(relative(1.0).into(), relative(1.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let now = cx.background_executor().now();
        let (seen, less) = (is_seen(bounds, window), cx.reduce_motion());
        let shines = window.with_element_state(id, |kept: Option<Kept>, window| {
            let mut kept = kept.unwrap_or_else(|| Kept::new(self, now));
            match kept.go_on(self, now, seen, less) {
                Some(due) => kept.wake.at(due, window, cx),
                None => kept.wake.never(),
            }
            let shines = Shines {
                lit: kept.lit.at(now).clamp(0.0, 1.0),
                runs: kept.runs.at(now).clamp(0.0, 1.0),
                head: kept.head,
                colors: if self.dark { ON_DARK } else { ON_LIGHT },
            };
            (shines, kept)
        });
        if shines.lit > 0.004 {
            shines.paint(Edge::new(bounds, self.round), window);
        }
    }
}

/// The light at one moment.
struct Shines {
    lit: f32,
    runs: f32,
    head: f32,
    colors: [u32; 5],
}

/// Small dots along the edge: how far apart, how deep under it, how wide, how soft and how
/// strong.
struct Dots {
    apart: f32,
    deep: f32,
    /// At least so deep from the left and the right: what lies beside the sheet that the field
    /// is on would cut it off.
    sides: f32,
    wide: f32,
    soft: f32,
    strong: f32,
}

/// What's seen round the field.
const GLOW: Dots = Dots {
    apart: 24.0,
    deep: 0.0,
    sides: 30.0,
    wide: 44.0,
    soft: 17.0,
    strong: 0.26,
};
/// A fine bright line. So close, and so far under the field, that they're one even rim.
const RIM: Dots = Dots {
    apart: 7.0,
    deep: 8.0,
    sides: 8.0,
    wide: 18.0,
    soft: 2.5,
    strong: 0.7,
};

impl Shines {
    /// How bright it is `s` of the way round, if it came from `from`.
    fn bright(&self, s: f32, from: f32) -> f32 {
        let off = (s - from).rem_euclid(1.0);
        let way = off.min(1.0 - off) * 2.0;
        let here = ((self.lit * 1.15 - way) / 0.15).clamp(0.0, 1.0);
        let comes = (1.0 - self.lit).powi(2) * 0.9;
        let heads = [0.0, 0.5].map(|half| (-7.5 * (self.head + half - s).rem_euclid(1.0)).exp());
        let heads: f32 = heads.iter().sum();
        here * (0.42 + comes + self.runs * (0.85 * heads - 0.12))
    }

    fn color(&self, s: f32) -> Hsla {
        let at = s.rem_euclid(1.0) * 5.0;
        let nth = at as usize;
        let [a, b] = [nth, nth + 1].map(|i| rgb(self.colors[i % 5]).into());
        motion::mix(a, b, at.fract())
    }

    fn paint(&self, edge: Edge, window: &mut Window) {
        let from = edge.bottom(FROM) / edge.long();
        for dots in [GLOW, RIM] {
            let under = edge.under(dots.deep);
            let many = (edge.long() / dots.apart) as usize;
            for i in 0..many {
                let s = i as f32 / many as f32;
                let strong = (self.bright(s, from) * dots.strong).min(1.0);
                if strong < 0.004 {
                    continue;
                }
                let side = px(dots.wide);
                let spot = edge.between_sides(under.at(s * under.long()), dots.sides);
                let spot = Bounds::centered_at(spot, size(side, side));
                let color = self.color(s + 0.1).opacity(strong);
                let shadow = BoxShadow::new(px(0.0), px(0.0), color).blur_radius(px(dots.soft));
                window.paint_drop_shadows(spot, Corners::all(side / 2.0), &[shadow]);
            }
        }
    }
}

/// The edge of a box with round corners, from the left end of its top clockwise.
#[derive(Clone, Copy)]
struct Edge {
    around: Bounds<Pixels>,
    round: f32,
}

impl Edge {
    fn new(around: Bounds<Pixels>, round: f32) -> Self {
        let most = f32::from(around.size.width.min(around.size.height)) / 2.0;
        Edge {
            around,
            round: round.clamp(0.1, most.max(0.1)),
        }
    }

    /// The same, `deep` inside.
    fn under(self, deep: f32) -> Self {
        Edge::new(self.around.dilate(px(-deep)), self.round - deep)
    }

    /// `at`, or as near to it as is `deep` from the left and the right.
    fn between_sides(self, at: Point<Pixels>, deep: f32) -> Point<Pixels> {
        let inside = self.around.dilate(px(-deep));
        let right = inside.right().max(inside.left());
        point(at.x.clamp(inside.left(), right), at.y)
    }

    /// Its straight parts, across and down, and one corner.
    fn parts(self) -> [f32; 3] {
        let straight = |side: Pixels| (f32::from(side) - 2.0 * self.round).max(0.0);
        let size = self.around.size;
        let corner = self.round * FRAC_PI_2;
        [straight(size.width), straight(size.height), corner]
    }

    fn long(self) -> f32 {
        let [across, down, corner] = self.parts();
        2.0 * (across + down) + 4.0 * corner
    }

    /// How far round the place is that's `x` from the left on the bottom.
    fn bottom(self, x: f32) -> f32 {
        let [across, down, corner] = self.parts();
        across + down + 2.0 * corner + (across + self.round - x).clamp(0.0, across)
    }

    /// The place `along` the edge.
    fn at(self, along: f32) -> Point<Pixels> {
        let [across, down, corner] = self.parts();
        let r = self.round;
        let (left, top) = (self.around.left().into(), self.around.top().into());
        let (left, top): (f32, f32) = (left, top);
        let (right, bottom) = (left + across + 2.0 * r, top + down + 2.0 * r);
        let turn = |x: f32, y: f32, from: f32, s: f32| {
            let a = from + s / r;
            (x + r * a.cos(), y + r * a.sin())
        };
        let mut s = along.rem_euclid(TAU * r + 2.0 * (across + down));
        let mut within = |part: f32| {
            let is_it = s < part;
            if !is_it {
                s -= part;
            }
            is_it.then_some(s)
        };
        let (x, y) = if let Some(s) = within(across) {
            (left + r + s, top)
        } else if let Some(s) = within(corner) {
            turn(right - r, top + r, -FRAC_PI_2, s)
        } else if let Some(s) = within(down) {
            (right, top + r + s)
        } else if let Some(s) = within(corner) {
            turn(right - r, bottom - r, 0.0, s)
        } else if let Some(s) = within(across) {
            (right - r - s, bottom)
        } else if let Some(s) = within(corner) {
            turn(left + r, bottom - r, FRAC_PI_2, s)
        } else if let Some(s) = within(down) {
            (left, bottom - r - s)
        } else {
            turn(left + r, top + r, PI, s)
        };
        point(px(x), px(y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It's gone before the sheet under the field ends.
    #[test]
    fn it_goes_out_within_the_sheet() {
        let around = Bounds::new(point(px(16.0), px(20.0)), size(px(300.0), px(90.0)));
        let edge = Edge::new(around, 22.0);
        for dots in [GLOW, RIM] {
            for i in 0..200 {
                let at = edge.under(dots.deep).at(i as f32 / 200.0 * edge.long());
                let at = f32::from(edge.between_sides(at, dots.sides).x);
                // Of a soft edge nobody sees more than one and a half times its softness.
                let reach = dots.wide / 2.0 + 1.5 * dots.soft;
                assert!(at - reach > -4.0 && at + reach < 336.0, "{at}");
            }
        }
    }

    /// Once round, always on the edge, with no gap where a corner begins.
    #[test]
    fn the_way_round_has_no_gaps() {
        let around = Bounds::new(point(px(10.0), px(20.0)), size(px(300.0), px(90.0)));
        for edge in [Edge::new(around, 20.0), Edge::new(around, 20.0).under(8.0)] {
            let step = 0.5;
            let many = (edge.long() / step) as usize;
            let mut before = edge.at(0.0);
            for i in 1..=many {
                let now = edge.at(i as f32 * step);
                let went = f32::from(now.x - before.x).hypot(f32::from(now.y - before.y));
                assert!(went < step + 0.01, "{went} at {i}");
                assert!(edge.around.dilate(px(0.01)).contains(&now));
                before = now;
            }
        }
    }

    #[test]
    fn it_comes_from_the_bottom_left() {
        let around = Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(90.0)));
        let edge = Edge::new(around, 20.0);
        let at = edge.at(edge.bottom(FROM));
        assert_eq!((at.x.round(), at.y.round()), (px(FROM), px(90.0)));
    }
}
