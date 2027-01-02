//! The light round the field that asks an agent. It runs round the edge both ways from the
//! agent's pill, and then it's alive: a slow breath goes through it, it leans to your pointer
//! and is brighter where you write. What it does besides is only ever what the agent really does
//! ([`Mood`]): it goes round calmly while that thinks, livelier while it builds, with a light for
//! each of its helpers; it stops and turns warm while it waits for you; and it goes round once as
//! the work is done. One goes over into the next ([`life`]).
//!
//! At rest it has a limit: 12 pictures a second, none once you've been away for half a minute,
//! none that nobody sees, and none with less motion asked for (`docs/design/motion.md`).
//!
//! It's soft shadows of small dots along the edge, under the field: the same on every system,
//! and round at the corners.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, BoxShadow, Corners, DispatchPhase, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, MouseExitEvent, MouseMoveEvent, Pixels, Position, Style, Window,
    px, relative, size,
};
use yapp_domain::{UserId, spread};

use super::mood::Mood;
use crate::in_sight::is_seen;
use crate::wake::{Wake, in_step};
use edge::Edge;
use life::{Life, Moment};

mod edge;
mod life;
#[cfg(test)]
mod tests;

/// What the field tells its light.
#[derive(Clone, Debug)]
pub(crate) struct Told {
    /// On a dark ground.
    pub dark: bool,
    /// The field asks an agent.
    pub lit: bool,
    pub mood: Mood,
    /// Which of the tints the agent has ([`tint_of`]).
    pub tint: usize,
    /// Where the agent's pill is.
    pub home: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the next letter goes, from the window's left.
    pub caret: Option<Pixels>,
    /// When you last wrote something here, and when you last pressed any key.
    pub typed: Option<Instant>,
    pub you: Option<Instant>,
}

impl Told {
    fn helpers(&self) -> usize {
        match self.mood {
            Mood::Builds { helpers } => helpers as usize,
            _ => 0,
        }
    }

    /// The middle of the agent's pill, from the left of `field`.
    fn home_in(&self, field: Bounds<Pixels>) -> f32 {
        let home = self.home.get();
        home.map_or(0.0, |home| (home.center().x - field.left()).into())
    }
}

/// Which of the tints `agent` has: always the same, on everyone's computer.
pub(crate) fn tint_of(agent: UserId) -> usize {
    (spread(agent.as_uuid()) % life::TINTS.len() as u64) as usize
}

/// Under the field it's the first child beside, and as large as: with corners `round`.
pub(crate) fn light(id: impl Into<ElementId>, round: f32, told: Told) -> Light {
    Light {
        id: id.into(),
        round,
        told,
    }
}

/// See [`light`].
pub(crate) struct Light {
    id: ElementId,
    round: f32,
    told: Told,
}

/// What's kept of it from one frame to the next.
struct Kept {
    life: Rc<RefCell<Life>>,
    wake: Wake,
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
        let edge = Edge::new(bounds, self.round);
        let life = window.with_element_state(id, |kept: Option<Kept>, window| {
            let mut kept = kept.unwrap_or_else(|| Kept {
                life: Rc::new(RefCell::new(Life::new(&self.told, now))),
                wake: Wake::default(),
            });
            let next = kept.life.borrow_mut().go_on(&self.told, now, seen, less);
            match next {
                Some(every) => kept.wake.at(in_step(now, every), window, cx),
                None => kept.wake.never(),
            }
            (kept.life.clone(), kept)
        });
        let moment = life.borrow().at(edge, less, now);
        if moment.lit > 0.004 {
            paint(&moment, edge, window);
        }
        if self.told.lit && seen {
            follow_pointer(life, bounds, window);
        }
    }
}

/// The light leans to the pointer, and wakes up as that moves anywhere in the window.
fn follow_pointer(life: Rc<RefCell<Life>>, field: Bounds<Pixels>, window: &mut Window) {
    let view = window.current_view();
    let left = life.clone();
    window.on_mouse_event(move |moved: &MouseMoveEvent, phase, _, cx| {
        let now = cx.background_executor().now();
        let first = phase == DispatchPhase::Capture;
        if first && life.borrow_mut().pointer(Some(moved.position), field, now) {
            cx.notify(view);
        }
    });
    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
        let now = cx.background_executor().now();
        if phase == DispatchPhase::Capture && left.borrow_mut().pointer(None, field, now) {
            cx.notify(view);
        }
    });
}

fn bell(x: f32) -> f32 {
    (-x * x).exp()
}

fn part(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Small dots along the edge.
struct Dots {
    apart: f32,
    /// How deep under the edge they lie.
    under: f32,
    dot: Dot,
    /// One at the left or the right. The sheet that the field is on ends a little beside it and
    /// would cut the light off, so there it's held `deep` inside, and is as small and as soft as
    /// it has to be to be gone before that.
    beside: Dot,
    deep: f32,
}

#[derive(Clone, Copy)]
struct Dot {
    wide: f32,
    soft: f32,
    strong: f32,
}

/// So far from the left and the right the dots are as everywhere.
const AWAY: f32 = 43.0;

impl Dots {
    /// One that lies so `deep` from the nearer of the left and the right.
    fn at(&self, deep: f32) -> Dot {
        let t = part((deep - self.deep) / (AWAY - self.deep));
        let between = |beside: f32, rest: f32| beside + (rest - beside) * t;
        Dot {
            wide: between(self.beside.wide, self.dot.wide),
            soft: between(self.beside.soft, self.dot.soft),
            strong: between(self.beside.strong, self.dot.strong),
        }
    }
}

/// What's seen round the field.
const GLOW: Dots = Dots {
    apart: 24.0,
    under: 0.0,
    dot: Dot {
        wide: 44.0,
        soft: 17.0,
        strong: 0.26,
    },
    beside: Dot {
        wide: 30.0,
        soft: 5.5,
        strong: 0.39,
    },
    deep: 11.0,
};
/// A fine bright line. So close, and so far under the field, that they're one even rim.
const RIM: Dots = {
    let dot = Dot {
        wide: 18.0,
        soft: 2.5,
        strong: 0.7,
    };
    Dots {
        apart: 7.0,
        under: 8.0,
        dot,
        beside: dot,
        deep: 8.0,
    }
};

fn paint(moment: &Moment, edge: Edge, window: &mut Window) {
    for dots in [GLOW, RIM] {
        let under = edge.under(dots.under);
        let many = (edge.long() / dots.apart) as usize;
        for i in 0..many {
            let s = i as f32 / many as f32;
            let at = under.at(s * under.long());
            let (color, bright) = moment.shines(s, [at.x.into(), at.y.into()]);
            let (at, deep) = edge.between_sides(at, dots.deep);
            let dot = dots.at(deep);
            let strong = (bright * dot.strong).min(1.0);
            if strong < 0.004 {
                continue;
            }
            let side = px(dot.wide);
            let spot = Bounds::centered_at(at, size(side, side));
            let shadow =
                BoxShadow::new(px(0.0), px(0.0), color.opacity(strong)).blur_radius(px(dot.soft));
            window.paint_drop_shadows(spot, Corners::all(side / 2.0), &[shadow]);
        }
    }
}
