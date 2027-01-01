//! What opens comes out of what opened it, and goes back there: menus, and cards that float
//! over the window.
//!
//! Only the box is on its way, and what's in it shows as far as the box has come. Where
//! everything is, for the pointer, the keys and a screen reader, it is from the first frame.
//!
//! By the time it leaves, whoever kept what was in it has let go of it. Its box goes back with
//! a likeness of the rest ([`Shown`]), where there is one. That's drawn by [`leaving`], once in
//! each window. An [`Opening`] says when: a [`PopoverToggle`](crate::popover::PopoverToggle) has
//! one for each time it opens. Without one it only grows, and is gone at once.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, BoxShadow, ContentMask, Div, Element, ElementId,
    GlobalElementId, Hsla, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    ParentElement as _, Pixels, Point, SharedString, Stateful, Styled as _, Window, WindowId,
    bounds, canvas, div, point, px, quad, size,
};

use crate::motion::{LEAVING, Moving, SMALL, between};

/// One time that something is open.
#[derive(Clone, Debug)]
pub(crate) struct Opening {
    nth: u64,
    open: Rc<Cell<bool>>,
}

impl Opening {
    pub(crate) fn new() -> Self {
        static NTH: AtomicU64 = AtomicU64::new(0);
        Opening {
            nth: NTH.fetch_add(1, Ordering::Relaxed),
            open: Rc::new(Cell::new(true)),
        }
    }

    /// It's closed: what was drawn for it goes back to where it came from.
    pub(crate) fn close(&self) {
        self.open.set(false);
    }

    /// Whether whoever opened it is still there to close it.
    fn is_kept(&self) -> bool {
        Rc::strong_count(&self.open) > 1
    }
}

/// What it came from.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Begins {
    /// What it hangs on by this corner, so far from it.
    Corner(Anchor, Point<Pixels>),
    /// This: a row, a button, or the pointer, which has no size.
    There(Bounds<Pixels>),
}

impl Begins {
    pub(crate) fn pointer(at: Point<Pixels>) -> Self {
        Begins::There(Bounds::new(at, size(px(0.0), px(0.0))))
    }

    /// The edge or the point of `its` that is nearest to it: where it begins.
    fn nearest(self, its: Bounds<Pixels>) -> Bounds<Pixels> {
        let of = match self {
            Begins::There(of) => of,
            Begins::Corner(anchor, offset) => {
                let at = its.corner(anchor) - offset;
                Bounds::new(at, size(px(0.0), px(0.0)))
            }
        };
        let across = |x: Pixels| x.clamp(its.left(), its.right());
        let down = |y: Pixels| y.clamp(its.top(), its.bottom());
        Bounds::from_corners(
            point(across(of.left()), down(of.top())),
            point(across(of.right()), down(of.bottom())),
        )
    }
}

/// What was in a box, to be drawn again as it leaves.
pub(crate) trait Shown {
    /// Where each part of it is in the window, as it was laid out last.
    fn places(&self) -> Vec<Bounds<Pixels>>;
    /// Part `i`: only to be seen, so with nothing to press or to read out.
    fn draw(&self, i: usize) -> AnyElement;
}

/// How the box looks: taken from what's in it, which then has none.
#[derive(Clone, Debug)]
struct Skin {
    fill: Option<Hsla>,
    line: Option<Hsla>,
    round: Pixels,
    shadow: Vec<BoxShadow>,
}

impl Skin {
    fn of(what: &mut Stateful<Div>, window: &Window) -> Self {
        let style = what.style();
        let fill = style.background.take();
        let round = style.corner_radii.top_left;
        Skin {
            fill: fill
                .and_then(|fill| fill.color())
                .and_then(|c| c.as_solid()),
            line: style.border_color.replace(gpui::transparent_black()),
            round: round.map_or(px(0.0), |round| round.to_pixels(window.rem_size())),
            shadow: style.box_shadow.take().unwrap_or_default(),
        }
    }

