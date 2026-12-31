//! What a double-click is on. The first click does what it always does, at once; the second
//! does more only on the same thing, not on what the first one brought under the pointer.
//! `docs/design/README.md` lists them all.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement as _, MouseButton, MouseDownEvent, ScrollEvent,
    Styled as _, canvas,
};
use yapp_domain::{ChannelId, UserId};

use crate::shell::Shell;

/// What can be double-clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum On {
    /// A channel's or conversation's row in the side bar.
    Row(ChannelId),
    /// Someone among the people in Details.
    Person(UserId),
}

/// What a double-click on a row would join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Joins {
    /// A voice room, whoever is there.
    Room,
    /// The call of those people in a conversation.
    Call(Vec<UserId>),
}

impl Joins {
    /// Whether it's still that one: a call is as long as someone of it is there.
    pub(crate) fn is_still(&self, now: &Joins) -> bool {
        match (self, now) {
            (Joins::Room, Joins::Room) => true,
            (Joins::Call(then), Joins::Call(now)) => then.iter().any(|p| now.contains(p)),
            _ => false,
        }
    }
}

/// A click that may be the first of a double-click.
pub(crate) struct First {
    on: On,
    /// What there was to join then.
    pub(crate) joins: Option<Joins>,
}

/// The last press, if it was a click on something that can be double-clicked.
#[derive(Default)]
pub(crate) struct FirstClick(Option<First>);

/// A press that goes further than this has slipped: from there GPUI makes it a drag of a row
/// that can be carried.
const STILL: f64 = 2.0;

impl FirstClick {
    /// `click` was on `on`, with `joins` to join there: the first click, if this one makes a
    /// double-click of it. A third does nothing more, and keys never make one. Neither does a
    /// press that slipped, nor one that brought the window to the front.
    pub(crate) fn doubled_by(
        &mut self,
        click: &ClickEvent,
        on: On,
        joins: Option<Joins>,
    ) -> Option<First> {
        let ClickEvent::Mouse(press) = click else {
            return None;
        };
        let first = self.0.take();
        let slipped = (press.up.position - press.down.position).magnitude() > STILL;
        if slipped || press.down.first_mouse {
            return None;
        }
        match press.down.click_count {
            1 => {
                self.0 = Some(First { on, joins });
                None
            }
            2 => first.filter(|first| first.on == on),
            _ => None,
        }
    }

    /// The first click, for a second that came where its row was until just now.
    pub(crate) fn take_row(&mut self) -> Option<(ChannelId, Joins)> {
        let First { on, joins } = self.0.take()?;
        match on {
            On::Row(channel) => Some((channel, joins?)),
            On::Person(_) => None,
        }
    }

    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }

    /// The lists were read again: a row that isn't there any more is forgotten.
    pub(crate) fn keep_only(&mut self, is_there: impl Fn(ChannelId) -> bool) {
        if let Some(On::Row(channel)) = self.0.as_ref().map(|first| first.on)
            && !is_there(channel)
        {
            self.forget();
        }
    }
}

impl Shell {
    /// Hears each new press in the window, whatever lies over it: a click some time ago is
    /// no part of a double-click whose first was elsewhere, or slipped into a drag.
    pub(crate) fn watch_first_clicks(&self, cx: &mut Context<Self>) -> AnyElement {
        let shell = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let scrolls = shell.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ =
                            scrolls.update(cx, |shell, _| shell.game_inside.you_did_something());
                    }
                });
                window.on_mouse_event(move |press: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() {
                        let went = shell.update(cx, |shell, cx| {
                            shell.game_inside.you_did_something();
                            if press.button == MouseButton::Left {
                                shell.mouse_down_while_asking(cx);
                            }
                            if press.click_count == 1 {
                                shell.first_click.forget();
                                shell.sidebar.pressed_anew();
                                return false;
                            }
                            let went = shell.sidebar.went_under_the_press();
                            if went {
                                shell.double_click_on_what_went(press, cx);
                            }
                            went
                        });
                        if went.unwrap_or_default() {
                            // It was meant for the sidebar, not for the page that's there now.
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }
}
