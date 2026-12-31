//! A menu over what it belongs to, clear of it: a button the pointer rests on stays in reach
//! ([`ContextMenu::rested`](super::ContextMenu::rested)). Where there's more room under it,
//! it goes there.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Length, Pixels, Point, Position, Size, Style,
    Styled as _, Window, point, px,
};

use super::Floats;
use super::aim::{MARGIN, heads_to};
use super::beside::highest;
use crate::ui::scrollbar::Scrolls as _;

/// No menu's rows make it wider than this.
const WIDEST: Pixels = px(360.0);

/// Where a menu goes, by what it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Where {
    /// Over the middle of it.
    Middle,
    /// Over it, from its left edge, or beside it where that's too low: never on it, unless
    /// there's no room for either.
    Left,
    /// At the right of it, level with its bottom.
    Beside,
}

impl Where {
    /// The room left between the two.
    fn gap(self) -> Pixels {
        match self {
            // Past the frame of the bar the button is in.
            Where::Middle => px(9.0),
            Where::Left | Where::Beside => px(4.0),
        }
    }

    /// How high a menu may be, for `of` in a `window` this large.
    fn highest(self, of: Bounds<Pixels>, window: Size<Pixels>) -> Pixels {
        match self {
            Where::Middle => {
                let (over, under) = self.room(of, window);
                over.max(under)
            }
            Where::Left if !self.fits_beside(of, window) => self.room(of, window).0,
            Where::Left | Where::Beside => window.height - MARGIN * 2.0,
        }
    }

    /// Whether the widest menu has room at the right of `of`.
    fn fits_beside(self, of: Bounds<Pixels>, window: Size<Pixels>) -> bool {
        window.width - of.right() - self.gap() - MARGIN >= WIDEST
    }

    /// The room over `of`, and under it.
    fn room(self, of: Bounds<Pixels>, window: Size<Pixels>) -> (Pixels, Pixels) {
        let taken = self.gap() + MARGIN;
        (of.top() - taken, window.height - of.bottom() - taken)
    }

    /// Where a menu as large as `its` goes.
    fn place(self, of: Bounds<Pixels>, its: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
        let gap = self.gap();
        let (over, under) = self.room(of, window);
        let to = match self {
            Where::Left if its.height > over && self.fits_beside(of, window) => Where::Beside,
            to => to,
        };
        let left = match to {
            Where::Middle => of.center().x - its.width / 2.0,
            Where::Left => of.left(),
            Where::Beside => of.right() + gap,
        };
        let top = match to {
            Where::Beside => of.bottom() - its.height,
            Where::Middle if its.height > over && under > over => of.bottom() + gap,
            Where::Middle | Where::Left => of.top() - gap - its.height,
        };
        let inside =
            |at: Pixels, its: Pixels, room: Pixels| at.min(room - MARGIN - its).max(MARGIN);
        point(
            inside(left, its.width, window.width),
            inside(top, its.height, window.height),
        )
    }
}

/// Where a menu was drawn last.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Drawn {
    menu: Bounds<Pixels>,
    gap: Pixels,
}

impl Drawn {
    /// Whether `at` is on it, or as near as what it belongs to.
    pub(super) fn holds(&self, at: Point<Pixels>) -> bool {
        self.menu.dilate(self.gap).contains(&at)
    }

    /// Whether the pointer, which was at `last` and is at `now`, is on its way there from
    /// `from`.
    pub(super) fn is_headed_for(
        &self,
        from: Point<Pixels>,
        last: Point<Pixels>,
        now: Point<Pixels>,
    ) -> bool {
        heads_to(from, last, now, self.menu)
    }
}

/// `menu` around the element this is drawn in (which must be `relative`).
pub(super) struct Around {
    menu: Option<Floats>,
    to: Where,
    /// Told where it is.
    drawn: Rc<Cell<Drawn>>,
}