    /// Its line comes `over` what's in it, as an element's own does.
    fn paint(
        &self,
        at: Bounds<Pixels>,
        shows: f32,
        window: &mut Window,
        over: impl FnOnce(&mut Window),
    ) {
        let round = self
            .round
            .min(at.size.width / 2.0)
            .min(at.size.height / 2.0);
        let faded = |color: Option<Hsla>| {
            color.map_or(gpui::transparent_black(), |color| color.opacity(shows))
        };
        let mut shadow = self.shadow.clone();
        // Gone before the box is, or it would show through it.
        for shadow in &mut shadow {
            shadow.color = shadow.color.opacity(shows.powi(4));
        }
        window.paint_drop_shadows(at, round.into(), &shadow);
        let none = gpui::transparent_black();
        window.paint_quad(quad(
            at,
            round,
            faded(self.fill),
            px(0.0),
            none,
            Default::default(),
        ));
        over(window);
        if self.line.is_some() {
            window.paint_quad(quad(
                at,
                round,
                none,
                px(1.0),
                faded(self.line),
                Default::default(),
            ));
        }
    }
}

/// A box on its way between where it begins and its place.
#[derive(Clone, Debug)]
struct Way {
    begins: Bounds<Pixels>,
    place: Bounds<Pixels>,
    there: Moving,
}

impl Way {
    fn at(&self, now: Instant) -> Bounds<Pixels> {
        let (there, a, b) = (self.there.at(now), self.begins, self.place);
        let edge = |a: Pixels, b: Pixels| px(between(a.into(), b.into(), there));
        let (left, top) = (edge(a.left(), b.left()), edge(a.top(), b.top()));
        let wide = (edge(a.right(), b.right()) - left).max(px(0.0));
        let high = (edge(a.bottom(), b.bottom()) - top).max(px(0.0));
        bounds(point(left, top), size(wide, high))
    }
}

/// What's within the line of a box that is `at`: words that are cut don't reach over it.
fn inside(at: Bounds<Pixels>) -> ContentMask<Pixels> {
    let line = px(1.0);
    let room = |all: Pixels| (all - line * 2.0).max(px(0.0));
    ContentMask {
        bounds: Bounds::new(
            at.origin + point(line, line),
            size(room(at.size.width), room(at.size.height)),
        ),
    }
}

/// Longer than any takes to leave.
const A_WHILE: Duration = Duration::from_secs(1);

/// A likeness, and where its parts are.
type Kept = (Rc<dyn Shown>, Vec<Bounds<Pixels>>);

/// One that's open, or on its way out.
struct Drawn {
    window: WindowId,
    opening: Opening,
    skin: Skin,
    way: Way,
    likeness: Option<Kept>,
    leaves: bool,
    /// When it was drawn last.
    seen: Instant,
}

thread_local! {
    static DRAWN: RefCell<Vec<Drawn>> = const { RefCell::new(Vec::new()) };
}

/// `what` with its look taken off, in a box that grows `from` there. `scrolled` makes it scroll,
/// once it's known how high it may be.
pub(crate) fn grows<E: IntoElement>(
    mut what: Stateful<Div>,
    from: Begins,
    opening: Option<Opening>,
    likeness: Option<Rc<dyn Shown>>,
    window: &Window,
    scrolled: impl FnOnce(Stateful<Div>) -> E,
) -> Grows {
    let skin = Skin::of(&mut what, window);
    Grows {
        skin,
        from,
        opening,
        likeness,
        what: scrolled(what).into_any_element(),
    }
}

pub(crate) struct Grows {
    skin: Skin,
    from: Begins,
    opening: Option<Opening>,
    likeness: Option<Rc<dyn Shown>>,
    what: AnyElement,
}

