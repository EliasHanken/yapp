//! Choosing what's done to your camera's picture before anyone gets it: no effect, a blur
//! as strong as you like, one of our backgrounds, or one of up to six pictures of yours.
//! It's in the camera's window (`camera_dialog.rs`). A choice is kept on this device and
//! applies at once, in a preview and in a call, without the camera going off or the
//! picture passing through "No effect" on the way (client-core's `effects`).
//!
//! The arrows only go from one to the next, and Enter or Space chooses: on the way past
//! "None" with your camera on, everyone would see your room.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Render, RenderImage, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    BackgroundPicture, BlurStrength, BuiltinBackground, CameraEffect, MOST_PICTURES, PictureId,
    background_thumbnail,
};

use crate::errors::sentence;
use crate::file_dialog;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::grid::{Grid, GridKey};
use crate::ui::menu::Scale;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;
use crate::ui::slider::slider;

/// How wide the picker is: four choices in a row.
pub(crate) const PICKER_WIDTH: f32 = 4.0 * CHOICE_WIDTH + 3.0 * BETWEEN;
const CHOICE_WIDTH: f32 = ART_WIDTH + 2.0 * AROUND_ART;
const BETWEEN: f32 = 2.0;
const AROUND_ART: f32 = 5.0;
/// A choice's little picture, in points.
const ART_WIDTH: f32 = 64.0;
const ART_HEIGHT: f32 = 40.0;
/// The same in pixels, on a screen with two a point.
const ART_PIXELS: (u32, u32) = (ART_WIDTH as u32 * 2, ART_HEIGHT as u32 * 2);

/// The blurs that have a name of their own.
const LIGHT_BLUR: CameraEffect = CameraEffect::Blur(BlurStrength::LIGHT);
const STRONG_BLUR: CameraEffect = CameraEffect::Blur(BlurStrength::STRONG);

/// How strong the blur can be, here and in the call's menu.
pub(crate) const STRENGTH: Scale = Scale {
    least: BlurStrength::LIGHT.get(),
    most: BlurStrength::MOST.get(),
    step: 5,
    usual: BlurStrength::STRONG.get(),
};

const FULL: &str = "You have six pictures. Remove one to add another.";
const NOT_REMOVED: &str = "YAPP couldn't remove that picture. Try again.";
const GONE: &str = "This picture is gone. Your room is blurred instead.";

/// What `effect` is called where it's only said.
pub(crate) fn name_of(effect: CameraEffect) -> &'static str {
    match effect {
        CameraEffect::None => "No effect",
        LIGHT_BLUR => "Light blur",
        STRONG_BLUR => "Strong blur",
        CameraEffect::Blur(_) => "Blur",
        CameraEffect::Background(builtin) => builtin_name(builtin),
        CameraEffect::YourPicture(_) => "Your picture",
    }
}

fn builtin_name(builtin: BuiltinBackground) -> &'static str {
    match builtin {
        BuiltinBackground::Dusk => "Dusk",
        BuiltinBackground::Mist => "Mist",
        BuiltinBackground::Meadow => "Meadow",
        BuiltinBackground::Ember => "Ember",
    }
}

/// One thing to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    /// As strong as you last had it.
    Blur,
    Background(BuiltinBackground),
    /// The `nth` of `of` pictures of yours, from 1.
    Yours {
        id: PictureId,
        nth: usize,
        of: usize,
    },
    /// Not an effect: asks for one more picture.
    Add,
}

impl Choice {
    fn is(self, effect: CameraEffect) -> bool {
        match (self, effect) {
            (Choice::None, CameraEffect::None) | (Choice::Blur, CameraEffect::Blur(_)) => true,
            (Choice::Background(one), CameraEffect::Background(other)) => one == other,
            (Choice::Yours { id, .. }, CameraEffect::YourPicture(other)) => id == other,
            _ => false,
        }
    }

