//! What marks the chosen one in a row of choices: one pill, or a line under it, that glides to
//! the next. Its front edge runs ahead and its back edge follows, and the words' colour goes
//! with it.
//!
//! The row's first child is a [`pill`], the chosen one has a [`here`] inside, and its words are
//! [`words`]. Where the chosen one stands is measured as it's drawn, so the pill fits it at
//! any size, and follows at once where the row only got wider. A row that's new has it in its
//! place from the first draw.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnimationExt as _, App, Bounds, BoxShadow, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, ParentElement as _, Pixels, Refineable as _,
    SharedString, Style, StyleRefinement, Styled, Window, bounds, div, point,
    prelude::FluentBuilder as _, px, quad, size,
};

use crate::motion::{self, BACK, FRONT, Moving};

/// How the pill is drawn.
#[derive(Clone, Debug)]
pub(crate) struct Look {
    fill: Hsla,
    /// A hairline round it.
    line: Option<Hsla>,
    round: Pixels,
    shadow: Vec<BoxShadow>,
}

impl Look {
    pub(crate) fn new(fill: Hsla, round: f32) -> Self {
        Look {
            fill,
            line: None,
            round: px(round),
            shadow: Vec::new(),
        }
    }

    /// Lifted off the row: a hairline, and the small shadow.
    pub(crate) fn raised(mut self, line: Hsla) -> Self {
        self.line = Some(line);
        self.shadow = div()
            .shadow_sm()
            .style()
            .box_shadow
            .clone()
            .unwrap_or_default();
        self
    }
}

/// The chosen one and where it is in the row, once it's been drawn.
type Found = Rc<Cell<Option<(ElementId, Bounds<Pixels>)>>>;

thread_local! {
    /// The row being drawn, for the chosen one inside to say where it is: the row's id, and
    /// its pill's place to put it.
    static ROW: RefCell<Option<(GlobalElementId, Found)>> = const { RefCell::new(None) };
}

/// What glides in a row of choices: its first child, as it lies behind the others.
pub(crate) fn pill(look: Look) -> Pill {
    Pill {
        look,
        place: Place::Found(Found::default()),
    }
}

/// The same where there is nothing to measure: `at` from where the row's children begin, for
/// choice `which`.
pub(crate) fn pill_at(look: Look, which: impl Into<ElementId>, at: Bounds<Pixels>) -> Pill {
    Pill {
        look,
        place: Place::Told(which.into(), at),
    }
}

/// Which of the row's children its `nth` choice is, for what scrolls to it: the pill is the
/// first.
pub(crate) fn child(nth: usize) -> usize {
    nth + 1
}

/// Inside the chosen one, which has an id: the pill covers this. All of it, unless it's styled
/// to be less.
pub(crate) fn here() -> Here {
    Here(StyleRefinement::default()).absolute().inset_0()
}

/// The same for a line under the chosen one, `side` shorter at each end.
pub(crate) fn here_under(side: Pixels) -> Here {
    here().top_auto().h(px(2.0)).left(side).right(side)
}

/// The words of a choice, whose colour goes with the pill. At rest they have what's around
/// them, such as another while they're pointed at.
pub(crate) fn words(
    label: impl Into<SharedString>,
    chosen: bool,
    [rest, lit]: [Hsla; 2],
) -> impl IntoElement {
    // As the pill's edge that reaches them, or leaves them.
    let by = if chosen { FRONT } else { BACK };
    let label = label.into();
    div()
        .truncate()
        .child(label)
        .with_spring("words", by.to(chosen), move |words, at| {
            let there = if chosen { 1.0 } else { 0.0 };
            words.when(at.0 != there, |d| {
                d.text_color(motion::mix(rest, lit, at.0))
            })
        })
}

enum Place {
    Found(Found),
    Told(ElementId, Bounds<Pixels>),
}

pub(crate) struct Pill {
    look: Look,
    place: Place,
}

/// A pill from one draw to the next: which choice it's for, and its edges on their way there.
#[derive(Clone, Debug)]
struct Glides {
    on: ElementId,
    /// Left and right.
    across: [Moving; 2],
    /// Top and bottom.
    down: [Moving; 2],
}