impl Element for Grows {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("grows".into())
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
        (self.what.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.what.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        place: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let now = cx.background_executor().now();
        let nth = self.opening.as_ref().map(|opening| opening.nth);
        let begins = self.from.nearest(place);
        let in_window = window.window_handle().window_id();
        let mut there = window.with_element_state(id, |was: Option<(Option<u64>, Moving)>, _| {
            let was = was.filter(|(was, _)| *was == nth);
            let there = was.map_or_else(|| comes(in_window, begins, now), |(_, there)| there);
            (there, (nth, there))
        });
        if cx.reduce_motion() {
            there.stand(1.0, now);
        }
        let way = Way {
            begins,
            place,
            there,
        };
        let moves = there.moves(now);
        if moves {
            window.request_animation_frame();
        }
        let at = way.at(now);
        #[cfg(test)]
        tests::painted(tests::Painted::Open, at);
        let what = &mut self.what;
        self.skin.paint(at, 1.0, window, |window| {
            // At rest nothing is cut: a submenu or a ring may reach out.
            let mask = moves.then(|| inside(at));
            window.with_content_mask(mask, |window| what.paint(window, cx));
        });
        if let Some(opening) = &self.opening {
            let drawn = Drawn {
                window: in_window,
                opening: opening.clone(),
                skin: self.skin.clone(),
                way,
                likeness: self.likeness.clone().map(|shown| {
                    let places = shown.places();
                    (shown, places)
                }),
                leaves: false,
                seen: now,
            };
            DRAWN.with_borrow_mut(|all| {
                // A window without [`leaving`] never takes them out itself.
                let lately = |one: &Drawn| now.saturating_duration_since(one.seen) < A_WHILE;
                let needed = |one: &Drawn| one.opening.is_kept() || lately(one);
                all.retain(|one| one.opening.nth != opening.nth && needed(one));
                all.push(drawn);
            });
        }
    }
}

/// On its way in: on from where the last one from the same place is, if that's still leaving.
fn comes(window: WindowId, begins: Bounds<Pixels>, now: Instant) -> Moving {
    let mut there = DRAWN.with_borrow_mut(|all| {
        // One that's closed but doesn't leave is in a window without [`leaving`]: it's gone.
        let same = |one: &Drawn| one.leaves && one.window == window && one.way.begins == begins;
        let last = all.iter().position(same).map(|i| all.remove(i));
        last.map_or_else(|| Moving::share(0.0, now), |last| last.way.there)
    });
    there.go(1.0, SMALL, now);
    there
}

/// One on its way out, in this frame.
struct Going {
    skin: Skin,
    at: Bounds<Pixels>,
    shows: f32,
    parts: Vec<AnyElement>,
}

impl Drawn {
    /// How it is at `now`, or none once it's back. It's told to leave the first time.
    fn going(&mut self, now: Instant, window: &mut Window, cx: &mut App) -> Option<Going> {
        if !self.leaves {
            self.leaves = true;
            self.way.there.go(0.0, LEAVING, now);
        }
        if cx.reduce_motion() || !self.way.there.moves(now) {
            return None;
        }
        let shows = self.way.there.at(now).clamp(0.0, 1.0);
        let mut parts = Vec::new();
        if let Some((likeness, places)) = &self.likeness {
            for (i, place) in places.iter().enumerate() {
                let part = div()
                    .id(SharedString::from(format!(
                        "leaves-{}-{i}",
                        self.opening.nth
                    )))
                    .size_full()
                    .opacity(shows)
                    .child(likeness.draw(i));
                let mut part = part.into_any_element();
                part.prepaint_as_root(place.origin, place.size.into(), window, cx);
                parts.push(part);
            }
        }
        Some(Going {
            skin: self.skin.clone(),
            at: self.way.at(now),
            shows,
            parts,
        })
    }
}

/// What is on its way out. Once in each window, in what is drawn with every frame, and as its
/// first child: it's over the page, and under whatever else floats there.
pub(crate) fn leaving() -> impl IntoElement {
    let layer = canvas(
        |_, window, cx| {
            let now = cx.background_executor().now();
            let here = window.window_handle().window_id();
            let mut all = DRAWN.take();
            let mut going = Vec::new();
            all.retain_mut(|one| {
                if one.window != here {
                    return true;
                }
                if one.opening.open.get() {
                    return one.opening.is_kept();
                }
                let one = one.going(now, window, cx);
                let goes_on = one.is_some();
                going.extend(one);
                goes_on
            });
            DRAWN.set(all);
            going
        },
        |_, going: Vec<Going>, window, cx| {
            if !going.is_empty() {
                window.request_animation_frame();
            }
            for mut one in going {
                #[cfg(test)]
                tests::painted(tests::Painted::Leaving, one.at);
                let mask = Some(inside(one.at));
                one.skin.paint(one.at, one.shows, window, |window| {
                    window.with_content_mask(mask, |window| {
                        (one.parts.iter_mut()).for_each(|part| part.paint(window, cx));
                    });
                });
            }
        },
    );
    gpui::deferred(layer.absolute().size_0()).with_priority(1)
}

#[cfg(test)]
mod tests;
