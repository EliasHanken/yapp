//! Dragging a page or a folder into another, or to the top of its community, which is the
//! community's name. Pages stand by name, so it's never put between two rows. What can't take it is
//! dimmed and says why with the pointer over it. Held over something that's closed, that opens;
//! held at the top or the bottom of the list, that scrolls. Let go anywhere else, or with Escape,
//! nothing happens, and a press that slips a little is still a press.
//! It goes into what had the frame when it was let go, and else nowhere. The list may move under
//! the pointer: what came there gets the frame after a moment, so it never goes where nobody meant.
//!
//! Only by mouse and only in folders: Move… in its menu does the same from everywhere.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, Div, DragMoveEvent,
    InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, Stateful, StatefulInteractiveElement as _, Styled as _, Task, WeakEntity,
    Window, canvas, div, point, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::super::{DocsPage, Place};
use super::heights;
use super::sections::{Entry, Listed, Shows};
use crate::docs::moving::{Cant, Going};
use crate::voice_host::{Carried, far, landing_words};

/// Held this long over something closed, it opens.
const OPENS_AFTER: Duration = Duration::from_millis(600);
/// What the list brought under the pointer has the frame after this long: whoever was letting go
/// meant what was there before.
const SEEN_AFTER: Duration = Duration::from_millis(300);
/// How often it's looked whether to scroll or to open.
const TICK: Duration = Duration::from_millis(16);
/// So close to the top or the bottom of the list it scrolls, the closer the faster.
const EDGE: f32 = 36.0;
/// How far it scrolls each time, at most.
const FASTEST: f32 = 12.0;
/// What can't take it, and what goes along.
const DIMMED: f32 = 0.6;

/// A row, as what's dragged.
#[derive(Clone)]
pub(super) struct DocDrag {
    doc: DocId,
    name: String,
}

/// The drag going on.
pub(super) struct Carrying {
    doc: DocId,
    start: Point<Pixels>,
    at: Point<Pixels>,
    far: bool,
    /// What's drawn under the pointer: gone once it's let go, wherever that was.
    drawn: WeakEntity<Carried>,
    over: Option<Over>,
    /// What had the frame at the last draw: only that takes it.
    framed: Option<Over>,
    /// Since when it's over that.
    since: Instant,
    /// The pointer went there, or it's been there for a moment. Else the list only just moved.
    is_meant: bool,
    /// What was opened by holding it there.
    opened: Vec<DocId>,
    _goes_on: Task<()>,
}

/// What takes a page: another one or a folder, or the name of the community, for its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Over {
    Doc(DocId),
    Top,
}

/// What's carried, for as long as one draw takes.
pub(super) struct Cargo<'a> {
    going: Going<'a>,
    place: &'a Place,
    over: Option<Over>,
}

impl DocsPage {
    /// `row`, the row of `listed`, to pick up if you may move it.
    pub(super) fn picks_up(
        &self,
        row: Stateful<Div>,
        listed: &Listed,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let doc = listed.doc;
        let goes = self.shows() == Shows::Folders
            && self.client.server_has_doc_trees()
            && !listed.holds_fixed
            && self.may_take_out_itself(doc);
        if !goes {
            return row;
        }
        let drag = DocDrag {
            doc: doc.id,
            name: doc.title.clone(),
        };
        let page = cx.weak_entity();
        // By the time it's a drag, a quick pointer is far from where it was pressed.
        let pressed = cx.listener(|this, press: &MouseDownEvent, _, _| {
            this.overview.pressed = press.position;
        });
        row.on_mouse_down(MouseButton::Left, pressed).on_drag(
            drag,
            move |drag, pressed_at, _, cx| {
                let drawn = page.update(cx, |this, cx| {
                    let drawn = Carried::named(drag.name.clone(), this.theme);
                    let drawn = cx.new(|_| drawn.by_the_pointer(pressed_at));
                    let pressed = this.overview.pressed;
                    this.overview.carrying = Some(Carrying {
                        doc: drag.doc,
                        start: pressed,
                        at: pressed,
                        far: false,
                        drawn: drawn.downgrade(),
                        over: None,
                        framed: None,
                        since: cx.background_executor().now(),
                        is_meant: true,
                        opened: Vec::new(),
                        _goes_on: Self::go_on_carrying(cx),
                    });
                    drawn
                });
                drawn.unwrap_or_else(|_| cx.new(|_| Carried::nobody()))
            },
        )
    }

