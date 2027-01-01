//! Dragging someone in a voice list onto another room. The rooms that can take them light
//! up and the others say why not; letting go on one moves them, and anywhere else, or
//! Escape, nothing happens. A press that slips a little is still a press: nothing lights
//! up or moves until the pointer has gone [`FAR`] from where it began.
//!
//! Dragging yourself is joining the room you drop yourself on.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, Div, DragMoveEvent, Entity, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, SharedString,
    Stateful, Styled as _, WeakEntity, Window, div, point, px,
};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;

use super::CantTake;
use crate::blocking::shown_name;
use crate::shell::Shell;
use crate::theme::Theme;

/// How far a press goes before it counts as dragging.
const FAR: f64 = 8.0;

/// Whether the pointer at `now` has gone far enough from `start`.
pub(crate) fn far(start: Point<Pixels>, now: Point<Pixels>) -> bool {
    (now - start).magnitude() >= FAR
}

/// Someone in a voice list, as what's dragged.
#[derive(Clone)]
pub(crate) struct PersonDrag {
    pub user: UserDto,
    /// The room they're in.
    pub from: ChannelId,
}

/// The drag going on.
pub(crate) struct PersonDragging {
    who: PersonDrag,
    start: Point<Pixels>,
    far: bool,
    /// What's drawn under the pointer: gone once it's let go, wherever that was.
    carried: WeakEntity<Carried>,
}

/// How a voice room looks while someone is dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Landing {
    Takes,
    Cant(CantTake),
}

/// The name under the pointer.
pub(crate) struct Carried {
    name: SharedString,
    theme: Theme,
    /// From where what's dragged would be drawn to where the name is.
    aside: Point<Pixels>,
}

impl Carried {
    pub(crate) fn named(name: impl Into<SharedString>, theme: Theme) -> Self {
        Carried {
            name: name.into(),
            theme,
            aside: Point::default(),
        }
    }

    /// Beside and under the pointer, which is `pressed` from the corner of what's dragged: so what
    /// it's over can be read. For a row as wide as the window, which was pressed anywhere.
    pub(crate) fn by_the_pointer(mut self, pressed: Point<Pixels>) -> Self {
        self.aside = pressed + point(px(12.0), px(14.0));
        self
    }

    /// Drawn for a drag nothing takes, once the app's view is gone.
    pub(crate) fn nobody() -> Self {
        Carried {
            name: SharedString::default(),
            theme: Theme::load(true),
            aside: Point::default(),
        }
    }
}

impl Render for Carried {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .ml(self.aside.x)
            .mt(self.aside.y)
            .px(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(t.colors.accent)
            .bg(t.colors.panel)
            .text_color(t.colors.text)
            .text_size(px(t.size.small))
            .shadow_lg()
            .child(self.name.clone())
    }
}

/// `words` over the right end of a row while something is dragged over the list: what letting go
/// there does, or why it can't.
pub(crate) fn landing_words(words: impl IntoElement, color: Hsla, t: &Theme) -> Div {
    div()
        .absolute()
        .top(px(4.0))
        .right(Theme::space(2))
        .px(px(6.0))
        .rounded(px(t.radius.xs))
        .bg(t.colors.panel)
        .text_size(px(t.size.caption))
        .text_color(color)
        .child(words)
}

impl Shell {
    /// Whether `user`, in a voice room, can be dragged to another: you, and those you may
    /// move.
    pub(crate) fn may_drag(&self, user: UserId) -> bool {
        self.client.server_has_voice_host()
            && (user == self.client.user_id() || self.guest(user).is_some_and(|g| g.powers.move_to))
    }

    /// `who`, pressed a moment ago, is picked up; what's drawn under the pointer.
    pub(crate) fn pick_up(&mut self, who: PersonDrag, cx: &mut Context<Self>) -> Entity<Carried> {
        self.prepare_rooms(who.from, cx);
        let carried = Carried::named(shown_name(&who.user).to_owned(), self.theme);
        let carried = cx.new(|_| carried);
        self.person_dragging = Some(PersonDragging {
            who,
            start: self.pressed_in_list(),
            far: false,
            carried: carried.downgrade(),
        });
        carried
    }