    /// What it's called under its picture, and to a screen reader.
    fn names(self) -> (SharedString, SharedString) {
        let same = |name: &'static str| (name.into(), name.into());
        match self {
            Choice::None => ("None".into(), "No effect".into()),
            Choice::Blur => same("Blur"),
            Choice::Background(builtin) => {
                let name = builtin_name(builtin);
                (name.into(), format!("Background: {name}").into())
            }
            Choice::Yours { of: 1, .. } => ("Yours".into(), "Background: your picture".into()),
            Choice::Yours { nth, of, .. } => (
                format!("Yours {nth}").into(),
                format!("Background: your picture {nth} of {of}").into(),
            ),
            Choice::Add => ("Choose…".into(), "Add a picture of yours…".into()),
        }
    }
}

/// Every choice, in order, with your pictures `yours`.
fn choices(yours: &[PictureId]) -> Vec<Choice> {
    let of = yours.len();
    let yours = (yours.iter().zip(1..)).map(|(&id, nth)| Choice::Yours { id, nth, of });
    [Choice::None, Choice::Blur]
        .into_iter()
        .chain(BuiltinBackground::ALL.map(Choice::Background))
        .chain(yours)
        .chain((of < MOST_PICTURES).then_some(Choice::Add))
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

/// One of your pictures; `art` is it small, once it's read, if it can be.
struct Yours {
    id: PictureId,
    art: Option<Arc<RenderImage>>,
}

pub(crate) struct EffectsPicker {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    grid: Grid,
    /// Your pictures, the oldest first.
    yours: Vec<Yours>,
    /// Looks for them again. Until it's done, `yours` may be from before.
    looking: Option<Task<()>>,
    /// A picture is being added or removed.
    busy: bool,
    /// You chose something since that began.
    chose: bool,
    /// Why the last picture couldn't be used, or removed.
    problem: Option<String>,
    _released: Subscription,
}

impl EffectsPicker {
    /// It scrolls in `scroll`.
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        scroll: ScrollHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = EffectsPicker {
            theme,
            rt,
            client,
            grid: Grid::new(scroll, cx),
            yours: Vec::new(),
            looking: None,
            busy: false,
            chose: false,
            problem: None,
            _released: cx.on_release(|this, cx| this.show_yours(Vec::new(), cx)),
        };
        picker.light_chosen();
        picker.load_yours(cx);
        picker
    }

    fn choices(&self) -> Vec<Choice> {
        let mut yours: Vec<_> = self.yours.iter().map(|one| one.id).collect();
        if let CameraEffect::YourPicture(id) = self.client.camera_effect()
            && !yours.contains(&id)
        {
            // Chosen but not found yet, or gone: it still shows as the choice.
            yours.push(id);
        }
        choices(&yours)
    }

    /// The keys begin at what's chosen.
    fn light_chosen(&mut self) {
        let (choices, now) = (self.choices(), self.client.camera_effect());
        self.grid.holds(choices.len());
        if let Some(at) = choices.iter().position(|choice| choice.is(now)) {
            self.grid.light(at);
        }
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let effect = match choice {
            Choice::None => CameraEffect::None,
            Choice::Blur => CameraEffect::Blur(self.client.effect_settings().blur),
            Choice::Background(builtin) => CameraEffect::Background(builtin),
            Choice::Yours { id, .. } => CameraEffect::YourPicture(id),
            Choice::Add => return self.ask_for_picture(cx),
        };
        self.problem = None;
        self.chose = true;
        self.client.set_camera_effect(effect);
        self.light_chosen();
        cx.notify();
    }

    fn set_strength(&mut self, strength: u8, cx: &mut Context<Self>) {
        self.chose = true;
        let blur = CameraEffect::Blur(BlurStrength::new(strength));
        // A drag says where it is many times over.
        if self.client.camera_effect() != blur {
            self.client.set_camera_effect(blur);
            cx.notify();
        }
    }

    fn grid_key(&mut self, key: &GridKey, _: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => {
                self.grid.step(*step);
            }
            GridKey::Pick => {
                let lit = self
                    .grid
                    .lit()
                    .and_then(|at| self.choices().get(at).copied());
                if let Some(choice) = lit {
                    self.choose(choice, cx);
                }
            }
        }
        cx.notify();
    }

    /// Look which pictures you have, and show them among the choices.
    fn load_yours(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let (width, height) = ART_PIXELS;
        let job = (self.rt).spawn(async move {
            let mut yours = Vec::new();
            for picture in client.camera_pictures().await {
                let small = client.camera_picture_thumbnail(picture.id, width, height);
                yours.push((picture.id, small.await));
            }
            yours
        });
        // In place of a look that began before: that one may not know the newest.
        self.looking = Some(cx.spawn(async move |this, cx| {
            let Ok(yours) = job.await else { return };
            let yours = yours.into_iter().map(|(id, small)| Yours {
                id,
                art: small.and_then(|small| art(&small)),
            });
            let yours = yours.collect();
            let _ = this.update(cx, |this, cx| {
                this.looking = None;
                this.show_yours(yours, cx);
                this.light_chosen();
                cx.notify();
            });
        }));
    }

    fn show_yours(&mut self, yours: Vec<Yours>, cx: &mut App) {
        for old in std::mem::replace(&mut self.yours, yours) {
            if let Some(art) = old.art {
                // Or the GPU keeps it.
                cx.drop_image(art, None);
            }
        }
    }

    /// Ask for a picture with the system's file dialog, then use it.
    fn ask_for_picture(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let picked = file_dialog::one("Choose", cx);
        cx.spawn(async move |this, cx| {
            if let Some(path) = picked.await {
                let _ = this.update(cx, |this, cx| this.add_picture(path, cx));
            }
        })
        .detach();
    }

    /// Make the picture at `path` one of yours and choose it, unless you chose something
    /// else meanwhile. One that can't be read changes nothing and says why.
    fn add_picture(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let add = async move {
            let id = client.add_camera_picture(&path).await;
            id.map(Some).map_err(|e| sentence(&e.to_string()))
        };
        self.change_yours(add, cx);
    }

    /// Remove the picture `id` of yours: strong blur takes its place.
    fn remove_picture(&mut self, id: PictureId, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        // The button goes with the picture.
        self.grid.enter(window, cx);
        let client = self.client.clone();
        let remove = async move {
            let removed = client.remove_camera_picture(id).await;
            // The client logs why.
            removed.map(|()| None).map_err(|_| NOT_REMOVED.to_owned())
        };
        self.change_yours(remove, cx);
    }

    /// Do `change`, which answers with a picture to choose, if any.
    fn change_yours(
        &mut self,
        change: impl Future<Output = Result<Option<PictureId>, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.chose = false;
        self.problem = None;
        let (client, before) = (self.client.clone(), self.client.camera_effect());
        let job = self.rt.spawn(change);
        cx.spawn(async move |this, cx| {
            let stopped = |_| Err("That didn't work. Try again.".to_owned());
            let done = job.await.unwrap_or_else(stopped);
            // Also once the window is closed. What you chose since stays, here or in a menu.
            let chose = this.read_with(cx, |this, _| this.chose).unwrap_or(false);
            if let Ok(Some(id)) = done
                && !chose
                && client.camera_effect() == before
            {
                client.set_camera_effect(CameraEffect::YourPicture(id));
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.problem = done.err();
                this.load_yours(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_choice(
        &self,
        at: usize,
        choice: Choice,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let chosen = choice.is(self.client.camera_effect());
        let (name, said) = choice.names();
        let tile = div()
            .id(("camera-effect", at))
            .debug_selector(move || format!("camera-effect-{at}"))
            .aria_label(said)
            .map(|d| match choice {
                Choice::Add => d.role(Role::Button),
                _ => d.role(Role::RadioButton).aria_toggled(chosen.into()),
            })
            .relative()
            .w(px(CHOICE_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.0))
            .pt(px(AROUND_ART - 2.0))
            .pb(px(2.0))
            .rounded(px(t.radius.md))
            .border_2()
            .border_color(if chosen { c.accent } else { c.bg })
            .when(chosen, |d| d.bg(c.selected))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.grid.light(at);
                this.choose(choice, cx)
            }))
            .child(self.render_art(choice).when(chosen, |d| d.child(check(&t))))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(if chosen { c.text } else { c.muted })
                    .when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(name),
            );
        // The grid's own ring looks like the frame of what's chosen.
        let keys = self.grid.has_keys(window) && self.grid.lit() == Some(at);
        (self.grid.placed(at, tile, window)).when(keys, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(t.radius.md - 2.0))
                    .border_2()
                    .border_color(c.text),
            )
        })
    }

    fn render_art(&self, choice: Choice) -> Div {
        let t = self.theme;
        let c = t.colors;
        let frame = div()
            .relative()
            .w(px(ART_WIDTH))
            .h(px(ART_HEIGHT))
            .rounded(px(t.radius.sm))
            .overflow_hidden();
        let picture = match choice {
            Choice::None => return frame.bg(c.selected).child(room(1.0, &t)).child(you(&t)),
            Choice::Blur => return frame.bg(c.selected).child(room(0.25, &t)).child(you(&t)),
            Choice::Add => {
                return frame
                    .border_1()
                    .border_dashed()
                    .border_color(c.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Add, 16.0, c.text));
            }
            Choice::Background(builtin) => builtin_art(builtin),
            Choice::Yours { id, .. } => {
                let yours = self.yours.iter().find(|one| one.id == id);
                yours.and_then(|one| one.art.clone())
            }
        };
        frame
            .bg(c.rail)
            .children(picture.map(|picture| {
                img(picture)
                    .size_full()
                    .rounded(px(t.radius.sm))
                    .object_fit(ObjectFit::Cover)
            }))
            .child(you(&t))
    }

    /// What there is to set about the choice: how strong the blur is, or to remove your
    /// picture.
    fn render_more(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        match self.client.camera_effect() {
            CameraEffect::Blur(strength) => {
                let set = cx.listener(|this, strength: &u8, _, cx| {
                    this.set_strength(*strength, cx);
                });
                let set = move |at, window: &mut Window, cx: &mut App| set(&at, window, cx);
                let ends = div()
                    .flex()
                    .justify_between()
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child("Soft")
                    .child("Room hidden");
                let blur = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child("Strength")
                    .child(slider(
                        "camera-blur",
                        "Blur strength",
                        STRENGTH,
                        strength.get(),
                        set,
                        &t,
                    ))
                    .child(ends);
                Some(blur.into_any_element())
            }
            CameraEffect::YourPicture(id) => {
                let gone = match self.yours.iter().find(|one| one.id == id) {
                    Some(yours) => yours.art.is_none(),
                    None if self.busy || self.looking.is_some() => return None,
                    None => true,
                };
                let remove =
                    button::secondary_button("camera-remove-picture", "Remove picture", &t)
                        .debug_selector(|| "camera-remove-picture".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_picture(id, window, cx)
                        }));
                let more = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(Theme::space(2))
                    .children(gone.then(|| {
                        div()
                            .id("camera-picture-gone")
                            .role(Role::Status)
                            .aria_label(GONE)
                            .text_size(px(t.size.caption))
                            .text_color(t.colors.warning)
                            .child(GONE)
                    }))
                    .child(remove);
                Some(more.into_any_element())
            }
            _ => None,
        }
    }
}