    /// The list, around everything that takes what's carried.
    pub(super) fn takes_carried(
        &self,
        list: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        list.on_drag_move(cx.listener(|this, e: &DragMoveEvent<DocDrag>, _, cx| {
            // First where it was: the list may have moved since.
            this.look_under_carried(false, cx);
            if let Some(carrying) = &mut this.overview.carrying {
                carrying.at = e.event.position;
                carrying.far |= far(carrying.start, carrying.at);
                this.look_under_carried(true, cx);
                cx.notify();
            }
        }))
        .on_drop(cx.listener(|this, _: &DocDrag, window, cx| this.let_go_in_list(window, cx)))
    }

    /// Another button calls it off, wherever the pointer is, and does nothing else.
    pub(super) fn called_off_by_a_press(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.carries() {
            return None;
        }
        let page = cx.weak_entity();
        let listens = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |press: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || press.button == MouseButton::Left {
                        return;
                    }
                    let _ = page.update(cx, |this, cx| {
                        if this.carries() {
                            this.put_back(window, cx);
                            cx.stop_propagation();
                        }
                    });
                });
            },
        );
        Some(listens.absolute().size_0().into_any_element())
    }

    /// Whether something is being dragged, for Escape to call off.
    pub(crate) fn carries(&self) -> bool {
        let carrying = self.overview.carrying.as_ref();
        carrying.is_some_and(|c| c.drawn.upgrade().is_some())
    }

    /// It's let go of, and stays where it was.
    pub(crate) fn put_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_carrying(&[]);
        cx.stop_active_drag(window);
        cx.notify();
    }

    /// It's not carried any more, and what opened on the way closes, but not those to `keep`.
    fn stop_carrying(&mut self, keep: &[DocId]) -> Option<Carrying> {
        let carrying = self.overview.carrying.take()?;
        for doc in carrying.opened.iter().filter(|doc| !keep.contains(doc)) {
            self.opened.remove(doc);
        }
        Some(carrying)
    }

    /// What's carried, once it counts as that.
    pub(super) fn cargo(&self) -> Option<Cargo<'_>> {
        let carrying = self.overview.carrying.as_ref()?;
        if !carrying.far || !self.carries() || self.shows() != Shows::Folders {
            return None;
        }
        let doc = self.find(carrying.doc)?;
        let place = self.place(doc.workspace_id)?;
        Some(Cargo {
            going: Going::new(place.docs(), doc),
            place,
            over: carrying.over.filter(|_| carrying.is_meant),
        })
    }

    /// Whether `cargo` can be let go on `over`.
    fn takes(&self, cargo: &Cargo, over: Over) -> Result<(), Cant> {
        let to = match over {
            Over::Doc(to) => self.find(to),
            Over::Top => None,
        };
        let refuses = |to: Option<&DocSummaryDto>| self.refuses(cargo.place, cargo.going.doc, to);
        cargo.going.to(to, refuses)
    }

    /// `drawn`, a row or the community's name, as it looks with `cargo` carried: `over` it, or
    /// somewhere else.
    pub(super) fn as_landing(&self, drawn: AnyElement, cargo: &Cargo, over: Over) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let is_over = cargo.over == Some(over);
        let takes = self.takes(cargo, over);
        let goes_along = matches!(over, Over::Doc(doc) if cargo.going.takes(doc));
        let is_dim = !matches!(takes, Ok(()) | Err(Cant::Already));
        let note = match &takes {
            Ok(()) => Some(("Move here".to_owned(), c.text)),
            // Where it was picked up there's nothing to say.
            Err(_) if goes_along && matches!(over, Over::Doc(doc) if doc == cargo.going.doc.id) => {
                None
            }
            Err(cant) => Some((cant.why(), c.muted)),
        };
        let note = note.filter(|_| is_over);
        div()
            .relative()
            .flex_none()
            .rounded(px(t.radius.sm))
            .when(is_over && takes.is_ok(), |d| {
                let frame = div().absolute().inset_0().rounded(px(t.radius.sm));
                d.bg(c.selected)
                    .child(frame.border_1().border_color(c.focus_ring))
            })
            .child(div().when(is_dim, |d| d.opacity(DIMMED)).child(drawn))
            .children(note.map(|(words, color)| {
                let selector = format!("doc-landing: {words}");
                landing_words(words, color, &t).debug_selector(move || selector)
            }))
            .into_any_element()
    }

    /// Before the list is drawn: what's under the pointer now is what gets the frame.
    pub(super) fn frame_under_carried(&mut self, cx: &mut Context<Self>) {
        self.look_under_carried(false, cx);
        let framed = self.may_go_on();
        if let Some(carrying) = &mut self.overview.carrying {
            carrying.framed = framed;
        }
    }

    /// What it's over, if that takes it.
    fn may_go_on(&self) -> Option<Over> {
        let cargo = self.cargo()?;
        let over = cargo.over?;
        self.takes(&cargo, over).is_ok().then_some(over)
    }

    /// See what the pointer is over now, and whether that's something else than before: because it
    /// `went` there, or because the list moved.
    fn look_under_carried(&mut self, went: bool, cx: &mut Context<Self>) -> bool {
        let Some(carrying) = &self.overview.carrying else {
            return false;
        };
        // As it's drawn now: it gets shorter when a strip comes over or under it.
        let list = self.list_scroll.bounds();
        let is_in = carrying.far && list.contains(&carrying.at);
        let at = f32::from(carrying.at.y - list.top() - self.list_scroll.offset().y);
        let over = is_in.then(|| self.what_is_at(at)).flatten();
        let now = cx.background_executor().now();
        if let Some(carrying) = &mut self.overview.carrying
            && carrying.over != over
        {
            (carrying.over, carrying.since, carrying.is_meant) = (over, now, went);
            return true;
        }
        false
    }

    /// What stands `down` from the top of the whole list.
    fn what_is_at(&self, down: f32) -> Option<Over> {
        if self.shows() != Shows::Folders {
            return None;
        }
        let sections = self.sections(OffsetDateTime::now_utc());
        let mut at = heights(&sections).at(down)?;
        for section in &sections {
            let Some(row) = at.checked_sub(1) else {
                return section.is_top.then_some(Over::Top);
            };
            match section.entries.get(row) {
                Some(Entry::Doc(listed)) => return Some(Over::Doc(listed.doc.id)),
                Some(_) => return None,
                None => at = row - section.entries.len(),
            }
        }
        None
    }

    /// For as long as it's carried, look whether it's held somewhere.
    fn go_on_carrying(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let goes_on = this.update(cx, |this, cx| this.hold_carried(cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
    }

    /// Scroll at the edges, and open what's closed after a moment. Says whether it's still carried.
    fn hold_carried(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.carries() {
            // It was let go outside the list.
            self.stop_carrying(&[]);
            cx.notify();
            return false;
        }
        // The list may have scrolled, or changed.
        if self.look_under_carried(false, cx) {
            cx.notify();
        }
        let now = cx.background_executor().now();
        if let Some(carrying) = &mut self.overview.carrying
            && !carrying.is_meant
            && now.saturating_duration_since(carrying.since) >= SEEN_AFTER
        {
            carrying.is_meant = true;
            cx.notify();
        }
        let Some(carrying) = self.overview.carrying.as_ref().filter(|c| c.far) else {
            return true;
        };
        let is_held = now.saturating_duration_since(carrying.since) >= OPENS_AFTER;
        let by = by_the_edge(carrying.at, self.list_scroll.bounds());
        let held = match carrying.over {
            Some(Over::Doc(doc)) if is_held && doc != carrying.doc => Some(doc),
            _ => None,
        };
        if by != 0.0 {
            let most = f32::from(self.list_scroll.max_offset().y);
            let down = -f32::from(self.list_scroll.offset().y);
            let to = (down + by).clamp(0.0, most.max(0.0));
            if to != down {
                self.list_scroll.set_offset(point(px(0.0), px(-to)));
                cx.notify();
            }
        }
        if let Some(doc) = held
            && !self.opened.contains(&doc)
            && self.lines().any(|l| l.doc.id == doc && l.holds > 0)
        {
            self.opened.insert(doc);
            if let Some(carrying) = &mut self.overview.carrying {
                carrying.opened.push(doc);
            }
            cx.notify();
        }
        true
    }

    fn let_go_in_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.look_under_carried(false, cx);
        // Where the button came up, should that be further than it was last seen.
        let at = window.mouse_position();
        if let Some(carrying) = &mut self.overview.carrying {
            carrying.at = at;
            carrying.far |= far(carrying.start, at);
        }
        self.look_under_carried(true, cx);
        let framed = self.overview.carrying.as_ref().and_then(|c| c.framed);
        let over = self.may_go_on().filter(|over| framed == Some(*over));
        let keep: Vec<DocId> = match over {
            Some(Over::Doc(to)) => {
                let way = self.find(to).map(|to| self.way_to(to));
                let way = way.into_iter().flatten().map(|d| d.id);
                way.chain([to]).collect()
            }
            _ => Vec::new(),
        };
        let Some(carrying) = self.stop_carrying(&keep) else {
            return;
        };
        let Some(doc) = self.find(carrying.doc).cloned() else {
            return;
        };
        match over {
            // It was a press after all.
            _ if !carrying.far => self.press(doc, cx),
            Some(Over::Doc(to)) => self.let_go_on(doc, Some(to), cx),
            Some(Over::Top) => self.let_go_on(doc, None, cx),
            None => {}
        }
    }
}

