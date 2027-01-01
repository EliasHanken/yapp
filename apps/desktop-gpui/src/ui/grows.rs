//! What opens comes out of what opened it, and goes back there: menus, and cards that float
//! over the window.
//!
//! Only the box is on its way, and what's in it shows as far as the box has come. Where
//! everything is, for the pointer, the keys and a screen reader, it is from the first frame.
//!
//! It leaves as an empty box, as whoever kept what was in it has let go of it by then. That's
//! drawn by [`leaving`], once in each window. An [`Opening`] says when: a
//! [`PopoverToggle`](crate::popover::PopoverToggle) has one for each time it opens.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, BoxShadow, ContentMask, Div, Element, ElementId,
    GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Stateful,
    Styled as _, Window, WindowId, bounds, canvas, point, px, quad, size,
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

/// Longer than any takes to leave.
const A_WHILE: Duration = Duration::from_secs(1);

/// One that's open, or on its way out.
struct Drawn {
    window: WindowId,
    opening: Opening,
    skin: Skin,
    way: Way,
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
    window: &Window,
    scrolled: impl FnOnce(Stateful<Div>) -> E,
) -> Grows {
    let skin = Skin::of(&mut what, window);
    Grows {
        skin,
        from,
        opening,
        what: scrolled(what).into_any_element(),
    }
}

pub(crate) struct Grows {
    skin: Skin,
    from: Begins,
    opening: Option<Opening>,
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
        tests::SEEN.set(Some(at));
        let what = &mut self.what;
        self.skin.paint(at, 1.0, window, |window| {
            // At rest nothing is cut: a submenu or a ring may reach out.
            let mask = moves.then_some(ContentMask { bounds: at });
            window.with_content_mask(mask, |window| what.paint(window, cx));
        });
        if let Some(opening) = &self.opening {
            let drawn = Drawn {
                window: in_window,
                opening: opening.clone(),
                skin: self.skin.clone(),
                way,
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
        let same = |one: &Drawn| {
            let closed = !one.opening.open.get();
            closed && one.window == window && one.way.begins == begins
        };
        let last = all.iter().position(same).map(|i| all.remove(i));
        last.map_or_else(|| Moving::share(0.0, now), |last| last.way.there)
    });
    there.go(1.0, SMALL, now);
    there
}

/// What is on its way out, over the rest of the window. Once in each, in what is drawn with
/// every frame.
pub(crate) fn leaving() -> impl IntoElement {
    let layer = canvas(
        |_, _, _| {},
        |_, _, window, cx| {
            let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
            let here = window.window_handle().window_id();
            let mut moves = false;
            DRAWN.with_borrow_mut(|all| {
                all.retain_mut(|one| {
                    if one.window != here {
                        return true;
                    }
                    if one.opening.open.get() {
                        return one.opening.is_kept();
                    }
                    if !one.leaves {
                        one.leaves = true;
                        one.way.there.go(0.0, LEAVING, now);
                    }
                    let goes_on = !still && one.way.there.moves(now);
                    if goes_on {
                        moves = true;
                        let shows = one.way.there.at(now).clamp(0.0, 1.0);
                        one.skin.paint(one.way.at(now), shows, window, |_| {});
                    }
                    goes_on
                });
            });
            if moves {
                window.request_animation_frame();
            }
        },
    );
    gpui::deferred(layer.absolute().size_0()).with_priority(1)
}

#[cfg(test)]
mod tests;
