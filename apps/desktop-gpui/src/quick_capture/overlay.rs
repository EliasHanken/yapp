//! Choosing what to send: one of these covers each display, showing the still of it, a
//! little dimmed. Drag a rectangle, or press an arrow key for one in the middle and move
//! it from there; Enter without one takes the whole display. Esc and a right click
//! cancel, on every display at once.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, Pixels, Point, Render,
    RenderImage, Role, Size, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Window, canvas, div, img, prelude::FluentBuilder as _, px,
};

use super::region::{self, Crop, Way};
use crate::theme::Theme;

/// How far an arrow key moves or resizes the rectangle, and with Alt.
const STEP: Pixels = px(10.0);
const FINE_STEP: Pixels = px(1.0);

/// What was decided on a display, for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayEvent {
    /// Send this part of this display.
    Take(Crop),
    /// Tab: the keyboard goes to the next display.
    NextDisplay,
    /// ⌘Z: never mind this one, the last capture sent went to the wrong place.
    UndoLast,
    Cancel,
}

/// Which display this is, of how many, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Number {
    pub this: usize,
    pub of: usize,
}

pub(crate) struct Overlay {
    image: Arc<RenderImage>,
    /// The still's size in pixels.
    still: (u32, u32),
    number: Number,
    chosen: Option<Bounds<Pixels>>,
    /// Where the drag going on began.
    drag: Option<Point<Pixels>>,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<OverlayEvent> for Overlay {}

impl Focusable for Overlay {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Overlay {
    pub(crate) fn new(
        image: Arc<RenderImage>,
        still: (u32, u32),
        number: Number,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Overlay {
            image,
            still,
            number,
            chosen: None,
            drag: None,
            focus,
            theme,
        }
    }

    fn drag_from(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // The keyboard follows the display you work on.
        window.activate_window();
        self.drag = Some(at);
        self.chosen = None;
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, area: Size<Pixels>, cx: &mut Context<Self>) {
        if let Some(from) = self.drag {
            self.chosen = region::dragged(from, at, area);
            cx.notify();
        }
    }

    /// The button came up: what was dragged is taken; a click chooses nothing.
    fn let_go(&mut self, at: Point<Pixels>, area: Size<Pixels>, cx: &mut Context<Self>) {
        self.drag_to(at, area, cx);
        if self.drag.take().is_some() && self.chosen.is_some() {
            self.take(area, cx);
        }
    }

    fn take(&self, area: Size<Pixels>, cx: &mut Context<Self>) {
        cx.emit(OverlayEvent::Take(match self.chosen {
            Some(chosen) => region::crop(chosen, area, self.still),
            None => region::whole(self.still),
        }));
    }

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, held) = (&ev.keystroke, ev.is_held);
        let area = window.viewport_size();
        let way = match key.key.as_str() {
            "escape" => return cx.emit(OverlayEvent::Cancel),
            "enter" if !held => return self.take(area, cx),
            "tab" => return cx.emit(OverlayEvent::NextDisplay),
            "z" if key.modifiers.secondary(cx) && !held => return cx.emit(OverlayEvent::UndoLast),
            "left" => Way::Left,
            "right" => Way::Right,
            "up" => Way::Up,
            "down" => Way::Down,
            _ => return,
        };
        let step = if key.modifiers.alt { FINE_STEP } else { STEP };
        self.chosen = Some(match self.chosen {
            None => region::in_the_middle(area),
            Some(chosen) if key.modifiers.shift => region::resized(chosen, way, step, area),
            Some(chosen) => region::moved(chosen, way, step, area),
        });
        cx.notify();
    }

    /// What the rectangle is, in the still's pixels, for the eye and for the ear.
    fn chosen_in_words(&self, area: Size<Pixels>) -> Option<(String, String)> {
        let c = region::crop(self.chosen?, area, self.still);
        let size = format!("{} × {}", c.width, c.height);
        let spoken = format!(
            "{} by {} pixels, {} from the left, {} from the top",
            c.width, c.height, c.x, c.y
        );
        Some((size, spoken))
    }

    fn label(&self) -> String {
        let Number { this, of } = self.number;
        let next = if of > 1 {
            " Tab goes to the next display."
        } else {
            ""
        };
        format!(
            "Choose what to send, display {this} of {of}. Enter takes the whole display. Arrow \
             keys choose a part of it, with Shift they change its size.{next} Escape cancels."
        )
    }