impl Glides {
    fn still(on: ElementId, at: Bounds<Pixels>, now: Instant) -> Self {
        let ends = |from: Pixels, to: Pixels| [from, to].map(|e| Moving::points(e.into(), now));
        Glides {
            on,
            across: ends(at.left(), at.right()),
            down: ends(at.top(), at.bottom()),
        }
    }

    /// It's for `on` now, which is `at`.
    fn next(was: Option<Self>, on: ElementId, at: Bounds<Pixels>, now: Instant) -> Self {
        let Some(mut next) = was else {
            return Self::still(on, at, now);
        };
        let glides = next.on != on;
        next.on = on;
        let ways = [
            (&mut next.across, [at.left(), at.right()]),
            (&mut next.down, [at.top(), at.bottom()]),
        ];
        for (ends, to) in ways {
            let to = to.map(f32::from);
            if !glides {
                // The same one, only moved or of another size.
                for (end, to) in ends.iter_mut().zip(to) {
                    end.shift(to - end.goal());
                }
            } else if to != [ends[0].goal(), ends[1].goal()] {
                let by = match to[0] > ends[0].goal() {
                    true => [BACK, FRONT],
                    false => [FRONT, BACK],
                };
                for ((end, to), by) in ends.iter_mut().zip(to).zip(by) {
                    end.go(to, by, now);
                }
            }
        }
        next
    }

    fn at(&self, now: Instant) -> Bounds<Pixels> {
        let [left, right] = self.across.map(|end| end.at(now));
        let [top, bottom] = self.down.map(|end| end.at(now));
        bounds(
            point(px(left), px(top)),
            size(px((right - left).max(0.0)), px((bottom - top).max(0.0))),
        )
    }

    fn moves(&self, now: Instant) -> bool {
        let mut ends = self.across.iter().chain(&self.down);
        ends.any(|end| end.moves(now))
    }
}

impl Element for Pill {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("pill".into())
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
        // No larger than nothing, where the row's first child begins: a row that scrolls counts
        // what's laid out in it, also what takes no room.
        let mut style = Style::default();
        style.refine(&StyleRefinement::default().absolute().size_0());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        if let (Some(id), Place::Found(found)) = (id, &self.place) {
            ROW.set(Some((id.clone(), found.clone())));
        }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        begins: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let place = match &self.place {
            Place::Found(found) => found.take().map(|(on, at)| (on, at - begins.origin)),
            Place::Told(on, at) => Some((on.clone(), *at)),
        };
        let (Some(id), Some((on, at))) = (id, place) else {
            return;
        };
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let glides = window.with_element_state(id, |was: Option<Glides>, _| {
            let next = Glides::next(was.filter(|_| !still), on, at, now);
            (next.clone(), next)
        });
        if glides.moves(now) {
            window.request_animation_frame();
        }
        let at = glides.at(now) + begins.origin;
        #[cfg(test)]
        tests::SEEN.set(Some(at));
        self.look.paint(at, window);
    }
}

impl Look {
    fn paint(&self, at: Bounds<Pixels>, window: &mut Window) {
        let round = self
            .round
            .min(at.size.width / 2.0)
            .min(at.size.height / 2.0);
        window.paint_drop_shadows(at, round.into(), &self.shadow);
        let line = self.line.map_or(px(0.0), |_| px(1.0));
        window.paint_quad(quad(
            at,
            round,
            self.fill,
            line,
            self.line.unwrap_or(gpui::transparent_black()),
            Default::default(),
        ));
    }
}

/// As large as what it's in, and in nobody's way.
pub(super) fn all_of_it() -> Style {
    let mut style = Style::default();
    style.refine(&StyleRefinement::default().absolute().inset_0());
    style
}

/// See [`here`].
pub(crate) struct Here(StyleRefinement);

impl Styled for Here {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.0
    }
}

impl Element for Here {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("here".into())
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
        let mut style = Style::default();
        style.refine(&self.0);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        at: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        ROW.with_borrow(|row| {
            let (Some((pill, found)), Some(id)) = (row, id) else {
                return;
            };
            // The choice is what has an id around this. Of another row, it's none of this one's.
            let (row, choice) = (&pill[..pill.len() - 1], &id[..id.len() - 1]);
            if let Some(on) = choice.last().filter(|_| choice.starts_with(row)) {
                found.set(Some((on.clone(), at)));
            }
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

#[cfg(test)]
mod tests;
