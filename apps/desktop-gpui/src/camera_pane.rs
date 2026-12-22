//! Your camera shown to you alone (camera slice 7): in the dialog that comes before the
//! first time you turn it on, and in Settings › Video. It opens the camera only from a
//! press ([`CameraPane::open`]) and lets go of it with [`CameraPane::close`], or as it
//! goes itself. What it shows went through your effect, as what others get does; nothing
//! here can send a picture (client-core's `camera_preview`).

use std::future::Future;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CameraEffectFallback, CameraPreview, PreviewEnd, PreviewNews, PreviewOf, PreviewSize,
};

use crate::camera::{denied, effect_note, privacy_page};
use crate::form;
use crate::share_video::{Fit, Videos};
use crate::theme::Theme;
use crate::ui::button;

/// The picture's size in the app, 16:9.
pub(crate) const PANE_WIDTH: f32 = 400.0;
const PANE_HEIGHT: f32 = PANE_WIDTH * 9.0 / 16.0;

/// The most pixels asked for: the pane on a screen with two pixels a point.
const SIZE: PreviewSize = PreviewSize {
    width: PANE_WIDTH as u32 * 2,
    height: PANE_HEIGHT as u32 * 2,
    fps: 30,
};

/// Where the preview is.
#[derive(Debug, Clone, PartialEq)]
enum Stage {
    /// No camera open: none was asked for, or it was let go of.
    Closed,
    /// It was let go of, and may still be open: its light may be on.
    Closing,
    /// The system is asking you, or the camera is starting.
    Opening,
    Showing,
    Over(PreviewEnd),
}

pub(crate) struct CameraPane {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    stage: Stage,
    /// The camera, while it's open or opening: letting go of it closes it.
    preview: Option<Rc<CameraPreview>>,
    /// The one picture, under your own name.
    video: Videos,
    /// What that picture shows, to tell whether it's still what others would get.
    shown: Option<PreviewOf>,
    /// Why your effect isn't running as chosen.
    effect: Option<CameraEffectFallback>,
    _news: Option<Task<()>>,
}

