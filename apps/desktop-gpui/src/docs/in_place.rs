//! Blocks one under the other. What's read stays where it is on screen while others write over
//! it: the page is scrolled by as much as came or went there, before it's drawn.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FlexDirection, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, ScrollHandle, Style, Window, point, px, relative,
};

/// How much of the view is left over a block that's brought into it.
const ROOM_OVER: f32 = 0.2;

/// Where the blocks were drawn last, kept from one draw to the next.
#[derive(Clone, Default)]
pub(super) struct Places(Rc<RefCell<Drawn>>);

#[derive(Default)]
struct Drawn {
    /// The page they're in.
    scroll: Option<ScrollHandle>,
    /// The top and bottom of each in the window.
    blocks: Vec<Range<Pixels>>,
    /// The block that's to be drawn with its top there.
    hold: Option<(usize, Pixels)>,
    /// The block that's to be drawn in view.
    show: Option<usize>,
}

impl Places {
    /// They're in a page that scrolls with `scroll`.
    pub(super) fn scrolls_with(&self, scroll: ScrollHandle) {
        self.0.borrow_mut().scroll = Some(scroll);
    }

    /// The blocks are others from now on: each that stays is `now` at another place, or gone.
    /// The first one in view that stays keeps its place on screen. Not at the top of the page,
    /// where what comes is to be seen.
    pub(super) fn change(&self, now: impl Fn(usize) -> Option<usize>) {
        let mut drawn = self.0.borrow_mut();
        let Some(scroll) = drawn.scroll.clone() else {
            return;
        };
        if scroll.offset().y >= px(0.) {
            drawn.hold = None;
            return;
        }
        // Changed again before it was drawn: what's to be held moves along.
        if let Some((ix, top)) = drawn.hold.take() {
            drawn.hold = now(ix).map(|ix| (ix, top));
            return;
        }
        let view = scroll.bounds().top();
        let blocks = drawn.blocks.iter().enumerate();
        let mut seen = blocks.filter(|(_, at)| at.end > view);
        drawn.hold = seen.find_map(|(ix, at)| Some((now(ix)?, at.start)));
    }

    /// Have the block at `ix` in view when they're drawn next, if it isn't by then.
    pub(super) fn show(&self, ix: usize) {
        self.0.borrow_mut().show = Some(ix);
    }

    /// `blocks`, drawn where they belong.
    pub(super) fn hold(&self, blocks: Vec<AnyElement>) -> InPlace {
        InPlace {
            blocks,
            places: self.clone(),
        }
    }
}

pub(super) struct InPlace {
    blocks: Vec<AnyElement>,
    places: Places,
}

impl Element for InPlace {
    type RequestLayoutState = Vec<LayoutId>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Vec<LayoutId>) {
        let blocks = self.blocks.iter_mut();
        let ids: Vec<LayoutId> = blocks.map(|b| b.request_layout(window, cx)).collect();
        let mut style = Style {
            display: gpui::Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        (window.request_layout(style, ids.iter().copied(), cx), ids)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        ids: &mut Vec<LayoutId>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut drawn = self.places.0.borrow_mut();
        let mut shift = px(0.);
        if let Some((ix, top)) = drawn.hold.take()
            && let (Some(id), Some(scroll)) = (ids.get(ix), &drawn.scroll)
        {
            let offset = scroll.offset();
            let furthest = -scroll.max_offset().y.abs();
            let to = offset.y + top - window.layout_bounds(*id).top();
            let to = to.max(furthest).min(px(0.));
            shift = to - offset.y;
            if shift != px(0.) {
                scroll.set_offset(point(offset.x, to));
                // What's around the blocks goes along in the next.
                window.on_next_frame(|window, _| window.refresh());
            }
        }
        if let Some(ix) = drawn.show.take()
            && let (Some(id), Some(scroll)) = (ids.get(ix), &drawn.scroll)
        {
            let (offset, view) = (scroll.offset(), scroll.bounds());
            let (at, room) = (window.layout_bounds(*id), view.size.height * ROOM_OVER);
            let is_seen = at.top() >= view.top() && at.bottom() <= view.bottom();
            if !is_seen {
                let furthest = -scroll.max_offset().y.abs();
                let to = offset.y + view.top() + room - at.top();
                let to = to.max(furthest).min(px(0.));
                shift = to - offset.y;
                scroll.set_offset(point(offset.x, to));
                window.on_next_frame(|window, _| window.refresh());
            }
        }
        drawn.blocks.clear();
        for id in ids.iter() {
            let at = window.layout_bounds(*id);
            drawn.blocks.push(at.top() + shift..at.bottom() + shift);
        }
        drop(drawn);
        window.with_element_offset(point(px(0.), shift), |window| {
            for block in &mut self.blocks {
                block.prepaint(window, cx);
            }
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Vec<LayoutId>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for block in &mut self.blocks {
            block.paint(window, cx);
        }
    }
}
