//! Dragging channels and sections. A line shows where the one you carry would go; letting
//! go there moves it, and anywhere else, or Escape, nothing happens. A press that slips a
//! little is still a press.

use gpui::{
    AppContext as _, Context, Div, DragMoveEvent, InteractiveElement, MouseButton, MouseDownEvent,
    Pixels, Point, Stateful, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    px,
};
use yapp_domain::{ChannelId, SectionId};

use super::moving::beside;
use crate::shell::Shell;
use crate::voice_host::{Carried, far};

/// What's carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cargo {
    Channel(ChannelId),
    Section(SectionId),
}

/// A channel's row or a section's name, as what's dragged.
#[derive(Clone)]
pub(super) struct ListDrag {
    pub cargo: Cargo,
    pub name: String,
}

/// The drag going on.
pub(super) struct Carrying {
    cargo: Cargo,
    start: Point<Pixels>,
    far: bool,
    /// What's drawn under the pointer: gone once it's let go, wherever that was.
    drawn: WeakEntity<Carried>,
    over: Option<Over>,
}

/// What the pointer is over, of what takes the one carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Over {
    /// A channel's row, in `section`: its upper half, or its lower.
    Channel {
        channel: ChannelId,
        section: Option<SectionId>,
        after: bool,
    },
    /// A section's name, for a channel: into the section, first. Or, with none out of
    /// sections, the place for those.
    Into(Option<SectionId>),
    /// A whole section, for another: its upper half, or its lower.
    Section { section: SectionId, after: bool },
}

impl Shell {
    /// `place`, a row or a section's name, as something to pick up.
    pub(super) fn picks_up(
        &self,
        place: Stateful<Div>,
        drag: ListDrag,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shell = cx.weak_entity();
        let place = Self::notes_press(place, cx);
        place.on_drag(drag, move |drag, _, _, cx| {
            let drag = drag.clone();
            let drawn = shell.update(cx, |this, cx| {
                let drawn = cx.new(|_| Carried::named(drag.name.clone(), this.theme));
                this.channel_list.carrying = Some(Carrying {
                    cargo: drag.cargo,
                    start: this.pressed_in_list(),
                    far: false,
                    drawn: drawn.downgrade(),
                    over: None,
                });
                drawn
            });
            drawn.unwrap_or_else(|_| cx.new(|_| Carried::nobody()))
        })
    }

    /// `place`, something to pick up, notes where it's pressed: by the time it's a drag, a
    /// quick pointer is far from there.
    pub(crate) fn notes_press(place: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let pressed = cx.listener(|this, press: &MouseDownEvent, _, _| {
            this.channel_list.pressed = press.position;
        });
        place.on_mouse_down(MouseButton::Left, pressed)
    }

    /// Where a drag that begins now was pressed.
    pub(crate) fn pressed_in_list(&self) -> Point<Pixels> {
        self.channel_list.pressed
    }

    /// Whether a channel or a section is being dragged, for Escape to call off.
    pub(crate) fn carries_from_list(&self) -> bool {
        let carrying = self.channel_list.carrying.as_ref();
        carrying.is_some_and(|c| c.drawn.upgrade().is_some())
    }

    /// Whether a channel is carried, not a section.
    pub(super) fn carries_channel(&self) -> bool {
        let carrying = self.channel_list.carrying.as_ref();
        carrying.is_some_and(|c| c.far && matches!(c.cargo, Cargo::Channel(_)))
            && self.carries_from_list()
    }

    pub(crate) fn put_back_in_list(&mut self) {
        self.channel_list.carrying = None;
    }

    /// What the one carried is over, once it counts as carried.
    pub(super) fn carried_over(&self) -> Option<Over> {
        let carrying = self.channel_list.carrying.as_ref()?;
        carrying
            .over
            .filter(|_| carrying.far && self.carries_from_list())
    }

    /// The whole list, around everything that takes what's carried: it hears of each move
    /// first, then those in it say if the pointer is over them.
    pub(super) fn takes_carried(&self, list: Div, cx: &mut Context<Self>) -> Div {
        list.on_drag_move(cx.listener(|this, e: &DragMoveEvent<ListDrag>, _, cx| {
            if let Some(carrying) = &mut this.channel_list.carrying {
                carrying.far |= far(carrying.start, e.event.position);
                carrying.over = None;
                cx.notify();
            }
        }))
        .on_drop(cx.listener(|this, _: &ListDrag, window, cx| this.let_go_in_list(window, cx)))
    }

    /// `place`, whose upper and lower half are `over(false)` and `over(true)` for the
    /// cargo it `takes`.
    pub(super) fn is_carried_over<E: InteractiveElement>(
        &self,
        place: E,
        takes: fn(Cargo) -> bool,
        over: impl Fn(bool) -> Over + 'static,
        cx: &mut Context<Self>,
    ) -> E {
        place.on_drag_move(cx.listener(move |this, e: &DragMoveEvent<ListDrag>, _, _| {
            let at = e.event.position;
            if let Some(carrying) = &mut this.channel_list.carrying
                && takes(carrying.cargo)
                && e.bounds.contains(&at)
            {
                carrying.over = Some(over(at.y > e.bounds.center().y));
            }
        }))
    }

    /// The line where the one carried would go: along the top of what it's in, or the
    /// bottom.
    pub(super) fn drop_line(&self, bottom: bool) -> Div {
        let line = div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(2.0))
            .rounded_full()
            .bg(self.theme.colors.accent);
        match bottom {
            true => line.bottom(px(-1.0)),
            false => line.top(px(-1.0)),
        }
    }

    fn let_go_in_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(carrying) = self.channel_list.carrying.take() else {
            return;
        };
        if !carrying.far && !far(carrying.start, window.mouse_position()) {
            // It was a press after all.
            return match carrying.cargo {
                Cargo::Channel(channel) => {
                    self.go_by_click(window, cx, move |this, cx| this.select_channel(channel, cx))
                }
                Cargo::Section(section) => self.toggle_fold(section, cx),
            };
        }
        if carrying.over.is_some() && self.still_changing(cx) {
            return;
        }
        match (carrying.cargo, carrying.over) {
            (Cargo::Channel(moving), Some(Over::Into(section))) => {
                let first = self.channels_of(section).first().copied();
                if first != Some(moving) {
                    self.place_channel(moving, section, first, None, cx);
                }
            }
            (
                Cargo::Channel(moving),
                Some(Over::Channel {
                    channel,
                    section,
                    after,
                }),
            ) => {
                let order = self.channels_of(section);
                if let Some(before) = beside(&order, moving, channel, after) {
                    self.place_channel(moving, section, before, None, cx);
                }
            }
            (Cargo::Section(moving), Some(Over::Section { section, after })) => {
                let order = self.section_order();
                if let Some(before) = beside(&order, moving, section, after) {
                    self.place_section(moving, before, None, cx);
                }
            }
            _ => {}
        }
    }
}
