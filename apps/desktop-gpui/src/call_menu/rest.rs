//! When a button's quick settings open and close by the pointer alone.
//!
//! They open once it has rested on the button for a moment; while a panel is open, the next
//! button's opens at once. It stays while the pointer is on the button, on the panel or on
//! its way there, whatever it crosses, and closes a moment after it left or stopped. A press
//! inside pins it: from then
//! on it's a menu like any other ([`ContextMenu::rested`](crate::ui::menu::ContextMenu::rested)).
//!
//! It must never be in the way. Nothing opens after a press on the button until the pointer
//! has been away, during a drag, over something else that's open, or while you write.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, MouseButton, MouseExitEvent,
    MouseMoveEvent, ParentElement as _, Pixels, Point, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, canvas, div,
};

use super::{CallMenu, MenuFrom};
use crate::call_bar::Button;
use crate::escape::Layer;
use crate::shell::Shell;
use crate::ui::menu;

/// How long the pointer rests on a button before its panel opens.
const RESTS: Duration = Duration::from_millis(350);
/// How long the panel stays once the pointer is off both.
const LEAVES: Duration = Duration::from_millis(200);
/// How long it stays once the pointer, on its way to it, stopped.
const STOPS: Duration = Duration::from_millis(400);
/// How long after it headed for the panel a step aside is still a hand that shakes.
const TURNS: Duration = Duration::from_millis(100);
/// How long after the last letter you're still writing.
const WRITES: Duration = Duration::from_secs(1);

/// What the pointer is about to do.
#[derive(Default)]
pub(super) struct Rest {
    /// The button it rests on, whose panel opens when this ends.
    opens: Option<(MenuFrom, Task<()>)>,
    /// Running while it's off the open panel and its button.
    closes: Option<Task<()>>,
    /// The button the pointer is on, whatever is over it.
    on: Option<MenuFrom>,
    /// Where it was last on the open panel's button, and where it was last.
    from: Point<Pixels>,
    last: Point<Pixels>,
    /// It's on its way to the open panel.
    heads: bool,
    /// When it last was.
    headed: Option<Instant>,
    /// Closes the panel on Escape, wherever the keys are.
    escape: Option<Subscription>,
    /// The button that was used: its panel waits until the pointer has been away.
    used: Option<MenuFrom>,
    /// When you last wrote in a message.
    wrote: Option<Instant>,
}

impl Rest {
    /// `from`'s menu was asked for: closed again, it doesn't come back by itself.
    pub(super) fn opened(&mut self, from: MenuFrom) {
        (self.opens, self.closes) = (None, None);
        self.used = Some(from);
    }

    /// The pointer is off `from`.
    fn left(&mut self, from: MenuFrom) {
        self.on.take_if(|at| *at == from);
        self.used.take_if(|at| *at == from);
    }
}

impl CallMenu {
    /// Closes a panel that's open only by the pointer. Whether there was one.
    fn close_rested(&mut self) -> bool {
        self.rest.closes = None;
        let rested = self.menu.is_rested();
        if rested {
            self.menu.dismiss();
        }
        rested
    }

    /// You began, stopped or got louder: many times a second, so only what shows it is
    /// drawn again.
    pub(crate) fn speaking_changed(&self, cx: &mut Context<Shell>) {
        if matches!(self.open_for(), Some(from) if from.button() == Button::Microphone) {
            self.loudness.update(cx, |_, cx| cx.notify());
        }
    }
}

