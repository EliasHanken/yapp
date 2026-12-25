//! Video settings for this device (camera slice 7): your camera and what's done to its
//! picture, with a preview; how big a picture is sent; and how cameras show. The page
//! opens no camera: only Start preview does, for you alone, and leaving the page closes
//! it.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CameraQuality, CameraSettings};

use super::find::Findable as _;
use super::{helper_text, section};
use crate::camera_choice::CameraChoice;
use crate::camera_pane::CameraPane;
use crate::effects_picker::EffectsPicker;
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

const SWITCHES: [Switch; 3] = [
    Switch {
        label: "Mirror my view",
        about: "You see yourself as in a mirror. Others never do.",
        of: |s| &mut s.mirror,
    },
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

pub(super) struct VideoPage {
    theme: Theme,
    client: ClientHandle,
    pane: Entity<CameraPane>,
    camera: Entity<CameraChoice>,
    effects: Entity<EffectsPicker>,
    /// The Stop button comes and goes with the preview.
    _pane_changes: Subscription,
}

impl VideoPage {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.new(|_| CameraPane::new(rt.clone(), client.clone(), theme));
        let camera = cx.new(|cx| CameraChoice::new(rt.clone(), client.clone(), theme, cx));
        let effects = cx.new(|cx| EffectsPicker::new(rt, client.clone(), theme, cx));
        VideoPage {
            theme,
            client,
            _pane_changes: cx.observe(&pane, |_, _, cx| cx.notify()),
            pane,
            camera,
            effects,
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.pane.update(cx, |p, cx| p.set_theme(theme, cx));
        self.camera.update(cx, |p, cx| p.set_theme(theme, cx));
        self.effects.update(cx, |p, cx| p.set_theme(theme, cx));
        cx.notify();
    }

    /// The page is shown: look which cameras there are now.
    pub(super) fn opened(&self, cx: &mut Context<Self>) {
        self.camera.update(cx, |c, cx| c.look(cx));
    }

    /// The page is no longer shown, or nobody can see the app: let go of the camera.
    pub(super) fn left(&self, cx: &mut Context<Self>) {
        // Detached: it closes whether or not anyone waits.
        self.pane.update(cx, |pane, cx| pane.close(cx));
    }

    #[cfg(test)]
    pub(super) fn start_preview(&self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.open(cx));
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

impl Render for VideoPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let settings = self.client.camera_settings();
        let can = self.client.has_camera();
        let previewing = self.pane.read(cx).is_open();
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
                        .child(self.camera.clone())
                        .child(self.pane.clone())
                        .when(previewing, |d| {
                            d.child(
                                div().flex().child(
                                    button::secondary_button("camera-stop", "Stop preview", &t)
                                        .on_click(cx.listener(|this, _, _, cx| this.left(cx))),
                                ),
                            )
                        })
                        .child(helper_text(
                            "The preview is for you alone: nothing is sent. Another camera is \
                             used in a call the next time you turn yours on.",
                            &t,
                        )),
                )
                .child(
                    section(&t, "Effect")
                        .child(self.effects.clone())
                        .child(helper_text(
                            "Done on this device, before anything is sent.",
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
        let (rt, client, _dir) = offline_client();
        let (handle, shown) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (page, cx) =
            cx.add_window_view(move |_, cx| VideoPage::new(handle, shown, Theme::load(true), cx));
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
            (
                settings.mirror,
                settings.show_others,
                settings.preview_first
            ),
            (!d.mirror, !d.show_others, !d.preview_first)
        );
    }
}
