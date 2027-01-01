//! "Your camera": yourself, large and live, with the camera, what's behind you, and the
//! button that turns it on in your call. The camera button opens it the first time, and
//! every time if you chose that in Settings; the camera's menu (`call_menu.rs`), the actions
//! palette and Settings › Video open it whenever you like. While your camera is on in a
//! call it shows what people there get of you. Closing it lets go of the camera, unless a
//! call has it.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallState, PreviewOf, ShareFrame, YourCamera};
use yapp_domain::ChannelId;

use crate::camera_choice::CameraChoice;
use crate::camera_pane::{CameraPane, PANE_WIDTH};
use crate::effects_picker::{EffectsPicker, PICKER_WIDTH};
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;
use crate::ui::icon_button::icon_button;
use crate::ui::over_buttons;
use crate::ui::scrollbar::Scrolls as _;

pub(crate) enum CameraDialogEvent {
    Dismiss,
    /// Turn your camera on in your call, in place of the preview. Heard only while
    /// there's something [`CameraDialog::to_turn_on`].
    TurnOn,
}

pub(crate) struct CameraDialog {
    theme: Theme,
    client: ClientHandle,
    pane: Entity<CameraPane>,
    camera: Entity<CameraChoice>,
    effects: Entity<EffectsPicker>,
    /// The call it was opened in, if any: it goes when that ends.
    call: Option<ChannelId>,
    focus: FocusHandle,
    /// What the choices scroll in.
    scroll: ScrollHandle,
    _pane_changes: Subscription,
}

impl EventEmitter<CameraDialogEvent> for CameraDialog {}

impl Focusable for CameraDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CameraDialog {
    /// Opens your camera, for you alone: only from a press.
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.new(|cx| {
            let mut pane = CameraPane::new(rt.clone(), client.clone(), theme);
            pane.open(cx);
            pane
        });
        let camera = cx.new(|cx| {
            let mut camera = CameraChoice::new(rt.clone(), client.clone(), theme, cx);
            camera.look(cx);
            camera
        });
        let scroll = ScrollHandle::new();
        let effects =
            cx.new(|cx| EffectsPicker::new(rt, client.clone(), scroll.clone(), theme, cx));
        CameraDialog {
            theme,
            call: client.voice_here(),
            // Whether you may turn it on goes by what the pane shows.
            _pane_changes: cx.observe(&pane, |_, _, cx| cx.notify()),
            client,
            pane,
            camera,
            effects,
            focus: cx.focus_handle(),
            scroll,
        }
    }

    /// Let go of the camera.
    pub(crate) fn close_preview(&self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.close(cx));
    }

    /// What the call gets of you now is `picture`.
    pub(crate) fn call_got(&self, picture: ShareFrame, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.call_got(picture, cx));
    }

    /// Whether there's a call to turn your camera on in, and it isn't on yet.
    fn offers_turn_on(&self) -> bool {
        self.client.camera_available()
            && self.client.call_state() == CallState::Connected
            && matches!(
                self.client.camera(),
                YourCamera::Off | YourCamera::Stopped(_)
            )
    }

    /// What may be turned on now: your camera as you see it, once that's what others
    /// would.
    pub(crate) fn to_turn_on(&self, cx: &App) -> Option<PreviewOf> {
        let seen = self.pane.read(cx).what_others_would_see();
        seen.filter(|_| self.offers_turn_on()).cloned()
    }

    /// Your call may have ended, or be another one: a dialog opened in it goes with it.
    pub(crate) fn follow_call(&self, cx: &mut Context<Self>) {
        if self.call.is_some() && self.client.voice_here() != self.call {
            cx.emit(CameraDialogEvent::Dismiss);
        }
    }
}

/// Between the picture and the choices, side by side.
const BETWEEN: f32 = 28.0;
/// The dialog's edge and the room inside it, at both sides.
const EDGES: f32 = 50.0;
/// As wide as it gets.
const WIDE: f32 = PANE_WIDTH + BETWEEN + PICKER_WIDTH + EDGES;
/// Beside the choices, in the dialog's own edge, for the scrollbar.
const SCROLLBAR: f32 = 12.0;
/// Kept free at both sides of it.
const MARGIN: f32 = 32.0;
/// What the picture shares the height with, beside the choices and over them: the dialog's
/// top and buttons, and what's under the picture, or as much of the choices as makes it
/// plain that they scroll.
const BESIDE: f32 = 230.0;
const OVER: f32 = 320.0;
/// Lower than this there isn't room for both.
const LOW: f32 = 420.0;
/// The least there is to see yourself by.
const LEAST: f32 = 120.0;

/// Where things are in a window with `room` for the dialog.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    width: f32,
    /// The choices are beside the picture, not under it.
    beside: bool,
    /// So little room that everything but the picture scrolls, and words in its place too.
    tight: bool,
    picture: f32,
}

impl Layout {
    fn fitting(room: (f32, f32)) -> Self {
        let width = (room.0 - MARGIN).min(WIDE);
        let tight = room.1 < LOW;
        let inside = width - EDGES;
        let besides = inside - BETWEEN - PICKER_WIDTH;
        let within = |wide: f32, others: f32| {
            let high = (room.1 - others) * 16.0 / 9.0;
            wide.min(high).clamp(LEAST, PANE_WIDTH)
        };
        // In a low window even a small picture is better beside them.
        let beside = besides >= 320.0 || (besides >= LEAST && tight);
        match beside {
            true => {
                let picture = within(besides, BESIDE);
                Layout {
                    width: width.min(picture + BETWEEN + PICKER_WIDTH + EDGES),
                    beside,
                    tight,
                    picture,
                }
            }
            false => Layout {
                width: width.min(PANE_WIDTH + EDGES),
                beside,
                tight,
                picture: within(inside, OVER),
            },
        }
    }
}

