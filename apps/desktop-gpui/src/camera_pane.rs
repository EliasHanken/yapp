//! Your own picture in the camera's window (`camera_dialog.rs`): your camera shown to you
//! alone, or what the call gets of you while it's on there. It opens the camera only from a
//! press ([`CameraPane::open`]) and lets go of it with [`CameraPane::close`], or as it
//! goes itself. What it shows went through your effect, as what others get does; nothing
//! here can send a picture (client-core's `camera_preview`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CameraEffect, CameraEffectFallback, CameraPreview, CameraSettings, PreviewEnd, PreviewNews,
    PreviewOf, PreviewSize, ShareFrame, YourCamera,
};

use crate::camera::{denied, effect_note, privacy_page};
use crate::form;
use crate::share_video::{Fit, Videos};
use crate::theme::Theme;
use crate::ui::button;

/// The picture's size in the app where there's room, 16:9.
pub(crate) const PANE_WIDTH: f32 = 520.0;
pub(crate) const PANE_HEIGHT: f32 = high(PANE_WIDTH);

/// How high the picture is, `width` wide.
pub(crate) const fn high(width: f32) -> f32 {
    width * 9.0 / 16.0
}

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

/// Your choices a picture was made with.
#[derive(Debug, Clone, PartialEq)]
struct MadeWith {
    effect: CameraEffect,
    settings: CameraSettings,
}

impl MadeWith {
    fn now(client: &ClientHandle) -> Self {
        MadeWith {
            effect: client.camera_effect(),
            settings: client.camera_settings(),
        }
    }

    /// Whether only the blur is another in `now`: that picture stays for the moment until the
    /// next, or it would flicker while the slider is dragged.
    fn differs_in_strength(&self, now: &Self) -> bool {
        let blurred = |made: &Self| matches!(made.effect, CameraEffect::Blur(_));
        let same = self.settings.camera == now.settings.camera
            && self.settings.quality == now.settings.quality;
        blurred(self) && blurred(now) && same
    }
}

pub(crate) struct CameraPane {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    stage: Stage,
    /// The camera, while it's open or opening: letting go of it closes it.
    preview: Option<Rc<CameraPreview>>,
    /// The one picture, under your own name.
    video: Videos,
    /// What that picture shows, to tell whether it's still what others would get.
    shown: Option<PreviewOf>,
    /// The choices it was made with, as far as they're known.
    made_with: Option<MadeWith>,
    width: f32,
    low: bool,
    /// Why your effect isn't running as chosen.
    effect: Option<CameraEffectFallback>,
    _news: Option<Task<()>>,
}

impl CameraPane {
    /// With no camera open.
    pub(crate) fn new(rt: crate::job::Jobs, client: ClientHandle, theme: Theme) -> Self {
        CameraPane {
            theme,
            rt,
            client,
            stage: Stage::Closed,
            preview: None,
            video: Videos::default(),
            shown: None,
            made_with: None,
            width: PANE_WIDTH,
            low: false,
            effect: None,
            _news: None,
        }
    }

    /// Draw it `width` wide from now on: for whoever draws it, right before that. `low`:
    /// words in its place are only as high as they need, and [`CameraPane::effect_words`]
    /// are for whoever draws it to show.
    pub(crate) fn fit(&mut self, width: f32, low: bool) {
        (self.width, self.low) = (width, low);
    }