/// How far to scroll down a `list` with the pointer `at` its top or bottom, or past them.
fn by_the_edge(at: Point<Pixels>, list: Bounds<Pixels>) -> f32 {
    if at.x < list.left() || at.x > list.right() {
        return 0.0;
    }
    let into = |from_edge: Pixels| ((EDGE - f32::from(from_edge)) / EDGE).clamp(0.0, 1.0);
    let (up, down) = (into(at.y - list.top()), into(list.bottom() - at.y));
    (down - up) * FASTEST
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;
    use crate::ui::list::Heights;

    #[test]
    fn it_scrolls_only_at_the_edges_and_faster_the_closer() {
        let list = Bounds::new(point(px(100.0), px(100.0)), size(px(400.0), px(300.0)));
        let by = |x: f32, y: f32| by_the_edge(point(px(x), px(y)), list);
        assert_eq!((by(200.0, 250.0), by(200.0, 137.0)), (0.0, 0.0));
        assert!(by(200.0, 390.0) > by(200.0, 370.0) && by(200.0, 370.0) > 0.0);
        assert!(by(200.0, 110.0) < by(200.0, 130.0) && by(200.0, 130.0) < 0.0);
        // Past them it goes on, but not beside the list.
        assert_eq!((by(200.0, 20.0), by(200.0, 900.0)), (-FASTEST, FASTEST));
        assert_eq!((by(20.0, 110.0), by(600.0, 390.0)), (0.0, 0.0));
    }

    #[test]
    fn a_row_is_found_by_how_far_down_it_is() {
        let rows = Heights::new([36.0, 32.0, 32.0]);
        let at = [-1.0, 0.0, 35.9, 36.0, 99.9, 100.0].map(|down| rows.at(down));
        assert_eq!(at, [None, Some(0), Some(0), Some(1), Some(2), None]);
    }
}
