//! A press on a panel: its page follows at once, an answer only for you shows on it, and one
//! that's a message in the chat opens there (`take_there`).

use std::time::{Duration, Instant};

use gpui::{App, Bounds, Context, IntoElement, Pixels, Point, Window};
use yapp_client_core::ClientError;
use yapp_client_core::interactions::{InteractionTarget, WidgetButton};
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, MessageId};

use super::OpenPanel;
use super::buttons::held_still;
use crate::app_widgets::BotPress;
use crate::escape::{Layer, topmost};
use crate::shell::Shell;

/// For how long after a press, and after its answer, a changed page is taken to be its doing: then it's fetched at
/// once.
pub(super) const A_PRESS_COUNTS: Duration = Duration::from_secs(10);
/// How long someone waits on the panel for the message that answers them.
const COMES_WITHIN: Duration = Duration::from_secs(10);

/// The mouse is down on a button since here.
pub(super) struct Pressing {
    press: BotPress,
    from: Point<Pixels>,
    /// Where that button was.
    place: Option<Bounds<Pixels>>,
}

/// Your last press on the open panel.
pub(super) struct Press {
    button: WidgetButton,
    /// Since when; once it's answered, since then.
    at: Instant,
    answered: bool,
}

/// The message to go to once it's here.
pub(super) struct Going {
    message: MessageId,
    since: Instant,
}

impl Shell {
    /// The open panel, if `button` is on it.
    fn panel_with(&mut self, button: &WidgetButton) -> Option<&mut OpenPanel> {
        let open = self.panels.open.as_mut();
        open.filter(|open| open.key == button.place())
    }

    /// What finds out where `button` is, if it's on the open panel.
    pub(crate) fn mark_button(&self, button: &WidgetButton) -> Option<impl IntoElement + use<>> {
        let open = self.panels.open.as_ref();
        let open = open.filter(|open| open.key == button.place())?;
        Some(open.buttons.mark(button, &open.scroll))
    }

    /// The mouse went down on a button, at `from`. On the open panel it's kept: the button
    /// may move away under the pointer before it's let go. One that just came there instead
    /// of another isn't pressed.
    pub(crate) fn press_begins(
        &mut self,
        press: &BotPress,
        from: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let now = cx.background_executor().now();
        let Some(open) = self.panel_with(&press.at) else {
            return;
        };
        let pointer = from - open.scroll.offset();
        open.pressing = (!open.buttons.too_soon(&press.at, pointer, now)).then(|| Pressing {
            press: press.clone(),
            from,
            place: open.buttons.place(&press.at),
        });
    }

    /// The mouse goes down somewhere on the open panel: what it was down on is over.
    pub(super) fn press_ends(&mut self) {
        if let Some(open) = &mut self.panels.open {
            open.pressing = None;
        }
    }

    /// A button was clicked, or pressed with a key. On the open panel a click counts if it
    /// began as a press.
    pub(crate) fn press_clicked(
        &mut self,
        press: &BotPress,
        with_keys: bool,
        cx: &mut Context<Self>,
    ) {
        let open = self.panel_with(&press.at);
        let began = open.is_none_or(|open| open.pressing.take().is_some());
        if began || with_keys {
            self.press_bot_button(press.clone(), cx);
        }
    }

    /// The mouse was let go `at` a place, over the open panel or not. If it's where a press
    /// began and its button moved away or went, that one is pressed, whatever is there now.
    /// From a button that stayed, the pointer was taken off to not press it.
    pub(super) fn press_let_go(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let open = self.panels.open.as_mut();
        let Some((pressing, buttons)) =
            open.and_then(|open| Some((open.pressing.take()?, open.buttons.clone())))
        else {
            return;
        };
        let Pressing { press, from, place } = pressing;
        if held_still(from, at) && buttons.place(&press.at) != place {
            self.press_bot_button(press, cx);
        }
    }

