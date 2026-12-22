//! Choosing what's done to your camera's picture before anyone gets it (camera slice 7):
//! no effect, a blur, one of our backgrounds, or a picture of yours. One component, in
//! the preview dialog and in Settings › Video. A choice is kept on this device and
//! applies at once, in a preview and in a call, without the camera going off or the
//! picture passing through "No effect" on the way (client-core's `effects`).

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, PathPromptOptions, Render, RenderImage, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    BackgroundPicture, BuiltinBackground, CameraEffect, background_thumbnail,
};

use crate::errors::sentence;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;

/// A choice's little picture, in points.
const ART_WIDTH: f32 = 86.0;
const ART_HEIGHT: f32 = ART_WIDTH * 9.0 / 16.0;
/// The same in pixels, on a screen with two a point.
const ART_PIXELS: (u32, u32) = (ART_WIDTH as u32 * 2, (ART_HEIGHT * 2.0) as u32);

/// What a choice is called under its picture, and to a screen reader.
fn names(effect: CameraEffect) -> (&'static str, &'static str) {
    match effect {
        CameraEffect::None => ("No effect", "No effect"),
        CameraEffect::LightBlur => ("Light blur", "Light blur"),
        CameraEffect::StrongBlur => ("Strong blur", "Strong blur"),
        CameraEffect::Background(BuiltinBackground::Dusk) => ("Dusk", "Background: Dusk"),
        CameraEffect::Background(BuiltinBackground::Mist) => ("Mist", "Background: Mist"),
        CameraEffect::Background(BuiltinBackground::Meadow) => ("Meadow", "Background: Meadow"),
        CameraEffect::Background(BuiltinBackground::Ember) => ("Ember", "Background: Ember"),
        CameraEffect::YourImage => ("Your image", "Background: your image"),
    }
}

/// Every choice, in order; your image once there is one.
fn choices(your_image: bool) -> Vec<CameraEffect> {
    [
        CameraEffect::None,
        CameraEffect::LightBlur,
        CameraEffect::StrongBlur,
    ]
    .into_iter()
    .chain(BuiltinBackground::ALL.map(CameraEffect::Background))
    .chain(your_image.then_some(CameraEffect::YourImage))
    .collect()
}

/// Our backgrounds, small, drawn once a run.
fn builtin_art(builtin: BuiltinBackground) -> Option<Arc<RenderImage>> {
    static ART: OnceLock<Vec<(BuiltinBackground, Option<Arc<RenderImage>>)>> = OnceLock::new();
    let (width, height) = ART_PIXELS;
    let drawn = |b| (b, art(&background_thumbnail(b, width, height)));
    let all = ART.get_or_init(|| BuiltinBackground::ALL.map(drawn).into());
    all.iter()
        .find(|(b, _)| *b == builtin)
        .and_then(|(_, art)| art.clone())
}

