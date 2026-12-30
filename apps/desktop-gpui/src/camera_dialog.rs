//! "Your camera" (camera slice 7): what you look like before anyone else sees it, with
//! the camera, the effect, and the button that turns it on in your call. The camera
//! button opens it the first time, and every time if you chose that in Settings; the
//! arrow beside the button and the actions palette open it whenever you like.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallState, PreviewOf, YourCamera};
use yapp_domain::ChannelId;

use crate::camera_choice::CameraChoice;
use crate::camera_pane::CameraPane;
use crate::effects_picker::EffectsPicker;
use crate::form;
use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::over_buttons;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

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
        let effects = cx.new(|cx| EffectsPicker::new(rt, client.clone(), theme, cx));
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
        }
    }

    /// Let go of the camera.
    pub(crate) fn close_preview(&self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.close(cx));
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

fn who_sees_you(camera: &YourCamera) -> &'static str {
    match camera {
        YourCamera::On => "People in the call see you, with the effect you pick here.",
        _ => "Only you see this until you turn the camera on.",
    }
}

impl Render for CameraDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let (offers_turn_on, can_turn_on) = (self.offers_turn_on(), self.to_turn_on(cx).is_some());
        let leave = if offers_turn_on { "Cancel" } else { "Done" };
        form::trap_focus(div().id("camera-dialog"), &self.focus)
            .role(Role::Dialog)
            .aria_label("Your camera")
            .w(px(crate::camera_pane::PANE_WIDTH + 42.0))
            // In a low window the choices scroll: you and the buttons stay in view.
            .max_h(over_buttons::room(window))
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
            .child(form::dialog_header(
                "Your camera",
                Some(who_sees_you(&self.client.camera()).into()),
                icon_button("camera-dialog-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::Dismiss))),
                &t,
            ))
            .child(div().flex_none().child(self.pane.clone()))
            .child(
                div()
                    .id("camera-dialog-choices")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    // The scrollbar is beside the menu.
                    .mr(-Theme::space(4))
                    .pr(Theme::space(4))
                    .child(div().flex_none().child(self.camera.clone()))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(Theme::space(2))
                            .child(section_label("Effect", &t))
                            .child(self.effects.clone()),
                    )
                    .scrolls(&t),
            )
            .child(
                div()
                    .debug_selector(|| "camera-dialog-buttons".to_owned())
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("camera-dialog-leave", leave, &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::Dismiss)),
                        ),
                    )
                    .when(offers_turn_on, |d| {
                        d.child(
                            button::primary_button(
                                "camera-dialog-turn-on",
                                "Turn on camera",
                                can_turn_on,
                                &t,
                            )
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(CameraDialogEvent::TurnOn)),
                            ),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_never_says_only_you_see_you_while_the_call_does() {
        assert!(!who_sees_you(&YourCamera::On).contains("Only you"));
        for unseen in [YourCamera::Off, YourCamera::Starting, YourCamera::Stopping] {
            assert!(who_sees_you(&unseen).contains("Only you"), "{unseen:?}");
        }
    }
}