    /// Press a button in a widget or on the open panel.
    pub(crate) fn press_bot_button(&mut self, press: BotPress, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let button = press.at.clone();
        let BotPress { at, bot, said } = press;
        let job = (self.rt).spawn(async move { client.press_widget(at, &bot, &said).await });
        let place = button.place();
        let open = self.panels.open.as_mut();
        let Some(open) = open.filter(|open| open.key == place) else {
            return self.sent_to_app(job, cx);
        };
        open.pressed = Some(Press {
            button,
            at: Instant::now(),
            answered: false,
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                this.redraw_when_interactions_change(cx);
                if let Err(e) = result {
                    this.press_refused(&e, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The server didn't take your press.
    pub(super) fn press_refused(&mut self, e: &ClientError, cx: &mut Context<Self>) {
        let line = if matches!(e, ClientError::NotFound) {
            // The button, its row or the whole panel went while you pressed.
            self.ask_for_page(true, cx);
            "That just changed".to_owned()
        } else {
            let why = crate::errors::user_message(e, "the server");
            format!("Not sent to the app. {why}")
        };
        self.show_toast(line, None, cx);
    }

    /// What was pressed in `channel` goes on. Once your press on the open panel is answered,
    /// its page may be another.
    pub(crate) fn press_goes_on(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let open = self.panels.open.as_mut().filter(|open| open.in_sight);
        let Some(press) = open.and_then(|open| open.pressed.as_mut()) else {
            return;
        };
        let target = InteractionTarget::WidgetButton(press.button.clone());
        if press.button.channel == channel
            && !press.answered
            && self.client.interaction(&target).is_none()
        {
            (press.answered, press.at) = (true, Instant::now());
            self.ask_for_page(false, cx);
        }
    }

    /// The answer to your press on `panel` is `message`: go there, unless you left.
    pub(crate) fn take_there(
        &mut self,
        channel: ChannelId,
        panel: &PanelKey,
        message: MessageId,
        cx: &mut Context<Self>,
    ) {
        if self.channel != Some(channel) {
            return;
        }
        let Some(open) = self.panels.open.as_mut().filter(|open| open.key == *panel) else {
            return;
        };
        open.going = Some(Going {
            message,
            since: Instant::now(),
        });
        cx.notify();
    }

    /// Whether you're on the open panel, with nothing over it and the keys nowhere else.
    fn at_the_panel(&self, window: &Window, cx: &App) -> bool {
        let over = topmost(|layer| self.is_open(layer, cx)).is_some_and(Layer::is_over_a_panel);
        let nowhere = window.focused(cx).is_none() || self.focus.is_focused(window);
        let on_it = nowhere || self.panels.page.contains_focused(window, cx);
        on_it && !over && !self.page_open() && !self.window_covered()
    }

    /// Call with each draw: go to the message you're waiting for on a panel, if it's here.
    pub(crate) fn go_if_its_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.panels.open.as_mut();
        let Some(going) = open.and_then(|open| open.going.take()) else {
            return;
        };
        // You're doing something else, or it took too long: the caret stays where it is.
        if !self.at_the_panel(window, cx) || going.since.elapsed() > COMES_WITHIN {
            return;
        }
        match self.client.message(going.message) {
            Ok(Some(message)) => {
                self.go_to_chat(window, cx);
                self.refresh_list();
                self.reveal_row(message.local_id, cx);
                cx.notify();
            }
            Ok(None) => {
                if let Some(open) = &mut self.panels.open {
                    open.going = Some(going);
                }
            }
            Err(e) => log::warn!("reading a panel's answer: {e}"),
        }
    }
}

impl Press {
    /// The row whose button it was.
    #[cfg(test)]
    pub(super) fn row(&self) -> Option<&str> {
        self.button.row.as_deref()
    }

    /// What that button does.
    #[cfg(test)]
    pub(super) fn custom_id(&self) -> &str {
        &self.button.custom_id
    }

    /// Whether what changes now is likely its doing.
    pub(super) fn counts(&self) -> bool {
        self.at.elapsed() < A_PRESS_COUNTS
    }
}