/// `picture` as GPUI draws it: BGRA.
fn art(picture: &BackgroundPicture) -> Option<Arc<RenderImage>> {
    let (pixels, _) = picture.rgb().as_chunks::<3>();
    let bgra = pixels.iter().flat_map(|&[r, g, b]| [b, g, r, 255]);
    let buffer = image::RgbaImage::from_raw(picture.width(), picture.height(), bgra.collect())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

pub(crate) struct EffectsPicker {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    /// Your picture, small, if you have one.
    yours: Option<Arc<RenderImage>>,
    /// Your picture is being read.
    busy: bool,
    /// Why the last picture couldn't be used.
    problem: Option<String>,
    _released: Subscription,
}

impl EffectsPicker {
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = EffectsPicker {
            theme,
            rt,
            client,
            yours: None,
            busy: false,
            problem: None,
            _released: cx.on_release(|this, cx| this.show_yours(None, cx)),
        };
        picker.load_yours(cx);
        picker
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn choose(&mut self, effect: CameraEffect, cx: &mut Context<Self>) {
        self.problem = None;
        self.client.set_camera_effect(effect);
        cx.notify();
    }

    /// Show your picture among the choices, if you have one.
    fn load_yours(&self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let (width, height) = ART_PIXELS;
        let job =
            (self.rt).spawn(async move { client.your_background_thumbnail(width, height).await });
        cx.spawn(async move |this, cx| {
            let yours = job.await.ok().flatten().and_then(|picture| art(&picture));
            let _ = this.update(cx, |this, cx| {
                this.show_yours(yours, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn show_yours(&mut self, yours: Option<Arc<RenderImage>>, cx: &mut App) {
        if let Some(old) = std::mem::replace(&mut self.yours, yours) {
            // Or the GPU keeps it.
            cx.drop_image(old, None);
        }
    }

    /// Ask for a picture with the system's file dialog, then use it.
    fn choose_image(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.use_image(path, cx));
            }
        })
        .detach();
    }

    /// Make the picture at `path` your background and choose it. One that can't be read
    /// changes nothing and says why.
    fn use_image(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.problem = None;
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.import_camera_background(&path).await });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(Ok(())) => this.load_yours(cx),
                    Ok(Err(e)) => this.problem = Some(sentence(&e.to_string())),
                    Err(e) => this.problem = Some(format!("Couldn't read that picture: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_choice(
        &self,
        effect: CameraEffect,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let (name, said) = names(effect);
        let picture = match effect {
            CameraEffect::Background(builtin) => builtin_art(builtin),
            CameraEffect::YourImage => self.yours.clone(),
            CameraEffect::None | CameraEffect::LightBlur | CameraEffect::StrongBlur => None,
        };
        let art = match picture {
            Some(picture) => img(picture)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => room(effect, &t),
        };
        div()
            .id(said)
            .role(Role::RadioButton)
            .aria_label(said)
            .aria_selected(chosen)
            .map(reachable)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .p(px(3.0))
            .rounded(px(t.radius.md))
            .border_2()
            .border_color(if chosen { c.accent } else { c.bg })
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(effect, cx)))
            .child(
                div()
                    .w(px(ART_WIDTH))
                    .h(px(ART_HEIGHT))
                    .rounded(px(t.radius.sm))
                    .overflow_hidden()
                    .bg(c.rail)
                    .child(art),
            )
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(if chosen { c.text } else { c.muted })
                    .when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(name),
            )
    }
}

/// A small drawing of you in a room: its shapes sharp, soft, or gone, as `effect`
/// leaves them.
fn room(effect: CameraEffect, t: &Theme) -> AnyElement {
    let c = t.colors;
    let seen = match effect {
        CameraEffect::None => 1.0,
        CameraEffect::LightBlur => 0.35,
        _ => 0.0,
    };
    let shape = |left: f32, top: f32, width: f32, height: f32| {
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(px(2.0))
            .bg(c.muted.opacity(seen))
    };
    div()
        .size_full()
        .relative()
        .bg(c.selected)
        .child(shape(8.0, 8.0, 20.0, 14.0))
        .child(shape(66.0, 6.0, 5.0, 40.0))
        .child(shape(76.0, 14.0, 10.0, 32.0))
        .child(
            div()
                .absolute()
                .left(px(39.0))
                .top(px(12.0))
                .size(px(17.0))
                .rounded_full()
                .bg(c.accent),
        )
        .child(
            div()
                .absolute()
                .left(px(29.0))
                .top(px(33.0))
                .w(px(37.0))
                .h(px(30.0))
                .rounded(px(14.0))
                .bg(c.accent),
        )
        .into_any_element()
}