    pub(crate) fn person_dragged(&mut self, e: &DragMoveEvent<PersonDrag>, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.person_dragging
            && !drag.far
            && far(drag.start, e.event.position)
        {
            drag.far = true;
            cx.notify();
        }
    }

    /// The drag going on, once it counts as one.
    fn dragging(&self) -> Option<&PersonDragging> {
        let drag = self.person_dragging.as_ref()?;
        (drag.far && self.carries_someone()).then_some(drag)
    }

    /// How each voice room beside the dragged person's looks now.
    pub(crate) fn landings(&self) -> HashMap<ChannelId, Landing> {
        let Some(drag) = self.dragging() else {
            return Default::default();
        };
        let rooms = self.rooms_for(drag.who.user.id, drag.who.from);
        let landing = |cant: Option<CantTake>| cant.map_or(Landing::Takes, Landing::Cant);
        rooms
            .into_iter()
            .map(|r| (r.channel, landing(r.cant)))
            .collect()
    }

    /// Whether someone is being dragged, for Escape to call off.
    pub(crate) fn carries_someone(&self) -> bool {
        let drag = self.person_dragging.as_ref();
        drag.is_some_and(|drag| drag.carried.upgrade().is_some())
    }

    pub(crate) fn put_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.person_dragging = None;
        self.put_back_in_list();
        self.stage_look.put_tile_back();
        if let Some(page) = self
            .docs_in_sight()
            .filter(|p| p.read(cx).carries())
            .cloned()
        {
            page.update(cx, |page, cx| page.put_back(window, cx));
        }
        cx.stop_active_drag(window);
        cx.notify();
    }

    /// `place`, a voice room's row with the people in it, as somewhere to let someone go;
    /// `landing` says how it looks while someone is dragged. Nothing on it moves.
    pub(crate) fn landing_place(
        &self,
        place: Stateful<Div>,
        room: ChannelId,
        landing: Option<Landing>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let place = place
            .debug_selector(|| format!("voice-room-{room}"))
            .relative()
            .rounded(px(t.radius.sm))
            .on_drop(cx.listener(move |this, who: &PersonDrag, _, cx| {
                this.dropped_on(who, room, cx);
            }));
        match landing {
            None => place,
            Some(Landing::Takes) => place
                .bg(t.colors.hover)
                .drag_over::<PersonDrag>(move |s, _, _, _| s.bg(t.colors.selected)),
            Some(Landing::Cant(_)) => place.opacity(0.6),
        }
    }

    /// Over the right end of a voice room's row while someone is dragged: that they can
    /// be let go here, or why not.
    pub(crate) fn landing_note(&self, landing: Option<Landing>) -> Option<AnyElement> {
        let t = self.theme;
        let (note, color) = match landing? {
            Landing::Takes => ("Move here", t.colors.text),
            Landing::Cant(cant) => (cant.why(), t.colors.muted),
        };
        Some(landing_words(note, color, &t).into_any_element())
    }

    /// `who` was let go on the voice room `room`. Only once the rooms showed who takes them:
    /// a press that slipped far at once moves nobody, as there's no undoing it.
    pub(crate) fn dropped_on(&mut self, who: &PersonDrag, room: ChannelId, cx: &mut Context<Self>) {
        let went_far = self.person_dragging.take().is_some_and(|drag| drag.far);
        cx.notify();
        if !went_far {
            return;
        }
        let rooms = self.rooms_for(who.user.id, who.from);
        let Some(target) = rooms.into_iter().find(|r| r.channel == room) else {
            return;
        };
        if let Some(cant) = target.cant {
            self.say_cant_take(shown_name(&who.user), room, cant, cx);
        } else if who.user.id == self.client.user_id() {
            self.join_voice(room, cx);
        } else {
            self.move_person(&who.user, who.from, room, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::point;

    use super::*;

    #[test]
    fn a_press_that_slips_a_few_pixels_isnt_a_drag() {
        let start = point(px(100.0), px(100.0));
        assert!(!far(start, start));
        assert!(!far(start, point(px(104.0), px(105.0))));
        assert!(far(start, point(px(100.0), px(108.0))));
        assert!(far(start, point(px(93.0), px(93.0))), "any way it goes");
    }
}