impl CameraDialog {
    /// The camera, and how you see yourself.
    fn render_camera(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let mirror = self.client.camera_settings().mirror;
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Theme::space(3))
            .child(div().flex_1().min_w(px(LEAST)).child(self.camera.clone()))
            .child(
                check_row("camera-mirror", "Mirror my view", mirror, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        (this.client).change_camera_settings(|s| s.mirror = !mirror);
                        cx.notify();
                    },
                )),
            )
    }

    fn render_says(&self, cx: &App) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let (on, says) = self.pane.read(cx).says();
        let sign = match on {
            true => icon(Icon::CameraOn, 15.0, c.success),
            false => icon(Icon::Camera, 15.0, c.muted),
        };
        div()
            .id("camera-dialog-says")
            .role(Role::Status)
            .aria_label(says)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_color(if on { c.text } else { c.muted })
            .child(sign)
            .child(says)
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let (offers_turn_on, can_turn_on) = (self.offers_turn_on(), self.to_turn_on(cx).is_some());
        let leave = if offers_turn_on { "Cancel" } else { "Done" };
        div()
            .debug_selector(|| "camera-dialog-buttons".to_owned())
            .flex_none()
            .flex()
            .justify_end()
            .gap(Theme::space(2))
            .child(
                button::secondary_button("camera-dialog-leave", leave, &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::Dismiss))),
            )
            .when(offers_turn_on, |d| {
                d.child(
                    button::primary_button(
                        "camera-dialog-turn-on",
                        "Turn on camera",
                        can_turn_on,
                        &t,
                    )
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::TurnOn))),
                )
            })
    }
}

impl Render for CameraDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let high = over_buttons::room(window);
        let layout = Layout::fitting((window.viewport_size().width.into(), high.into()));
        // A small picture shows you, but words wouldn't fit in it.
        let words = layout.tight && !self.pane.read(cx).shows_you(cx);
        let wide = if words {
            layout.width - EDGES
        } else {
            layout.picture
        };
        self.pane.update(cx, |pane, _| pane.fit(wide, layout.tight));
        let effect = self.pane.read(cx).effect_words();
        let effect = effect.filter(|_| layout.tight);
        let picture = div().flex_none().child(self.pane.clone());
        let camera = self.render_camera(cx);
        let stays = div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_size(px(t.size.caption))
            .text_color(c.muted)
            .child(icon(Icon::PrivateChannel, 13.0, c.muted))
            .child(
                div()
                    .min_w_0()
                    .child("Backgrounds are made on this computer."),
            );
        let choices = div()
            .id("camera-dialog-choices")
            .min_h_0()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            // The scrollbar is beside them.
            .mr(px(-SCROLLBAR))
            .pr(px(SCROLLBAR));
        let effects = div().flex_none().child(self.effects.clone());
        let parts = match layout.beside {
            _ if words => div().min_h_0().flex().flex_col().child(
                choices
                    .child(picture)
                    .children(effect)
                    .child(camera)
                    .child(effects)
                    .child(stays)
                    .scrolls_with(&self.scroll, &t),
            ),
            true if layout.tight => {
                let choices = choices.children(effect).child(effects);
                let choices = choices.child(camera).child(stays);
                div()
                    .min_h_0()
                    .flex()
                    .gap(px(BETWEEN))
                    .child(picture)
                    .child(choices.scrolls_with(&self.scroll, &t))
            }
            true => div()
                .min_h_0()
                .flex()
                .gap(px(BETWEEN))
                .child(
                    div()
                        .flex_none()
                        .w(px(layout.picture))
                        .flex()
                        .flex_col()
                        .gap(Theme::space(3))
                        .child(picture)
                        .child(camera)
                        .child(stays),
                )
                .child(choices.child(effects).scrolls_with(&self.scroll, &t)),
            false => div()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(Theme::space(4))
                .child(picture)
                .child(
                    choices
                        .children(effect)
                        .child(camera)
                        .child(effects)
                        .child(stays)
                        .scrolls_with(&self.scroll, &t),
                ),
        };
        form::trap_focus(div().id("camera-dialog"), &self.focus)
            .role(Role::Dialog)
            .aria_label("Your camera")
            .w(px(layout.width))
            // In a low window the choices scroll: you and the buttons stay in view.
            .max_h(high)
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(
                form::dialog_header(
                    "Your camera",
                    None,
                    icon_button("camera-dialog-close", Icon::Close, "Close (Esc)", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::Dismiss))),
                    &t,
                )
                .flex_none()
                .child(self.render_says(cx)),
            )
            .child(parts)
            .child(self.render_buttons(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_are_beside_the_picture_where_theres_room_and_the_picture_gives_way() {
        let at = |wide, high| Layout::fitting((wide, high));
        let large = at(1200.0, 684.0);
        assert!(large.beside);
        assert_eq!((large.picture, large.width), (PANE_WIDTH, WIDE));
        let narrow = at(620.0, 684.0);
        assert!(!narrow.beside && narrow.picture > 480.0, "{narrow:?}");
        let small = at(560.0, 284.0);
        assert!(small.beside && small.picture >= LEAST, "{small:?}");
        for (wide, high) in [
            (1200.0, 684.0),
            (900.0, 400.0),
            (620.0, 684.0),
            (560.0, 284.0),
        ] {
            let layout = at(wide, high);
            assert!(layout.width <= wide - MARGIN, "{layout:?}");
            let beside = if layout.beside {
                BETWEEN + PICKER_WIDTH
            } else {
                0.0
            };
            let needs = layout.picture + beside + EDGES;
            assert!(needs <= layout.width + 0.1, "{layout:?}");
        }
    }
}