impl Render for EffectsPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let now = self.client.camera_effect();
        // Chosen but not read yet, or gone: it still shows as the choice.
        let your_image = self.yours.is_some() || now == CameraEffect::YourImage;
        let rows: Vec<_> = choices(your_image)
            .into_iter()
            .map(|effect| self.render_choice(effect, effect == now, cx))
            .collect();
        let label: SharedString = match self.busy {
            true => "Reading the picture…".into(),
            false => "Choose image…".into(),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .id("camera-effects")
                    .role(Role::RadioGroup)
                    .aria_label("Effect")
                    .flex()
                    .flex_wrap()
                    .gap(px(2.0))
                    .children(rows),
            )
            .child(
                div().flex().child(
                    button::secondary_button("camera-choose-image", label, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_image(cx))),
                ),
            )
            .children(self.problem.clone().map(|why| {
                div()
                    .id("camera-image-problem")
                    .role(Role::Status)
                    .aria_label(why.clone())
                    .text_size(px(t.size.caption))
                    .text_color(c.danger)
                    .child(why)
            }))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{offline_client, run_jobs_until};

    struct Open<'a> {
        picker: Entity<EffectsPicker>,
        cx: &'a mut VisualTestContext,
        client: ClientHandle,
        rt: tokio::runtime::Runtime,
        dir: tempfile::TempDir,
    }

    fn picker(cx: &mut TestAppContext) -> Open<'_> {
        let (rt, client, dir) = offline_client();
        let (handle, shown) = (rt.handle().clone(), client.clone());
        let (picker, cx) = cx
            .add_window_view(move |_, cx| EffectsPicker::new(handle, shown, Theme::load(true), cx));
        Open {
            picker,
            cx,
            client,
            rt,
            dir,
        }
    }

    fn offered(cx: &mut VisualTestContext) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("RadioGroup").label.as_deref(), Some("Effect"));
        let buttons = tree.with_role("RadioButton");
        buttons.iter().filter_map(|n| n.label.clone()).collect()
    }

    #[gpui::test]
    fn the_choices_are_named_and_a_press_chooses_one(cx: &mut TestAppContext) {
        let open = picker(cx);
        assert_eq!(
            offered(open.cx),
            [
                "No effect",
                "Light blur",
                "Strong blur",
                "Background: Dusk",
                "Background: Mist",
                "Background: Meadow",
                "Background: Ember",
            ]
        );
        assert_eq!(open.client.camera_effect(), CameraEffect::StrongBlur);
        let meadow = CameraEffect::Background(BuiltinBackground::Meadow);
        open.picker.update(open.cx, |p, cx| p.choose(meadow, cx));
        assert_eq!(open.client.camera_effect(), meadow);
    }

    #[gpui::test]
    fn an_image_you_chose_becomes_a_choice_and_the_one_made(cx: &mut TestAppContext) {
        let open = picker(cx);
        let path = open.dir.path().join("beach.png");
        let beach = image::RgbImage::from_pixel(64, 36, image::Rgb([200, 180, 90]));
        beach.save(&path).unwrap();
        open.picker.update(open.cx, |p, cx| p.use_image(path, cx));
        assert!(run_jobs_until(&open.rt, open.cx, |cx| {
            open.picker.update(cx, |p, _| p.yours.is_some())
        }));
        assert_eq!(open.client.camera_effect(), CameraEffect::YourImage);
        let offered = offered(open.cx);
        assert_eq!(
            offered.last().map(String::as_str),
            Some("Background: your image")
        );
    }

    #[gpui::test]
    fn a_file_that_isnt_a_picture_says_so_and_changes_nothing(cx: &mut TestAppContext) {
        let open = picker(cx);
        let path = open.dir.path().join("notes.txt");
        std::fs::write(&path, "not a picture").unwrap();
        open.picker.update(open.cx, |p, cx| p.use_image(path, cx));
        assert!(run_jobs_until(&open.rt, open.cx, |cx| {
            open.picker.update(cx, |p, _| p.problem.is_some())
        }));
        assert_eq!(open.client.camera_effect(), CameraEffect::StrongBlur);
        let tree = a11y_tree::tree(open.cx);
        let said = tree.one("Status").label.clone().unwrap();
        assert!(said.starts_with("That isn't a picture"), "{said}");
        assert_eq!(tree.with_role("RadioButton").len(), 7);
    }
}
