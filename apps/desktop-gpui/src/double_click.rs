//! What a double-click is on. The first click does what it always does, at once; the second
//! does more only on the same thing, not on what the first one brought under the pointer.
//! `docs/design/README.md` lists them all.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement as _, MouseDownEvent, Styled as _, canvas,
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

/// What the last press clicked, if it was the first of what may be a double-click.
#[derive(Default)]
pub(crate) struct FirstClick(Option<On>);

impl FirstClick {
    /// `click` was on `on`: whether it makes a double-click with the one before. A third
    /// does nothing more, and keys never make one.
    pub(crate) fn doubled_by(&mut self, click: &ClickEvent, on: On) -> bool {
        let ClickEvent::Mouse(press) = click else {
            return false;
        };
        let first = self.0.take();
        if press.down.click_count == 1 {
            self.0 = Some(on);
        }
        press.down.click_count == 2 && first == Some(on)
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
                window.on_mouse_event(move |press: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() && press.click_count == 1 {
                        let _ = shell.update(cx, |shell, _| shell.first_click.0 = None);
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }
}