/// The mark on what's chosen, in the corner of its picture.
fn check(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .debug_selector(|| "camera-effect-chosen".to_owned())
        .absolute()
        .top(px(3.0))
        .right(px(3.0))
        .size(px(16.0))
        .rounded_full()
        .bg(c.accent_strong)
        .border_1()
        .border_color(c.on_strong)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Check, 10.0, c.on_strong))
}

/// A room, as far as it's `seen`, from 0 to 1.
fn room(seen: f32, t: &Theme) -> Div {
    let shape = |left: f32, top: f32, width: f32, height: f32| {
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(px(2.0))
            .bg(t.colors.muted.opacity(seen))
    };
    div()
        .absolute()
        .inset_0()
        .child(shape(5.0, 6.0, 14.0, 11.0))
        .child(shape(48.0, 5.0, 4.0, 35.0))
        .child(shape(56.0, 12.0, 8.0, 28.0))
}

/// A small drawing of you, before whatever is behind.
fn you(t: &Theme) -> Div {
    let part = |left: f32, top: f32, width: f32, height: f32, round: f32| {
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(px(round))
            .bg(t.colors.accent)
    };
    div()
        .absolute()
        .inset_0()
        .child(part(25.0, 8.0, 14.0, 14.0, 7.0))
        .child(part(17.0, 25.0, 30.0, 26.0, 11.0))
}