impl Shell {
    /// `el`, the button `from`, opens its panel as the pointer rests on it.
    pub(super) fn opens_at_rest(
        &self,
        from: MenuFrom,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        el.on_mouse_move(
            cx.listener(move |this, moved, window, cx| {
                this.rests_on_button(from, moved, window, cx)
            }),
        )
        .on_hover(cx.listener(move |this, over: &bool, _, _| {
            if !over {
                (this.call_bar.menu.rest.opens).take_if(|(at, _)| *at == from);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, _| this.call_bar.menu.rest.opened(from)),
        )
        .child(tells_when_left(from, cx))
    }

    fn rests_on_button(
        &mut self,
        from: MenuFrom,
        moved: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = &mut self.call_bar.menu;
        let open = menu.open_for();
        let dragged = moved.pressed_button.is_some() || cx.has_active_drag();
        if dragged || menu.rest.used == Some(from) || open == Some(from) {
            menu.rest.opens = None;
        } else if menu.menu.is_rested() && menu.rest.heads {
            // Only crossing it, if it goes on.
            self.opens_after(STOPS, from, window, cx);
        } else if menu.menu.is_rested() {
            let now = cx.background_executor().now();
            let since = menu.rest.headed.map(|at| now.duration_since(at));
            match since.and_then(|since| TURNS.checked_sub(since)) {
                Some(left) if !left.is_zero() => self.opens_after(left, from, window, cx),
                _ => self.open_rested(from, window, cx),
            }
        } else if open.is_none() && menu.rest.opens.as_ref().is_none_or(|(at, _)| *at != from) {
            self.opens_after(RESTS, from, window, cx);
        }
    }

    fn opens_after(
        &mut self,
        rests: Duration,
        from: MenuFrom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rests = cx.spawn_in(window, async move |shell, cx| {
            cx.background_executor().timer(rests).await;
            let _ = shell.update_in(cx, |shell, window, cx| {
                shell.call_bar.menu.rest.opens = None;
                if shell.has_quick(from) && !shell.would_be_in_the_way(window, cx) {
                    shell.open_rested(from, window, cx);
                }
            });
        });
        self.call_bar.menu.rest.opens = Some((from, rests));
    }

    fn open_rested(&mut self, from: MenuFrom, window: &mut Window, cx: &mut Context<Self>) {
        self.look_for_devices(cx);
        let hears_escape = self.closes_on_escape(window, cx);
        let menu = &mut self.call_bar.menu;
        let rest = &mut menu.rest;
        (rest.opens, rest.closes) = (None, None);
        (rest.heads, rest.headed) = (false, None);
        (rest.from, rest.last) = (window.mouse_position(), window.mouse_position());
        rest.escape = Some(hears_escape);
        menu.menu.rested(from);
        cx.notify();
    }

    /// Escape closes the panel before anything else hears it: it's over all the rest, and the
    /// keys may be in a message, a terminal or a game.
    fn closes_on_escape(&self, window: &Window, cx: &mut Context<Self>) -> Subscription {
        let (shell, here) = (cx.weak_entity(), window.window_handle());
        cx.intercept_keystrokes(move |key, window, cx| {
            let escape = key.keystroke.key == "escape" && !key.keystroke.modifiers.modified();
            if !escape || window.window_handle() != here {
                return;
            }
            let closed = shell.update(cx, |shell, cx| {
                let from = shell.call_bar.menu.open_for();
                let closed = shell.close_rested_panel(cx);
                if closed {
                    shell.call_bar.menu.rest.used = from;
                }
                closed
            });
            if closed.unwrap_or(false) {
                cx.stop_propagation();
            }
        })
    }

    /// Whether a panel that opens by itself would be: over something else that's open, in a
    /// drag, or while you write.
    fn would_be_in_the_way(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let now = cx.background_executor().now();
        let wrote = self.call_bar.menu.rest.wrote;
        let writes = wrote.is_some_and(|at| now.duration_since(at) < WRITES);
        writes || self.something_else_is_open(window, cx)
    }

    /// Whether something else is open, or dragged, that a panel only the pointer opened makes
    /// way for.
    pub(super) fn something_else_is_open(&self, window: &Window, cx: &gpui::App) -> bool {
        // An open menu has the keys.
        let mut keyed = window.context_stack().into_iter();
        let in_a_menu = keyed.any(|context| context.contains(menu::KEY_CONTEXT));
        let open = [
            Layer::Carried,
            Layer::Actions,
            Layer::ProfileCard,
            Layer::SendMenu,
            Layer::AddMenu,
            Layer::FormatMenu,
            Layer::CallDetails,
            Layer::Sounds,
        ];
        in_a_menu
            || cx.has_active_drag()
            || self.window_covered()
            || open.into_iter().any(|layer| self.is_open(layer, cx))
    }

    /// You wrote something in a message: a panel only the pointer opened goes.
    pub(crate) fn wrote_a_message(&mut self, cx: &mut Context<Self>) {
        let menu = &mut self.call_bar.menu;
        menu.rest.wrote = Some(cx.background_executor().now());
        self.close_rested_panel(cx);
    }

    /// Whether a panel only the pointer opened was there to close.
    pub(crate) fn close_rested_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.call_bar.menu.close_rested();
        if closed {
            cx.notify();
        }
        closed
    }

    /// With a panel open by the pointer, that is at `now`, or what's under it moved.
    fn pointer_by_panel(&mut self, now: Point<Pixels>, cx: &mut Context<Self>) {
        let menu = &mut self.call_bar.menu;
        let rest = &mut menu.rest;
        rest.heads = false;
        if !menu.menu.is_rested() {
            rest.closes = None;
            return;
        }
        let last = std::mem::replace(&mut rest.last, now);
        if rest.on.is_some() && rest.on == menu.menu.target().copied() {
            rest.from = now;
            rest.closes = None;
            return;
        }
        if menu.menu.holds(now) {
            rest.closes = None;
            return;
        }
        rest.heads = menu.menu.is_headed_for(rest.from, last, now);
        if rest.heads {
            rest.headed = Some(cx.background_executor().now());
        }
        let stays = match rest.heads {
            true => STOPS,
            false if rest.closes.is_some() => return,
            false => LEAVES,
        };
        rest.closes = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(stays).await;
            let _ = shell.update(cx, |shell, cx| shell.close_rested_panel(cx));
        }));
    }
}

