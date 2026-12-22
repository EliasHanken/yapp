//! "Sending to # design in Acme · Undo": what became of a capture after Send, in a small
//! window at the bottom right of its display. It never takes the keyboard: you're back in
//! the app you were in. While the picture is held on this device Undo brings the card
//! back; a picture that couldn't be sent waits here until you open or discard it.

use gpui::{
    Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Render, Role, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use yapp_domain::ChannelId;

use crate::form;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, secondary_button};

/// Its window.
pub(crate) const SIZE: Size<Pixels> = Size {
    width: px(380.0),
    height: px(96.0),
};

/// How it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    /// Still only on this device.
    Held,
    /// On its way: too late to undo.
    Going,
    Sent(ChannelId),
    /// Not sent, and why: the picture is still here.
    NotSent(SharedString),
    /// No answer came, so it may be there or not: the picture is still here.
    Unsure,
    /// After the first one sent: these keys would have been quicker.
    Offer(String),
}

pub(crate) enum StatusEvent {
    Undo,
    /// Open the message it became.
    Show(ChannelId),
    /// Open the card on it again.
    Open,
    /// Close it, and drop the picture.
    Discard,
    /// Yes to the shortcut offered.
    TurnShortcutOn,
}

pub(crate) struct Status {
    /// The place, in full.
    to: String,
    state: State,
    scope: FocusHandle,
    /// The button with the keyboard may be gone: give it back to the note.
    refocus: bool,
    theme: Theme,
}

impl EventEmitter<StatusEvent> for Status {}

impl Status {
    pub(crate) fn new(to: String, state: State, theme: Theme, cx: &mut Context<Self>) -> Self {
        Status {
            to,
            state,
            scope: cx.focus_handle(),
            refocus: true,
            theme,
        }
    }

    /// Esc, once you clicked into it: undo while that's possible; it closes once sent.
    /// One that wasn't sent stays, since closing it would drop the picture.
    fn key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key != "escape" {
            return;
        }
        match self.state {
            State::Held => cx.emit(StatusEvent::Undo),
            State::Sent(_) | State::Offer(_) => cx.emit(StatusEvent::Discard),
            State::Going | State::NotSent(_) | State::Unsure => {}
        }
    }

    pub(crate) fn set(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        self.refocus = true;
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    fn words(&self) -> SharedString {
        match &self.state {
            State::Held | State::Going => format!("Sending to {}", self.to),
            State::Sent(_) => format!("Sent to {}", self.to),
            State::NotSent(why) => format!("Not sent. {why}"),
            State::Unsure => format!(
                "No answer came, so it may have been sent to {}. Sending it again won't make two.",
                self.to
            ),
            State::Offer(keys) => format!("Send part of your screen from any app with {keys}?"),
        }
        .into()
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            // Inside this window only: it doesn't take the keyboard from another app.
            let scope = self.scope.clone();
            window.defer(cx, move |window, cx| window.focus(&scope, cx));
        }
        let t = self.theme;
        let c = t.colors;
        let words = self.words();
        let actions =
            match &self.state {
                State::Held => vec![
                    secondary_button("capture-undo", "Undo", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Undo))),
                ],
                State::Going => Vec::new(),
                State::Sent(channel) => {
                    let channel = *channel;
                    vec![ghost_button("capture-show", "Show message", &t).on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(StatusEvent::Show(channel))),
                    )]
                }
                State::Offer(_) => vec![
                    ghost_button("capture-offer-no", "Not now", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Discard))),
                    secondary_button("capture-offer-yes", "Turn on", &t)
                        .aria_label("Turn the shortcut on")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::TurnShortcutOn))),
                ],
                State::NotSent(_) | State::Unsure => vec![
                    ghost_button("capture-throw-away", "Discard", &t)
                        .aria_label("Discard the picture")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Discard))),
                    secondary_button("capture-open", "Open", &t)
                        .aria_label("Open the picture again")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusEvent::Open))),
                ],
            };
        form::trap_focus(div().id("capture-note"), &self.scope)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .p(Theme::space(3))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .bg(c.panel)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .font(crate::ui_font::ui_font())
            .child(
                div()
                    .id("capture-status")
                    .role(Role::Status)
                    .aria_label(words.clone())
                    .flex_1()
                    .min_w_0()
                    .line_clamp(4)
                    .child(words),
            )
            .children(actions)
    }
}
