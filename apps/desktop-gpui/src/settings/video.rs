//! Video settings for this device: which camera and effect you have, with the button that
//! opens the camera's window (`camera_dialog.rs`), where they're chosen; how big a picture
//! is sent; and how cameras show. The page itself opens no camera.

use gpui::{
    Context, Div, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CameraQuality, CameraSettings};

use super::find::Findable as _;
use super::{helper_text, section};
use crate::effects_picker::name_of;
use crate::form;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;

/// A setting that is on or off: its words, what to know about it, and where it's kept.
struct Switch {
    label: &'static str,
    about: &'static str,
    of: fn(&mut CameraSettings) -> &mut bool,
}

const SWITCHES: [Switch; 2] = [
    Switch {
        label: "Show others' cameras",
        about: "Off, you see faces and names only, and no video is received.",
        of: |s| &mut s.show_others,
    },
    Switch {
        label: "Always show the preview first",
        about: "The camera button opens the preview, and you turn the camera on from there.",
        of: |s| &mut s.preview_first,
    },
];

/// What the camera does on `os` (`std::env::consts::OS`), where it `can` be used.
fn on_this_device(can: bool, os: &str) -> &'static str {
    match (can, os) {
        (true, "macos") => {
            "macOS asks you once before YAPP may use the camera, and shows a green dot while \
             it's on. It turns off when the screen locks or sleeps, or you close the \
             window. Hiding or minimising the window leaves it on."
        }
        (true, "windows") => {
            "Windows shows when the camera is in use. It turns off when the screen locks, the \
             computer sleeps or you close the window. Minimising the window leaves it on."
        }
        (true, _) => "It turns off when you close the window.",
        (false, _) => "YAPP can't use a camera on this device yet. You still see others' cameras.",
    }
}

/// The camera's window was asked for.
pub(super) struct OpenCamera;

pub(super) struct VideoPage {
    theme: Theme,
    client: ClientHandle,
}

impl EventEmitter<OpenCamera> for VideoPage {}

impl VideoPage {
    pub(super) fn new(client: ClientHandle, theme: Theme) -> Self {
        VideoPage { theme, client }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn change(&self, change: impl FnOnce(&mut CameraSettings), cx: &mut Context<Self>) {
        self.client.change_camera_settings(change);
        cx.notify();
    }

    fn render_quality(
        &self,
        now: CameraQuality,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let choice = |id, label, quality| {
            segment(id, label, now == quality, &t).on_click(cx.listener(move |this, _, _, cx| {
                this.change(|settings| settings.quality = quality, cx)
            }))
        };
        section(&t, "Quality")
            .child(
                segmented("camera-quality", "Quality", &t)
                    .child(choice(
                        "camera-standard",
                        "Standard",
                        CameraQuality::Standard,
                    ))
                    .child(choice(
                        "camera-saver",
                        "Data saver",
                        CameraQuality::DataSaver,
                    )),
            )
            .child(helper_text(
                match now {
                    CameraQuality::Standard => {
                        "Up to 720p. Less is sent when others see you small, or your \
                         connection is slow."
                    }
                    CameraQuality::DataSaver => {
                        "Up to 360p, about a quarter of the data: for slow or metered connections."
                    }
                },
                &t,
            ))
    }

    fn render_switches(
        &self,
        settings: &CameraSettings,
        can: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let mut now = settings.clone();
        let rows = SWITCHES
            .iter()
            // Without a camera only others' matter.
            .filter(|s| can || s.label == "Show others' cameras")
            .map(|switch| {
                let of = switch.of;
                let on = *of(&mut now);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(check_row(switch.label, switch.label, on, &t).on_click(
                        cx.listener(move |this, _, _, cx| this.change(|s| *of(s) = !on, cx)),
                    ))
                    .child(helper_text(switch.about, &t).pl(px(24.0)))
                    .findable(switch.label)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        section(&t, "In calls").children(form::with_dividers(rows, &t))
    }
}

/// What's chosen now, to read: it's changed in the camera's window.
fn now(what: &'static str, chosen: String, t: &Theme) -> Stateful<Div> {
    div()
        .id(what)
        .role(Role::Group)
        .aria_label(format!("{what}: {chosen}"))
        .flex()
        .gap(Theme::space(3))
        .child(
            div()
                .w(px(72.0))
                .flex_none()
                .text_color(t.colors.muted)
                .child(what),
        )
        .child(div().flex_1().min_w_0().truncate().child(chosen))
}

impl Render for VideoPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let settings = self.client.camera_settings();
        let can = self.client.has_camera();
        let camera = settings.camera.as_ref();
        let camera = camera.map_or("System default", |camera| camera.name.as_str());
        let effect = name_of(self.client.camera_effect());
        div()
            .id("video-page")
            .role(Role::Group)
            .aria_label("Video")
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .when(can, |d| {
                d.child(
                    section(&t, "Camera")
                        .child(now("Camera", camera.to_owned(), &t))
                        .child(now("Effect", effect.to_owned(), &t).findable("Effect"))
                        .child(
                            div().flex().child(
                                button::secondary_button(
                                    "video-open-camera",
                                    "Open your camera…",
                                    &t,
                                )
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenCamera))),
                            ),
                        )
                        .child(helper_text(
                            "See yourself, and pick your camera, a blur or a background. It turns \
                             nothing on in a call.",
                            &t,
                        )),
                )
                .child(self.render_quality(settings.quality, cx))
            })
            .child(self.render_switches(&settings, can, cx))
            .child(
                section(&t, "On this device")
                    .child(helper_text(on_this_device(can, std::env::consts::OS), &t)),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::offline_client;

    #[test]
    fn each_system_says_what_it_does_while_the_camera_is_on() {
        assert!(on_this_device(true, "macos").contains("green dot"));
        assert!(on_this_device(true, "windows").contains("screen locks"));
        for os in ["macos", "windows"] {
            let said = on_this_device(true, os);
            assert!(said.contains("sleeps"), "{os}");
            assert!(said.contains("inimising the window leaves it on"), "{os}");
        }
        assert!(on_this_device(false, "linux").contains("can't use a camera"));
    }

    #[gpui::test]
    fn without_a_camera_only_others_cameras_are_a_choice(cx: &mut TestAppContext) {
        let (_rt, client, _dir) = offline_client();
        let shown = client.clone();
        let (page, cx) = cx.add_window_view(move |_, _| VideoPage::new(shown, Theme::load(true)));
        let tree = a11y_tree::tree(cx);
        let row = tree.one("CheckBox");
        assert_eq!(row.label.as_deref(), Some("Show others' cameras"));
        assert_eq!(row.toggled.as_deref(), Some("True"));
        assert!(tree.with_role("RadioButton").is_empty());
        page.update(cx, |p, cx| p.change(|s| s.show_others = false, cx));
        assert!(!client.camera_settings().show_others);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("CheckBox").toggled.as_deref(), Some("False"));
    }

    #[test]
    fn each_switch_keeps_its_own_setting() {
        let mut settings = CameraSettings::default();
        for switch in &SWITCHES {
            let before = settings.clone();
            let on = (switch.of)(&mut settings);
            *on = !*on;
            assert_ne!(settings, before, "{}", switch.label);
        }
        let d = CameraSettings::default();
        assert_eq!(
            (settings.show_others, settings.preview_first),
            (!d.show_others, !d.preview_first)
        );
    }
}