/// Fills the button `from`, and says whether the pointer is on it. Not `on_hover`, which also
/// says so when a dialog comes over the button, and says nothing when it goes under that.
fn tells_when_left(from: MenuFrom, cx: &Context<Shell>) -> impl IntoElement + use<> {
    let shell = cx.weak_entity();
    let tells = canvas(
        |_, _, _| {},
        move |button, _, window, _| {
            let out = shell.clone();
            window.on_mouse_event(move |moved: &MouseMoveEvent, phase, _, cx| {
                // With the mouse down it's still the same press.
                if !phase.capture() || moved.pressed_button.is_some() {
                    return;
                }
                let on = button.contains(&moved.position);
                let _ = shell.update(cx, |shell, _| match on {
                    true => shell.call_bar.menu.rest.on = Some(from),
                    false => shell.call_bar.menu.rest.left(from),
                });
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase.capture() {
                    let _ = out.update(cx, |shell, _| shell.call_bar.menu.rest.left(from));
                }
            });
        },
    );
    tells.absolute().inset_0()
}

/// `panel`, which the pointer opened, with the shell told where the pointer is for as long as
/// it's drawn.
pub(super) fn followed(panel: AnyElement, cx: &Context<Shell>) -> AnyElement {
    let shell = cx.weak_entity();
    let follows = canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let left = shell.clone();
            let tell = move |now: Point<Pixels>, cx: &mut gpui::App| {
                let _ = shell.update(cx, |shell, cx| shell.pointer_by_panel(now, cx));
            };
            // The panel may have changed under a pointer that didn't move.
            let (now, told) = (window.mouse_position(), tell.clone());
            cx.defer(move |cx| told(now, cx));
            // Out of the window at once: GPUI keeps its last place inside.
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase.capture() {
                    let _ = left.update(cx, |shell, cx| shell.close_rested_panel(cx));
                }
            });
            window.on_mouse_event(move |moved: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    tell(moved.position, cx);
                }
            });
        },
    );
    div()
        .absolute()
        .inset_0()
        .child(follows.absolute().size_0())
        .child(panel)
        .into_any_element()
}
