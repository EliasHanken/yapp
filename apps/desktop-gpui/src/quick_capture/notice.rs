//! The cards that come instead of a picture: before macOS is asked to let YAPP see the
//! screen, when it isn't allowed to, and when a picture couldn't be taken.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Render, Role, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::form;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};

/// Its window.
pub(crate) const SIZE: Size<Pixels> = Size {
    width: px(460.0),
    height: px(210.0),
};

/// Which one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum About {
    /// Before the system's own prompt, once: what it will ask and why.
    Asking,
    /// Not allowed. With the shortcut on, it can be turned off here.
    Refused { shortcut: bool },
    /// No picture came, and why.
    Failed(SharedString),
}

pub(crate) enum NoticeEvent {
    /// Go on to the system's prompt.
    Ask,
    OpenSystemSettings,
    TurnShortcutOff,
    Close,
}

pub(crate) struct Notice {
    about: About,
    scope: FocusHandle,
    theme: Theme,
}

impl EventEmitter<NoticeEvent> for Notice {}

impl Focusable for Notice {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.scope.clone()
    }
}

impl Notice {
    pub(crate) fn new(
        about: About,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = cx.focus_handle();
        window.focus(&scope, cx);
        Notice {
            about,
            scope,
            theme,
        }
    }

    fn title(&self) -> &'static str {
        match self.about {
            About::Asking => "Send part of your screen",
            About::Refused { .. } => "YAPP isn't allowed to see your screen",
            About::Failed(_) => "No picture was taken",
        }
    }

    fn words(&self) -> SharedString {
        match &self.about {
            About::Asking => "macOS will ask to let YAPP record your screen. YAPP only looks \
                              when you start a capture, and nothing is sent until you pick \
                              where it goes."
                .into(),
            About::Refused { .. } => {
                "Allow YAPP under Privacy & Security, Screen Recording, in System \
                               Settings. macOS may need YAPP to restart after that."
                    .into()
            }
            About::Failed(why) => why.clone(),
        }
    }

    /// The button Enter presses, and what it does.
    fn main_action(&self) -> Option<(&'static str, NoticeEvent)> {
        match self.about {
            About::Asking => Some(("Continue", NoticeEvent::Ask)),
            About::Refused { .. } => {
                Some(("Open System Settings", NoticeEvent::OpenSystemSettings))
            }
            About::Failed(_) => None,
        }
    }

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(NoticeEvent::Close),
            // On the card itself; on a button, Enter is that button's.
            "enter" if !ev.is_held && self.scope.is_focused(window) => {
                let event = self.main_action().map_or(NoticeEvent::Close, |(_, e)| e);
                cx.emit(event);
            }
            _ => {}
        }
    }
}

impl Render for Notice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let (title, words) = (self.title(), self.words());
        let close = match self.about {
            About::Asking => "Not now",
            _ => "Close",
        };
        let buttons = div()
            .flex()
            .justify_end()
            .gap(Theme::space(2))
            .when(
                matches!(self.about, About::Refused { shortcut: true }),
                |d| {
                    d.child(
                        ghost_button("capture-notice-off", "Turn the shortcut off", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(NoticeEvent::TurnShortcutOff)),
                        ),
                    )
                },
            )
            .child(
                secondary_button("capture-notice-close", close, &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NoticeEvent::Close))),
            )
            .children(self.main_action().map(|(label, _)| {
                primary_button("capture-notice-go", label, true, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some((_, event)) = this.main_action() {
                            cx.emit(event);
                        }
                    },
                ))
            }));
        form::trap_focus(div().id("capture-notice"), &self.scope)
            .role(Role::Dialog)
            .aria_label(title)
            .aria_description(words.clone())
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .bg(c.panel)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .font(crate::ui_font::ui_font())
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().flex_1().text_color(c.soft).child(words))
            .child(buttons)
    }
}