    /// Why your effect isn't running as chosen, if it isn't.
    pub(crate) fn effect_words(&self) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let why = match self.stage {
            Stage::Over(PreviewEnd::InCall) => self.client.camera_effect_fallback(),
            _ => self.effect,
        };
        why.map(effect_note).map(|note| {
            div()
                .id("camera-pane-effect")
                .role(Role::Status)
                .aria_label(note)
                .text_size(px(t.size.caption))
                .text_color(t.colors.warning)
                .child(SharedString::from(note))
        })
    }

    /// Whether you see yourself, not words.
    pub(crate) fn shows_you(&self, cx: &App) -> bool {
        self.video.size(self.client.user_id(), cx).is_some()
    }

    /// Whether your camera is on, and who sees you by it.
    pub(crate) fn says(&self) -> (bool, &'static str) {
        match (self.client.camera(), &self.stage) {
            (YourCamera::On, _) => (true, "Your camera is on. People in the call see you."),
            (YourCamera::Starting, _) => (true, "Your camera is turning on for the call."),
            (YourCamera::Stopping, _) | (_, Stage::Closing) => {
                (true, "Your camera is turning off.")
            }
            (_, Stage::Opening) => (true, "Your camera is turning on. Only you see this."),
            (_, Stage::Showing) => (true, "Your camera is on. Only you see this."),
            _ => (false, "Your camera is off."),
        }
    }

    /// What the call gets of you now is `picture`.
    pub(crate) fn call_got(&mut self, picture: ShareFrame, cx: &mut Context<Self>) {
        // The first may be here before it's drawn as on.
        self.follow_call(cx);
        let in_call = self.stage == Stage::Over(PreviewEnd::InCall);
        if in_call && self.video.put(self.client.user_id(), picture, cx) {
            cx.notify();
        }
    }

    /// On in the call, your camera is shown as the call gets it, whatever was here before; a
    /// preview that's open ends by itself. Off there, it can be looked at here again.
    fn follow_call(&mut self, cx: &mut Context<Self>) {
        let in_call = self.stage == Stage::Over(PreviewEnd::InCall);
        match self.client.camera() {
            YourCamera::On | YourCamera::Starting => {
                if !in_call && !self.is_open() {
                    self.finish(Stage::Over(PreviewEnd::InCall), cx);
                }
            }
            _ if !in_call => {}
            YourCamera::Stopping => self.forget_picture(cx),
            YourCamera::Off | YourCamera::Stopped(_) => {
                self.stage = Stage::Closed;
                self.forget_picture(cx);
            }
        }
    }

    /// Whether it has a camera open, or opening.
    pub(crate) fn is_open(&self) -> bool {
        self.preview.is_some()
    }

    /// What you see, if it's you as others would if you turned your camera on now: a
    /// picture is there, from this camera, with this effect and at this quality.
    pub(crate) fn what_others_would_see(&self) -> Option<&PreviewOf> {
        (self.shown.as_ref()).filter(|of| self.client.shows_your_camera(of))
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
            // Over without a word: nothing is open.
            let _ = this.update(cx, |this, cx| {
                if this.preview.take().is_some() {
                    this.finish(Stage::Closed, cx);
                }
            });
        }));
        cx.notify();
    }

    /// Let go of the camera. It says so until it's closed.
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.take() else {
            if self.stage != Stage::Closing {
                self.finish(Stage::Closed, cx);
            }
            return;
        };
        self.finish(Stage::Closing, cx);
        let closed = preview.close();
        self._news = Some(cx.spawn(async move |this, cx| {
            closed.await;
            let _ = this.update(cx, |this, cx| this.finish(Stage::Closed, cx));
        }));
    }

    fn heard(&mut self, news: PreviewNews, cx: &mut Context<Self>) {
        match news {
            PreviewNews::Picture(picture, of) => {
                if self.client.shows_your_camera(&of) {
                    self.made_with = Some(MadeWith::now(&self.client));
                }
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
        self.made_with = None;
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
                    match self.client.camera() {
                        YourCamera::Stopping => "Turning your camera off…",
                        _ => "One moment…",
                    }
                    .to_owned(),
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
            .w_full()
            .when(!self.low, |d| d.h_full())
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user_id();
        self.follow_call(cx);
        let now = MadeWith::now(&self.client);
        let nearly = self.made_with.as_ref();
        let nearly = nearly.is_some_and(|made| made.differs_in_strength(&now));
        if self.shown.is_some() && self.what_others_would_see().is_none() && !nearly {
            // From before you picked something else: you'd take it for what others see.
            self.forget_picture(cx);
        }
        let drawn = self.video.draw(me, Fit::Whole, cx);
        let shows = drawn.is_some();
        let picture = match drawn {
            Some(video) => div()
                .id("camera-pane-picture")
                .role(Role::Image)
                .aria_label("Your camera preview")
                .size_full()
                .child(video)
                .into_any_element(),
            None => self.render_words(cx),
        };
        let effect = self.effect_words().filter(|_| !self.low);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .debug_selector(|| "camera-pane".to_owned())
                    .w(px(self.width))
                    .when(shows || !self.low, |d| d.h(px(high(self.width))))
                    .flex_none()
                    // A video has square corners, which would stick out of round ones.
                    .when(!shows, |d| d.rounded(px(t.radius.md)))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c.line)
                    .bg(c.rail)
                    .child(picture),
            )
            .children(effect.map(|words| div().w(px(self.width)).child(words)))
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
        let handle = crate::job::Jobs::on(rt.handle());
        let (pane, cx) =
            cx.add_window_view(move |_, _| CameraPane::new(handle, client, Theme::load(true)));
        (pane, cx, rt, dir)
    }

    /// A picture of the camera as it's set up now.
    fn a_frame() -> ShareFrame {
        ShareFrame {
            width: 2,
            height: 2,
            picture: Picture::Bgra(Arc::new(vec![9; 16])),
        }
    }

    fn a_picture_comes(pane: &mut CameraPane, cx: &mut Context<CameraPane>) {
        let of = pane.client.pretend_preview_of();
        pane.heard(PreviewNews::Picture(a_frame(), of), cx);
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
        pane.update(cx, |p, cx| p.close(cx));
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
            let shows = pane.read_with(cx, |p, _| p.what_others_would_see().is_some());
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

    /// Every step of the slider is another look: without this it would go dark in between.
    #[gpui::test]
    fn a_picture_stays_while_the_blur_gets_stronger_but_isnt_what_others_would_see(
        cx: &mut TestAppContext,
    ) {
        use yapp_client_core::call::BlurStrength;
        let (pane, cx, _rt, _dir) = pane(cx);
        pane.update(cx, a_picture_comes);
        let client = pane.read_with(cx, |p, _| p.client.clone());
        client.set_camera_effect(CameraEffect::Blur(BlurStrength::MOST));
        pane.update(cx, |_, cx| cx.notify());
        assert!(a11y_tree::tree(cx).has("Image", "Your camera preview"));
        let others_would = |cx: &mut VisualTestContext| {
            pane.read_with(cx, |p, _| p.what_others_would_see().is_some())
        };
        assert!(!others_would(cx));
        pane.update(cx, a_picture_comes);
        assert!(others_would(cx));
    }

    /// Or it says that your camera is off while everyone sees you.
    #[gpui::test]
    fn on_in_the_call_it_shows_you_however_the_preview_ended(cx: &mut TestAppContext) {
        use yapp_domain::ChannelId;
        let (pane, cx, _rt, _dir) = pane(cx);
        let client = pane.read_with(cx, |p, _| p.client.clone());
        let ends = [
            None,
            Some(PreviewEnd::Denied),
            Some(PreviewEnd::SourceClosed),
            Some(PreviewEnd::InCall),
            Some(PreviewEnd::Failed("it broke".into())),
        ];
        for end in ends {
            for camera in [YourCamera::Starting, YourCamera::On] {
                client.pretend_in_call(ChannelId::new(), Vec::new(), YourCamera::Off);
                pane.update(cx, |p, cx| match end.clone() {
                    Some(end) => p.heard(PreviewNews::Ended(end), cx),
                    None => p.finish(Stage::Closed, cx),
                });
                a11y_tree::tree(cx);
                client.pretend_in_call(ChannelId::new(), Vec::new(), camera.clone());
                // Not drawn in between: the first picture isn't lost.
                pane.update(cx, |p, cx| p.call_got(a_frame(), cx));
                let tree = a11y_tree::tree(cx);
                let case = format!("{end:?}, then {camera:?}");
                assert!(tree.has("Image", "Your camera preview"), "{case}");
                assert!(!tree.has("Button", "Start preview"), "{case}");
            }
        }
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