impl Render for EffectsPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let choices = self.choices();
        self.grid.holds(choices.len());
        let full = !choices.contains(&Choice::Add);
        let tiles: Vec<_> = (choices.into_iter().enumerate())
            .map(|(at, choice)| self.render_choice(at, choice, window, cx))
            .collect();
        let note = match self.busy {
            true => Some("One moment…"),
            false => full.then_some(FULL),
        };
        div()
            .w(px(PICKER_WIDTH))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Background", &t))
            .child(
                self.grid
                    .frame(
                        div().id("camera-effects").aria_label("Background"),
                        window,
                        cx.listener(Self::grid_key),
                    )
                    .role(Role::RadioGroup)
                    .flex()
                    .flex_wrap()
                    .gap(px(BETWEEN))
                    .children(tiles),
            )
            .children(note.map(|note| {
                div()
                    .id("camera-pictures-note")
                    .role(Role::Status)
                    .aria_label(note)
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(note)
            }))
            .children(
                (self.problem.clone()).map(|why| problem(why, &t).text_size(px(t.size.caption))),
            )
            .children(self.render_more(cx))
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
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        let (handle, shown) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (picker, cx) = cx.add_window_view(move |_, cx| {
            EffectsPicker::new(handle, shown, ScrollHandle::new(), Theme::load(true), cx)
        });
        Open {
            picker,
            cx,
            client,
            rt,
            dir,
        }
    }

    impl Open<'_> {
        /// Add a picture that can be read, and wait until it's among the choices.
        fn add(&mut self) {
            let before = self.picker.read_with(self.cx, |p, _| p.yours.len());
            let path = self.file(before as u8);
            self.picker.update(self.cx, |p, cx| p.add_picture(path, cx));
            self.has(before + 1);
        }

        /// A picture that can be read, each `nth` another.
        fn file(&self, nth: u8) -> PathBuf {
            let path = self.dir.path().join(format!("beach-{nth}.png"));
            let beach = image::RgbImage::from_pixel(64, 36, image::Rgb([200, 180, nth]));
            beach.save(&path).unwrap();
            path
        }

        fn has(&mut self, count: usize) {
            let picker = self.picker.clone();
            assert!(run_jobs_until(&self.rt, self.cx, |cx| {
                picker.read_with(cx, |p, _| {
                    !p.busy && p.looking.is_none() && p.yours.len() == count
                })
            }));
        }

        fn offered(&mut self) -> Vec<String> {
            let tree = a11y_tree::tree(self.cx);
            assert_eq!(tree.one("RadioGroup").label.as_deref(), Some("Background"));
            let buttons = tree.with_role("RadioButton");
            buttons.iter().filter_map(|n| n.label.clone()).collect()
        }
    }

    #[gpui::test]
    fn the_choices_are_named_and_a_press_chooses_one(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        assert_eq!(
            open.offered(),
            [
                "No effect",
                "Blur",
                "Background: Dusk",
                "Background: Mist",
                "Background: Meadow",
                "Background: Ember",
            ]
        );
        assert!(a11y_tree::tree(open.cx).has("Button", "Add a picture of yours…"));
        assert_eq!(open.client.camera_effect(), STRONG_BLUR);
        let meadow = open.cx.debug_bounds("camera-effect-4").expect("drawn");
        (open.cx).simulate_click(meadow.center(), gpui::Modifiers::none());
        let meadow = CameraEffect::Background(BuiltinBackground::Meadow);
        assert_eq!(open.client.camera_effect(), meadow);
    }

    /// Arrowing past "None" with the camera on would show everyone the room.
    #[gpui::test]
    fn the_arrows_choose_nothing_until_enter(cx: &mut TestAppContext) {
        let open = picker(cx);
        open.cx.update(|window, cx| window.focus_next(cx));
        open.cx.simulate_keystrokes("left");
        assert_eq!(open.client.camera_effect(), STRONG_BLUR);
        open.cx.simulate_keystrokes("enter");
        assert_eq!(open.client.camera_effect(), CameraEffect::None);
        open.cx.simulate_keystrokes("right right space");
        let dusk = CameraEffect::Background(BuiltinBackground::Dusk);
        assert_eq!(open.client.camera_effect(), dusk);
    }

    #[gpui::test]
    fn a_blur_has_its_strength_which_is_there_again_after_a_background(cx: &mut TestAppContext) {
        let open = picker(cx);
        open.cx.update(|window, cx| window.focus_next(cx));
        open.cx.update(|window, cx| window.focus_next(cx));
        open.cx.simulate_keystrokes("end");
        let most = CameraEffect::Blur(BlurStrength::MOST);
        assert_eq!(open.client.camera_effect(), most);
        let choose = |open: &mut Open<'_>, choice| {
            open.picker.update(open.cx, |p, cx| p.choose(choice, cx));
            a11y_tree::tree(open.cx)
        };
        let mut open = open;
        let tree = choose(&mut open, Choice::Background(BuiltinBackground::Mist));
        assert!(tree.with_role("Slider").is_empty());
        let tree = choose(&mut open, Choice::Blur);
        assert_eq!(tree.one("Slider").value.as_deref(), Some("100 %"));
        assert_eq!(open.client.camera_effect(), most);
    }

    #[gpui::test]
    fn a_picture_you_add_is_chosen_and_removing_it_leaves_strong_blur(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        open.add();
        let first = open.client.camera_effect();
        assert!(matches!(first, CameraEffect::YourPicture(_)));
        assert_eq!(open.offered().last().unwrap(), "Background: your picture");
        open.add();
        assert_ne!(open.client.camera_effect(), first, "the new one");
        let last = "Background: your picture 2 of 2";
        assert_eq!(open.offered().last().unwrap(), last);

        let remove = open.cx.debug_bounds("camera-remove-picture");
        let remove = remove.expect("drawn").center();
        open.cx.simulate_click(remove, gpui::Modifiers::none());
        open.has(1);
        assert_eq!(open.client.camera_effect(), STRONG_BLUR);
        assert!(!a11y_tree::tree(open.cx).has("Button", "Remove picture"));
    }

    #[gpui::test]
    fn with_six_pictures_none_can_be_added_and_it_says_why(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        for _ in 0..MOST_PICTURES {
            open.add();
        }
        let tree = a11y_tree::tree(open.cx);
        assert!(!tree.has("Button", "Add a picture of yours…"));
        assert!(tree.has("Status", FULL));
        assert_eq!(open.offered().len(), 6 + MOST_PICTURES);
    }

    #[gpui::test]
    fn a_file_that_isnt_a_picture_says_so_and_changes_nothing(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        let path = open.dir.path().join("notes.txt");
        std::fs::write(&path, "not a picture").unwrap();
        open.picker.update(open.cx, |p, cx| p.add_picture(path, cx));
        assert!(run_jobs_until(&open.rt, open.cx, |cx| {
            open.picker.update(cx, |p, _| p.problem.is_some())
        }));
        assert_eq!(open.client.camera_effect(), STRONG_BLUR);
        let tree = a11y_tree::tree(open.cx);
        let said = tree.one("Alert").label.clone().unwrap();
        assert_eq!(
            said,
            "YAPP can't read this kind of picture. Try a JPEG or PNG."
        );
        assert_eq!(open.offered().len(), 6);
    }

    #[gpui::test]
    fn the_same_file_again_chooses_the_picture_you_have(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        open.add();
        let beach = open.client.camera_effect();
        open.client.set_camera_effect(CameraEffect::None);
        let path = open.file(0);
        open.picker.update(open.cx, |p, cx| p.add_picture(path, cx));
        open.has(1);
        assert_eq!(open.client.camera_effect(), beach);
    }

    /// Chosen while the file is still being read, here or in the call's menu.
    #[gpui::test]
    fn what_you_choose_while_a_picture_is_added_stays(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        for (nth, here) in [(0, true), (1, false)] {
            open.client.set_camera_effect(STRONG_BLUR);
            let path = open.file(nth);
            open.picker.update(open.cx, |p, cx| {
                p.add_picture(path, cx);
                match here {
                    // The same as before it began is a choice too.
                    true => p.choose(Choice::Blur, cx),
                    false => p.client.set_camera_effect(CameraEffect::None),
                }
            });
            open.has(usize::from(nth) + 1);
            let chosen = if here {
                STRONG_BLUR
            } else {
                CameraEffect::None
            };
            assert_eq!(open.client.camera_effect(), chosen);
        }
    }

    #[gpui::test]
    fn a_chosen_picture_that_is_gone_says_so_and_can_be_removed(cx: &mut TestAppContext) {
        let mut open = picker(cx);
        open.add();
        assert!(!a11y_tree::tree(open.cx).has("Status", GONE));
        let kept = walk(open.dir.path());
        let kept = (kept.iter()).find(|p| p.to_string_lossy().contains("-camera-background"));
        std::fs::remove_file(kept.expect("kept")).unwrap();
        open.picker.update(open.cx, |p, cx| p.load_yours(cx));
        assert!(
            !a11y_tree::tree(open.cx).has("Status", GONE),
            "not looked yet"
        );
        open.has(0);
        assert!(a11y_tree::tree(open.cx).has("Status", GONE));

        let remove = open.cx.debug_bounds("camera-remove-picture");
        let remove = remove.expect("drawn").center();
        open.cx.simulate_click(remove, gpui::Modifiers::none());
        open.has(0);
        assert_eq!(open.client.camera_effect(), STRONG_BLUR);
        assert_eq!(open.offered().len(), 6);
    }

    /// Every file under `dir`.
    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths
            .flat_map(|path| match path.is_dir() {
                true => walk(&path),
                false => vec![path],
            })
            .collect()
    }

    /// The keys may be on another one: their frame alone doesn't tell them apart.
    #[gpui::test]
    fn only_what_is_chosen_has_the_mark(cx: &mut TestAppContext) {
        let open = picker(cx);
        open.cx.update(|window, cx| window.focus_next(cx));
        for (keys, chosen) in [("right right", 1), ("enter", 3)] {
            open.cx.simulate_keystrokes(keys);
            let mark = open.cx.debug_bounds("camera-effect-chosen").expect("drawn");
            let tile = ["camera-effect-1", "camera-effect-3"][chosen / 2];
            let tile = open.cx.debug_bounds(tile).expect("drawn");
            assert!(tile.contains(&mark.center()), "{keys}");
        }
    }
}