impl Around {
    pub(super) fn new(menu: Floats, to: Where, drawn: Rc<Cell<Drawn>>) -> Self {
        Around {
            menu: Some(menu),
            to,
            drawn,
        }
    }
}

impl Element for Around {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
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
        // As large as what it's in, and taking no room there.
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset = gpui::Edges::all(Length::from(Pixels::ZERO));
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        of: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let Floats { what, scroll } = self.menu.take()?;
        let t = crate::appearance::theme(window, cx);
        let room = window.viewport_size();
        let menu = what.max_h(self.to.highest(of, room).min(highest(window)));
        let menu = match &scroll {
            Some(scroll) => menu.scrolls_with(scroll, &t),
            None => menu.scrolls(&t),
        };
        let mut menu = menu.into_any_element();
        let its = menu.layout_as_root(AvailableSpace::min_size(), window, cx);
        let at = self.to.place(of, its, room);
        self.drawn.set(Drawn {
            menu: Bounds::new(at, its),
            gap: self.to.gap(),
        });
        menu.prepaint_at(at, window, cx);
        Some(menu)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        menu: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(menu) = menu {
            menu.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{bounds, size};

    use super::*;

    const WINDOW: Size<Pixels> = size(px(1000.0), px(600.0));
    const MENU: Size<Pixels> = size(px(270.0), px(200.0));

    fn button(x: f32, y: f32) -> Bounds<Pixels> {
        bounds(point(px(x), px(y)), size(px(28.0), px(28.0)))
    }

    #[test]
    fn a_menu_is_over_its_button_unless_theres_only_room_under_it() {
        let low = button(500.0, 500.0);
        let at = Where::Middle.place(low, MENU, WINDOW);
        assert_eq!(at, point(px(514.0 - 135.0), px(500.0 - 9.0 - 200.0)));
        let high = button(500.0, 60.0);
        let at = Where::Middle.place(high, MENU, WINDOW);
        assert_eq!(at.y, px(60.0 + 28.0 + 9.0));
    }

    #[test]
    fn it_stays_in_the_window_and_off_its_button() {
        for x in [0.0, 972.0] {
            for to in [Where::Middle, Where::Left] {
                let of = button(x, 560.0);
                let menu = Bounds::new(to.place(of, MENU, WINDOW), MENU);
                assert!(menu.left() >= MARGIN && menu.right() <= WINDOW.width - MARGIN);
                assert!(menu.bottom() <= of.top());
            }
        }
        let rail = button(14.0, 540.0);
        let menu = Bounds::new(Where::Beside.place(rail, MENU, WINDOW), MENU);
        assert_eq!((menu.left(), menu.bottom()), (px(46.0), px(568.0)));
    }

    #[test]
    fn it_goes_beside_what_it_may_not_cover_in_a_low_window() {
        let call = bounds(point(px(60.0), px(250.0)), size(px(220.0), px(150.0)));
        let low = size(px(1000.0), px(420.0));
        let high = size(px(270.0), px(300.0));
        let menu = Bounds::new(Where::Left.place(call, high, low), high);
        assert_eq!(menu.left(), call.right() + px(4.0));
        assert!(menu.top() >= MARGIN && menu.bottom() <= low.height - MARGIN);
        // Neither has room: as high as there is over it.
        let narrow = size(px(500.0), px(420.0));
        assert_eq!(Where::Left.highest(call, narrow), px(250.0 - 4.0 - 8.0));
    }

    #[test]
    fn next_to_the_menu_counts_as_on_it() {
        let of = button(500.0, 500.0);
        let menu = Bounds::new(Where::Middle.place(of, MENU, WINDOW), MENU);
        let gap = Where::Middle.gap();
        let drawn = Drawn { menu, gap };
        for y in 480..500 {
            assert!(drawn.holds(point(px(510.0), px(y as f32))), "{y}");
        }
        assert!(!drawn.holds(point(px(510.0), px(510.0))));
    }
}
