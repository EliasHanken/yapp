//! When the card of a voice room is open, and where: beside the sidebar, level with its
//! room, so it covers neither that row nor the ones below.
//!
//! It opens as the pointer rests on the room, but not on the row's own Join: whoever is
//! there has found that already. It stays while the pointer is on the room or the card, or
//! on its way from one to the other, which leads over Join and out of the list
//! ([`heads_for`], as for a submenu).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, IntoElement as _, MouseExitEvent,
    MouseMoveEvent, ParentElement as _, Pixels, Point, Styled as _, Task, WeakEntity, anchored,
    canvas, deferred, div, point, px,
};
use yapp_domain::ChannelId;

use super::RoomCard;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::menu::{Side, heads_for};

/// How long the pointer rests on a room before its card opens.
const RESTS: Duration = Duration::from_millis(500);
/// How long the card stays once the pointer is off it and the room.
const LEAVES: Duration = Duration::from_millis(150);
/// The same where it stopped on its way to the card.
const STOPS: Duration = Duration::from_millis(400);
/// The room to the window's edges.
const MARGIN: Pixels = px(8.0);

/// The card, if one is open, and what the pointer is about to do about it.
#[derive(Default)]
pub(crate) struct CardBeside {
    /// The room the pointer rests on, and until when, for its card to open.
    opens: Option<(ChannelId, Task<()>)>,
    /// The room that was pressed: whoever did has done what they came for, so it opens no
    /// card until the pointer has been away.
    pressed: Option<ChannelId>,
    /// Where the pointer was last on that room.
    at: Point<Pixels>,
    open: Option<Open>,
}

struct Open {
    room: ChannelId,
    card: Entity<RoomCard>,
    /// Where both were drawn last.
    row_at: Rc<Cell<Bounds<Pixels>>>,
    card_at: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer's last place on the room or the card, and its last anywhere.
    from: Point<Pixels>,
    last: Point<Pixels>,
    /// Running while it's on neither.
    closes: Option<Task<()>>,
}

impl CardBeside {
    /// The pointer left `room`, whose card may have been about to open.
    pub(super) fn left(&mut self, room: ChannelId) {
        self.opens.take_if(|(at, _)| *at == room);
        self.pressed.take_if(|at| *at == room);
    }

    fn open_at(&self, room: ChannelId) -> Option<&Open> {
        self.open.as_ref().filter(|open| open.room == room)
    }
}

impl Shell {
    /// The pointer moved on `room`, its row or its people.
    pub(crate) fn rests_on_room(
        &mut self,
        room: ChannelId,
        moved: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let on_join = (self.pointed_at(room)).is_some_and(|join| join.is_at(moved.position));
        let beside = &mut self.card_beside;
        beside.at = moved.position;
        let done = beside.pressed == Some(room) || beside.open_at(room).is_some();
        if on_join || done || moved.dragging() {
            beside.opens = None;
        } else if beside.opens.as_ref().is_none_or(|(at, _)| *at != room) {
            let rests = cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(RESTS).await;
                let _ = shell.update(cx, |shell, cx| shell.open_room_card(room, cx));
            });
            beside.opens = Some((room, rests));
        }
    }

    /// `room` was pressed, its row or its people.
    pub(crate) fn pressed_room(&mut self, room: ChannelId, cx: &mut Context<Self>) {
        self.card_beside.opens = None;
        self.card_beside.pressed = Some(room);
        self.close_room_card(cx);
    }

    fn close_room_card(&mut self, cx: &mut Context<Self>) {
        if self.card_beside.open.take().is_some() {
            cx.notify();
        }
    }

    fn open_room_card(&mut self, room: ChannelId, cx: &mut Context<Self>) {
        self.card_beside.opens = None;
        if !self.has_room_card(room) || self.card_would_cover(cx) {
            return;
        }
        let shell = cx.entity();
        let at = self.card_beside.at;
        self.card_beside.open = Some(Open {
            room,
            card: cx.new(|cx| RoomCard::new(&shell, room, cx)),
            row_at: Rc::default(),
            card_at: Rc::default(),
            from: at,
            last: at,
            closes: None,
        });
        cx.notify();
    }

    /// With `room`'s card open, the pointer is at `now`, or what's under it moved.
    fn pointer_by_card(&mut self, room: ChannelId, now: Point<Pixels>, cx: &mut Context<Self>) {
        let on_join = (self.pointed_at(room)).is_some_and(|join| join.is_at(now));
        let Some(open) = (self.card_beside.open.as_mut()).filter(|open| open.room == room) else {
            return;
        };
        let last = std::mem::replace(&mut open.last, now);
        let card = open.card_at.get();
        if card.contains(&now) || open.row_at.get().contains(&now) && !on_join {
            open.from = now;
            open.closes = None;
            return;
        }
        let stays = match heads_for(open.from, last, now, Side::Right, card) {
            true => STOPS,
            false if open.closes.is_some() => return,
            false => LEAVES,
        };
        open.closes = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(stays).await;
            let _ = shell.update(cx, |shell, cx| shell.close_room_card(cx));
        }));
    }

    /// `room`'s card, if it's open, for its row (which must be `relative`) to draw.
    pub(crate) fn render_card_beside(
        &self,
        room: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.card_beside.open_at(room)?;
        let (row_at, card_at) = (open.row_at.clone(), open.card_at.clone());
        let follows = follow_pointer(cx.weak_entity(), room, row_at);
        let card_place = canvas(move |at, _, _| card_at.set(at), |_, _, _, _| {});
        let card = div()
            .relative()
            .child(open.card.clone())
            .child(card_place.absolute().top_0().left_0().size_full());
        let beside = anchored()
            // Out of the list, past the room beside its rows and the sidebar's line.
            .offset(point(Theme::space(3), px(0.0)))
            .snap_to_window_with_margin(MARGIN)
            .child(card);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(follows)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_full()
                        .child(deferred(beside).with_priority(1)),
                )
                .into_any_element(),
        )
    }
}

/// Notes where the row is, and tells the shell where the pointer is, on it or not, for as
/// long as this is drawn.
fn follow_pointer(
    shell: WeakEntity<Shell>,
    room: ChannelId,
    row_at: Rc<Cell<Bounds<Pixels>>>,
) -> AnyElement {
    canvas(
        move |at, _, _| row_at.set(at),
        move |_, _, window, cx| {
            let left = shell.clone();
            let tell = move |now: Point<Pixels>, cx: &mut gpui::App| {
                let _ = shell.update(cx, |shell, cx| shell.pointer_by_card(room, now, cx));
            };
            // The list may have moved under a pointer that didn't.
            let (now, told) = (window.mouse_position(), tell.clone());
            cx.defer(move |cx| told(now, cx));
            // Out of the window at once: GPUI keeps its last place inside.
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase.capture() {
                    let _ = left.update(cx, |shell, cx| shell.close_room_card(cx));
                }
            });
            window.on_mouse_event(move |moved: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    tell(moved.position, cx);
                }
            });
        },
    )
    .size_full()
    .into_any_element()
}