    fn hint(&self) -> &'static str {
        match self.number.of {
            1 => "Drag to choose  ·  Enter for the whole display  ·  Esc to cancel",
            _ => {
                "Drag to choose  ·  Enter for this whole display  ·  Tab for the next  ·  Esc to cancel"
            }
        }
    }

    /// Everything but `chosen` dimmed, and a frame around it.
    fn shade(&self, chosen: Bounds<Pixels>, area: Size<Pixels>) -> Vec<AnyElement> {
        let c = self.theme.colors;
        let dim = |x, y, w, h| {
            div()
                .absolute()
                .left(x)
                .top(y)
                .w(w)
                .h(h)
                .bg(c.scrim)
                .into_any_element()
        };
        let (left, top) = (chosen.left(), chosen.top());
        let (right, bottom) = (chosen.right(), chosen.bottom());
        let height = chosen.size.height;
        let none = px(0.0);
        vec![
            dim(none, none, area.width, top),
            dim(none, bottom, area.width, area.height - bottom),
            dim(none, top, left, height),
            dim(right, top, area.width - right, height),
            div()
                .absolute()
                .left(left)
                .top(top)
                .w(chosen.size.width)
                .h(height)
                .border_1()
                .border_color(c.accent)
                .into_any_element(),
        ]
    }

    /// Words over the still, on the toast's inverted ground so they read on anything.
    fn chip(&self, words: impl Into<gpui::SharedString>) -> gpui::Div {
        let t = &self.theme;
        div()
            .px(Theme::space(3))
            .py(Theme::space(1))
            .rounded(px(t.radius.md))
            .bg(t.colors.toast)
            .text_color(t.colors.toast_text)
            .text_size(px(t.size.small))
            .child(words.into())
    }
}

/// Room for the size under the rectangle; without it, it goes inside.
const CHIP_ROOM: Pixels = px(34.0);

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.theme.colors;
        let area = window.viewport_size();
        let words = self.chosen_in_words(area);
        let status = match &words {
            Some((_, spoken)) => spoken.clone(),
            None => "Nothing chosen: Enter takes the whole display".to_owned(),
        };
        let this = cx.entity();
        // On the window, not an element: a drag goes on when it leaves the display.
        let follow = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = this.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble() && ev.pressed_button == Some(MouseButton::Left) {
                        let area = window.viewport_size();
                        moved.update(cx, |o, cx| o.drag_to(ev.position, area, cx));
                    }
                });
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase.bubble() && ev.button == MouseButton::Left {
                        let area = window.viewport_size();
                        this.update(cx, |o, cx| o.let_go(ev.position, area, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();
        div()
            .id("capture-overlay")
            .role(Role::Dialog)
            .aria_label(self.label())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.drag_from(ev.position, window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.emit(OverlayEvent::Cancel)),
            )
            .size_full()
            .relative()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .font(crate::ui_font::ui_font())
            .child(
                img(self.image.clone())
                    .object_fit(ObjectFit::Fill)
                    .absolute()
                    .size_full(),
            )
            .map(|d| match self.chosen {
                Some(chosen) => d.children(self.shade(chosen, area)),
                None => d.child(div().absolute().size_full().bg(c.scrim).opacity(0.5)),
            })
            .child(follow)
            .when_some(self.chosen.zip(words), |d, (chosen, (size, _))| {
                let below = chosen.bottom() + CHIP_ROOM <= area.height;
                let top = match below {
                    true => chosen.bottom() + px(6.0),
                    false => chosen.bottom() - CHIP_ROOM,
                };
                let left = (chosen.left() + px(4.0)).min(area.width - px(120.0));
                d.child(self.chip(size).absolute().left(left).top(top))
            })
            .child(
                div()
                    .absolute()
                    .bottom(px(48.0))
                    .w_full()
                    .flex()
                    .justify_center()
                    .when(self.drag.is_none(), |d| d.child(self.chip(self.hint()))),
            )
            .child(
                div()
                    .id("capture-chosen")
                    .role(Role::Status)
                    .aria_label(status)
                    .absolute()
                    .size(px(1.0)),
            )
    }
}
