//! A press on a panel: its page follows at once, an answer only for you shows on it, and one
//! that's a message in the chat opens there (`take_there`).

use std::time::{Duration, Instant};

use gpui::{App, Context, Pixels, Point, Window};
use yapp_client_core::ClientError;
use yapp_client_core::interactions::{InteractionTarget, WidgetButton};
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, MessageId};

use crate::app_widgets::BotPress;
use crate::escape::{Layer, topmost};
use crate::shell::Shell;

/// For how long after a press a changed page is taken to be its doing: then it's fetched at
/// once.
const A_PRESS_COUNTS: Duration = Duration::from_secs(10);
/// How long someone waits on the panel for the message that answers them.
const COMES_WITHIN: Duration = Duration::from_secs(10);

/// A pointer that moved less than this between down and up was held still.
const HELD_STILL: f64 = 6.0;

/// Your last press on the open panel.
pub(super) struct Press {
    button: WidgetButton,
    at: Instant,
    answered: bool,
}

/// The message to go to once it's here.
pub(super) struct Going {
    message: MessageId,
    since: Instant,
}

impl Shell {
    /// The mouse went down on a button, at `from`. On the open panel it's kept: the button
    /// may move away under the pointer before it's let go.
    pub(crate) fn press_begins(&mut self, press: &BotPress, from: Point<Pixels>) {
        if let Some(open) = &mut self.panels.open {
            open.pressing = (press.at.place() == open.key).then(|| (press.clone(), from));
        }
    }

    /// It was let go on that button.
    pub(crate) fn press_ends(&mut self) {
        if let Some(open) = &mut self.panels.open {
            open.pressing = None;
        }
    }

    /// The mouse was let go `at` a place, over the open panel or not. If it's where a press
    /// began, that's what is pressed, whatever is there now.
    pub(super) fn press_let_go(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let open = self.panels.open.as_mut();
        let Some((press, from)) = open.and_then(|open| open.pressing.take()) else {
            return;
        };
        if (at - from).magnitude() <= HELD_STILL {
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
        self.redraw_when_interactions_change(cx);
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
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
            press.answered = true;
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
                self.reveal_row(message.local_id);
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

    /// Whether what changes now is likely its doing.
    pub(super) fn counts(&self) -> bool {
        self.at.elapsed() < A_PRESS_COUNTS
    }
}