impl CameraPane {
    /// With no camera open.
    pub(crate) fn new(rt: tokio::runtime::Handle, client: ClientHandle, theme: Theme) -> Self {
        CameraPane {
            theme,
            rt,
            client,
            stage: Stage::Closed,
            preview: None,
            video: Videos::default(),
            shown: None,
            effect: None,
            _news: None,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Whether it has a camera open, or opening.
    pub(crate) fn is_open(&self) -> bool {
        self.preview.is_some()
    }

    /// Whether you see yourself as others would if you turned your camera on now: a
    /// picture is there, from this camera, with this effect and at this quality.
    pub(crate) fn shows_what_others_would_see(&self) -> bool {
        (self.shown.as_ref()).is_some_and(|of| self.client.shows_your_camera(of))
    }

    /// Open your camera, for you alone. Only from a press: the system may ask for it.
    pub(crate) fn open(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            return;
        }
        let preview = {
            let _in = self.rt.enter();
            Rc::new(self.client.preview_camera(SIZE))
        };
        self.preview = Some(preview.clone());
        self.stage = Stage::Opening;
        self.effect = None;
        self._news = Some(cx.spawn(async move |this, cx| {
            while let Some(news) = preview.next().await {
                if this.update(cx, |this, cx| this.heard(news, cx)).is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Let go of the camera. The future returned is done once it's closed.
    pub(crate) fn close(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + Send + use<> {
        let preview = self.preview.take();
        self.finish(
            match &preview {
                Some(_) => Stage::Closing,
                None => Stage::Closed,
            },
            cx,
        );
        let closed = preview.map(|preview| {
            let closed = preview.close();
            self._news = Some(cx.spawn(async move |this, cx| {
                closed.await;
                let _ = this.update(cx, |this, cx| this.finish(Stage::Closed, cx));
            }));
            preview.close()
        });
        async move {
            if let Some(closed) = closed {
                closed.await;
            }
        }
    }

    fn heard(&mut self, news: PreviewNews, cx: &mut Context<Self>) {
        match news {
            PreviewNews::Picture(picture, of) => {
                self.video.put(self.client.user_id(), picture, cx);
                let same = self.shown.replace(of) == self.shown;
                if same && self.stage == Stage::Showing {
                    // The video draws itself.
                    return;
                }
                self.stage = Stage::Showing;
            }
            PreviewNews::Effect(fallback) => self.effect = fallback,
            PreviewNews::Ended(why) => {
                self.preview = None;
                return self.finish(Stage::Over(why), cx);
            }
        }
        cx.notify();
    }

    /// Nothing is open any more: `stage` says why.
    fn finish(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self._news = None;
        self.effect = None;
        self.stage = stage;
        self.forget_picture(cx);
        cx.notify();
    }

    fn forget_picture(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
        self.video.forget(self.client.user_id(), cx);
    }

    /// What it says in place of a picture, and the button under that.
    fn words(&self) -> (String, Option<&'static str>) {
        match &self.stage {
            Stage::Closed => (
                "Your camera is off. In the preview, nothing is sent.".to_owned(),
                Some("Start preview"),
            ),
            Stage::Closing => ("Turning your camera off…".to_owned(), None),
            Stage::Opening => ("Starting your camera…".to_owned(), None),
            // Another effect or camera was picked, and nothing has come of it yet.
            Stage::Showing => ("One moment…".to_owned(), None),
            Stage::Over(why) => match why {
                PreviewEnd::Denied => (denied(std::env::consts::OS).to_owned(), Some("Try again")),
                PreviewEnd::SourceClosed => (
                    "The preview stopped: your camera was unplugged, or another app took it."
                        .to_owned(),
                    Some("Try again"),
                ),
                PreviewEnd::InCall => (
                    "Your camera is on. Your tile in the call shows what others see.".to_owned(),
                    None,
                ),
                PreviewEnd::Failed(why) => (
                    format!("Couldn't open your camera: {why}"),
                    Some("Try again"),
                ),
            },
        }
    }

    fn render_words(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (words, press) = self.words();
        let privacy = match &self.stage {
            Stage::Over(PreviewEnd::Denied) => privacy_page(std::env::consts::OS),
            _ => None,
        };
        div()
            .size_full()
            .p(Theme::space(4))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(3))
            .text_center()
            .text_color(c.muted)
            .child(
                div()
                    .id("camera-pane-words")
                    .role(Role::Status)
                    .aria_label(words.clone())
                    .child(words),
            )
            .children(press.map(|label| {
                button::secondary_button("camera-pane-open", label, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
            }))
            .children(privacy.map(|page| {
                form::link("camera-privacy", "Open camera settings", c.accent_text, &t)
                    .on_click(move |_, _, cx| cx.open_url(page))
            }))
            .into_any_element()
    }
}

impl Render for CameraPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user_id();
        if self.shown.is_some() && !self.shows_what_others_would_see() {
            // From before you picked something else: you'd take it for what others see.
            self.forget_picture(cx);
        }
        let picture = match self.video.draw(me, Fit::Whole, cx) {
            Some(video) => div()
                .id("camera-pane-picture")
                .role(Role::Image)
                .aria_label("Your camera preview")
                .size_full()
                .child(video)
                .into_any_element(),
            None => self.render_words(cx),
        };
        let slow = self.effect.map(effect_note);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .w(px(PANE_WIDTH))
                    .h(px(PANE_HEIGHT))
                    .flex_none()
                    .rounded(px(t.radius.md))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c.line)
                    .bg(c.rail)
                    .child(picture),
            )
            .children(slow.map(|note| {
                div()
                    .id("camera-pane-effect")
                    .role(Role::Status)
                    .aria_label(note)
                    .w(px(PANE_WIDTH))
                    .text_size(px(t.size.caption))
                    .text_color(c.warning)
                    .child(SharedString::from(note))
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use yapp_client_core::call::{Picture, ShareFrame};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{offline_client, run_jobs_until};

    fn pane(
        cx: &mut TestAppContext,
    ) -> (
        Entity<CameraPane>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
        tempfile::TempDir,
    ) {
        let (rt, client, dir) = offline_client();
        let handle = rt.handle().clone();
        let (pane, cx) =
            cx.add_window_view(move |_, _| CameraPane::new(handle, client, Theme::load(true)));
        (pane, cx, rt, dir)
    }

    /// A picture of the camera as it's set up now.
    fn a_picture_comes(pane: &mut CameraPane, cx: &mut Context<CameraPane>) {
        let picture = ShareFrame {
            width: 2,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![9; 16])),
        };
        let of = pane.client.pretend_preview_of();
        pane.heard(PreviewNews::Picture(picture, of), cx);
    }

    fn says(cx: &mut VisualTestContext) -> Option<String> {
        a11y_tree::tree(cx).one("Status").label.clone()
    }

    #[gpui::test]
    fn it_opens_no_camera_until_pressed_and_says_nothing_is_sent(cx: &mut TestAppContext) {
        let (pane, cx, rt, _dir) = pane(cx);
        assert!(!pane.update(cx, |p, _| p.is_open()), "drawn, not opened");
        assert!(says(cx).unwrap().contains("nothing is sent"));
        pane.update(cx, |p, cx| p.open(cx));
        assert!(pane.update(cx, |p, _| p.is_open()));
        assert_eq!(says(cx).as_deref(), Some("Starting your camera…"));
        // The offline client has no camera: it says so, and offers to try again.
        assert!(run_jobs_until(&rt, cx, |cx| !pane.update(cx, |p, _| p.is_open())));
        assert!(says(cx).unwrap().starts_with("Couldn't open your camera"));
        assert!(a11y_tree::tree(cx).has("Button", "Try again"));
    }

    #[gpui::test]
    fn a_closed_preview_keeps_no_picture(cx: &mut TestAppContext) {
        let (pane, cx, _rt, _dir) = pane(cx);
        pane.update(cx, a_picture_comes);
        assert!(a11y_tree::tree(cx).has("Image", "Your camera preview"));
        pane.update(cx, |p, cx| drop(p.close(cx)));
        let tree = a11y_tree::tree(cx);
        assert!(!tree.has("Image", "Your camera preview"));
        assert!(tree.has("Button", "Start preview"));
    }

    /// Whoever turns their camera on from here does so on what they saw.
    #[gpui::test]
    fn a_picture_goes_once_you_pick_something_else_until_one_of_that_comes(
        cx: &mut TestAppContext,
    ) {
        use yapp_client_core::call::{CameraEffect, CameraQuality, ChosenCamera};
        let (pane, cx, _rt, _dir) = pane(cx);
        let client = pane.read_with(cx, |p, _| p.client.clone());
        let shows = |cx: &mut VisualTestContext| {
            let shows = pane.read_with(cx, |p, _| p.shows_what_others_would_see());
            let drawn = a11y_tree::tree(cx).has("Image", "Your camera preview");
            assert_eq!(shows, drawn);
            drawn
        };
        assert!(!shows(cx), "nothing came yet");
        let desk = ChosenCamera {
            id: "2".into(),
            name: "Desk".into(),
        };
        let picks: [&dyn Fn(); 3] = [
            &|| client.set_camera_effect(CameraEffect::None),
            &|| client.change_camera_settings(|s| s.quality = CameraQuality::DataSaver),
            &|| client.change_camera_settings(|s| s.camera = Some(desk.clone())),
        ];
        for pick in picks {
            pane.update(cx, a_picture_comes);
            assert!(shows(cx));
            pick();
            pane.update(cx, |_, cx| cx.notify());
            assert!(!shows(cx), "from before");
        }
        // How you alone see yourself is no other picture.
        pane.update(cx, a_picture_comes);
        client.change_camera_settings(|s| s.mirror = !s.mirror);
        pane.update(cx, |_, cx| cx.notify());
        assert!(shows(cx));
    }

    #[gpui::test]
    fn an_effect_that_cant_keep_up_is_said_under_the_picture(cx: &mut TestAppContext) {
        let (pane, cx, _rt, _dir) = pane(cx);
        pane.update(cx, |p, cx| {
            a_picture_comes(p, cx);
            p.heard(PreviewNews::Effect(Some(CameraEffectFallback::TooSlow)), cx);
        });
        assert_eq!(
            says(cx).as_deref(),
            Some(effect_note(CameraEffectFallback::TooSlow))
        );
        pane.update(cx, |p, cx| p.heard(PreviewNews::Effect(None), cx));
        assert!(!a11y_tree::tree(cx).has("Status", effect_note(CameraEffectFallback::TooSlow)));
    }
}
