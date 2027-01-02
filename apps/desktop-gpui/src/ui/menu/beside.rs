//! A submenu drawn beside its row, over everything else.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Length, Pixels, Position, ScrollHandle, Stateful,
    Style, Window,
};

use super::Floats;
use super::aim::{self, MARGIN, Side};
use crate::ui::grows::Begins;

/// The room there is for a menu, from the top of the window to its bottom.
pub(super) fn highest(window: &Window) -> Pixels {
    window.viewport_size().height - MARGIN * 2.0
}

/// `submenu` beside the row this is drawn in (which must be `relative`). Where it goes is
/// known only once the menu with the row has been laid out.
pub(super) struct Beside {
    submenu: Option<Stateful<Div>>,
    /// Where that is scrolled to.
    scroll: ScrollHandle,
    /// The menu with the row.
    pub(super) menu: ScrollHandle,
    /// The only side it may be on, if it's not to cover the menu before that.
    pub(super) only: Option<Side>,
    /// Told which side it's on.
    pub(super) side: Rc<Cell<Option<Side>>>,
    /// Told when there's no room beside the menu any more: the window got smaller.
    pub(super) in_place: Rc<Cell<bool>>,
}

impl Beside {
    pub(super) fn new(
        submenu: Stateful<Div>,
        scroll: ScrollHandle,
        menu: ScrollHandle,
        only: Option<Side>,
        side: Rc<Cell<Option<Side>>>,
        in_place: Rc<Cell<bool>>,
    ) -> Self {
        Beside {
            submenu: Some(submenu),
            scroll,
            menu,
            only,
            side,
            in_place,
        }
    }
}

impl Element for Beside {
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
        // As large as the row, and taking no room in it.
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
        row: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let submenu = self.submenu.take()?;
        let submenu = Floats {
            what: submenu,
            scroll: Some(self.scroll.clone()),
            opening: None,
            likeness: None,
        };
        let submenu = submenu.grows(Begins::There(row), highest(window), window, cx);
        let mut submenu = submenu.into_any_element();
        let its = submenu.layout_as_root(AvailableSpace::min_size(), window, cx);
        let (menu, room) = (self.menu.bounds(), window.viewport_size());
        let side = aim::side_with_room(menu, its.width, room.width, self.only);
        if side.is_none() {
            self.in_place.set(true);
            let view = window.current_view();
            cx.defer(move |cx| cx.notify(view));
        }
        self.side.set(side.or(self.only));
        let side = side.unwrap_or(Side::Right);
        let place = aim::beside(side, menu, row.top(), its, room);
        submenu.prepaint_at(place.origin, window, cx);
        Some(submenu)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        submenu: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(submenu) = submenu {
            submenu.paint(window, cx);
        }
    }
}
