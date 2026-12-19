//! The Profile tab of Settings: your profile card, drawn large, is the editor
//! (docs/plans/2026-12-19-identity-and-settings.md). Click the banner or the picture to
//! pick a new one, and type the name and bio in place; Remove picture and Remove banner
//! sit under the card. On a server with profile extras (`profile_extras.v1`), beside the
//! card: your status sentence and when it clears, your colour, and whether your card
//! shows your local time (`extras`).
//!
//! Nothing is saved until Save: a save bar appears once something changed, saying what,
//! with Undo and Save. An unsaved change outlives Settings closing: it's kept for this
//! run of the app ([`Drafts`]) and shown again when Settings next opens, until it's
//! saved or undone.

mod changes;

use std::collections::HashMap;
use std::path::PathBuf;

use changes::{Changed, ImageChange, Shown, StatusChange};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, Focusable as _,
    FontWeight, Global, InteractiveElement as _, IntoElement, ObjectFit, ParentElement,
    PathPromptOptions, Render, Role, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, Subscription, Task, Window, div, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, ProfileImage};
use yapp_domain::{ProfileColour, ProfileImageId, UserId};
use yapp_protocol::http::{ProfileDto, UserDto};
use yapp_protocol::profile::StatusTextDto;

use crate::avatar::{self, Paint, ProfileImages, Ring, corner};
use crate::errors;
use crate::form;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::status_sentence::{self, StatusEnd};
use crate::text_input::{Cancel, Changed as TextChanged, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::load_failed::{load_failed, retry_button};

/// Escape was pressed in a field: the settings window closes.
pub struct Dismiss;

impl EventEmitter<Dismiss> for ProfileEditor {}

/// What would be saved: the name and bio that differ from the saved ones, trimmed.
#[derive(Debug, Default, PartialEq)]
struct Edits {
    name: Option<String>,
    bio: Option<String>,
}

impl Edits {
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.bio.is_none()
    }
}

/// The changes in `name` and `bio` from the saved `saved_name` and `saved_bio`.
fn edits(saved_name: &str, saved_bio: &str, name: &str, bio: &str) -> Edits {
    let (name, bio) = (name.trim(), bio.trim());
    Edits {
        name: (name != saved_name).then(|| name.to_owned()),
        bio: (bio != saved_bio).then(|| bio.to_owned()),
    }
}

/// The name and bio as typed, the picture and banner picked or removed, and the status,
/// colour and local time changed, not saved.
#[derive(Debug, Clone, PartialEq)]
struct Draft {
    name: String,
    bio: String,
    picture: Option<ImageChange>,
    banner: Option<ImageChange>,
    status: String,
    status_end: Option<StatusEnd>,
    colour: Option<Option<ProfileColour>>,
    local_time: Option<bool>,
    /// The picture and banner saved when the draft was kept, so a change that has
    /// since been saved (or overtaken) isn't shown again.
    base: (Option<ProfileImageId>, Option<ProfileImageId>),
}

impl Draft {
    fn new(name: impl Into<String>, bio: impl Into<String>) -> Self {
        Draft {
            name: name.into(),
            bio: bio.into(),
            picture: None,
            banner: None,
            status: String::new(),
            status_end: None,
            colour: None,
            local_time: None,
            base: (None, None),
        }
    }
}

/// Unsaved profile edits by account, for this run of the app: Settings is made anew
/// each time it opens, so they're kept here (in memory only, never written down).
#[derive(Default)]
struct Drafts(HashMap<UserId, Draft>);

impl Global for Drafts {}

impl Drafts {
    fn keep(&mut self, user: UserId, draft: Draft) {
        self.0.insert(user, draft);
    }

    fn get(&self, user: UserId) -> Option<&Draft> {
        self.0.get(&user)
    }

    fn forget(&mut self, user: UserId) {
        self.0.remove(&user);
    }
}

/// The card's width: larger than the card others see, as it's the editor.
const CARD_WIDTH: f32 = 420.0;
const PICTURE: f32 = 76.0;
const BANNER_HEIGHT: f32 = 176.0;
/// How far the picture and plate sit in from the banner's edges.
const INSET: f32 = 18.0;
/// The banner's group, so Change banner shows while the pointer is over it.
const BANNER_GROUP: &str = "profile-banner";

pub struct ProfileEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    profile: Remote<ProfileDto>,
    name: Entity<TextInput>,
    bio: Entity<TextInput>,
    images: ProfileImages,
    /// A picture picked or removed, waiting for Save.
    picture: Option<ImageChange>,
    /// A banner picked or removed, waiting for Save.
    banner: Option<ImageChange>,
    /// A save in flight (the card and the save bar wait for it).
    busy: bool,
    /// Outcome of the last save: a confirmation or an error.
    result: Option<Result<String, String>>,
    /// The server has status sentences, colours and local time (`profile_extras.v1`).
    extras: bool,
    /// Your status sentence as typed.
    status: Entity<TextInput>,
    /// When it clears, if chosen (`None`: as the saved one does).
    status_end: Option<StatusEnd>,
    /// Your sentence as saved.
    saved_status: Option<StatusTextDto>,
    /// A colour picked, waiting for Save (`Some(None)`: back to the app's own).
    colour: Option<Option<ProfileColour>>,
    /// Local time turned on or off, waiting for Save.
    local_time: Option<bool>,
    /// Whether your card shows your local time, as saved.
    saved_local_time: bool,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// What a save got done before it finished or stopped: the profile after the last step
/// that went through, which images and extras went, and why it stopped if it did.
#[derive(Default)]
struct Saved {
    profile: Option<ProfileDto>,
    picture: bool,
    banner: bool,
    status: bool,
    colour: bool,
    local_time: bool,
    error: Option<ClientError>,
}

/// The extras Save sends: the sentence (with its end worked out), the colour and local
/// time, each only if changed.
#[derive(Default)]
struct ExtrasEdits {
    status: Option<(StatusChange, Option<time::OffsetDateTime>)>,
    colour: Option<Option<ProfileColour>>,
    local_time: Option<bool>,
}

/// Save the name and bio, then the picture, then the banner, then the extras, stopping
/// at the first that fails.
async fn save_all(
    client: ClientHandle,
    edits: Edits,
    picture: Option<ImageChange>,
    banner: Option<ImageChange>,
    extras: ExtrasEdits,
) -> Saved {
    let mut saved = Saved::default();
    if !edits.is_empty() {
        match client
            .update_profile(edits.name.as_deref(), edits.bio.as_deref())
            .await
        {
            Ok(profile) => saved.profile = Some(profile),
            Err(e) => {
                saved.error = Some(e);
                return saved;
            }
        }
    }
    for (which, change) in [
        (ProfileImage::Avatar, picture),
        (ProfileImage::Banner, banner),
    ] {
        let Some(change) = change else {
            continue;
        };
        let done = match change {
            ImageChange::Set(path) => client.set_profile_image(which, &path).await,
            ImageChange::Remove => client.remove_profile_image(which).await,
        };
        match done {
            Ok(profile) => {
                saved.profile = Some(profile);
                match which {
                    ProfileImage::Avatar => saved.picture = true,
                    ProfileImage::Banner => saved.banner = true,
                }
            }
            Err(e) => {
                saved.error = Some(e);
                return saved;
            }
        }
    }
    if let Some((change, clear_at)) = extras.status {
        let done = match change {
            StatusChange::Clear => client.clear_status_text().await,
            StatusChange::Set { text, .. } => client.set_status_text(&text, clear_at).await,
        };
        match done {
            Ok(profile) => (saved.profile, saved.status) = (Some(profile), true),
            Err(e) => {
                saved.error = Some(e);
                return saved;
            }
        }
    }
    if let Some(colour) = extras.colour {
        match client.set_colour(colour).await {
            Ok(profile) => (saved.profile, saved.colour) = (Some(profile), true),
            Err(e) => {
                saved.error = Some(e);
                return saved;
            }
        }
    }
    if let Some(on) = extras.local_time {
        match client.set_local_time(on).await {
            Ok(profile) => (saved.profile, saved.local_time) = (Some(profile), true),
            Err(e) => saved.error = Some(e),
        }
    }
    saved
}

impl ProfileEditor {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let name = cx.new(|cx| {
            let mut input = TextInput::new("How others see your name", colors, cx);
            input.set_label("Display name", cx);
            input
        });
        let bio = cx.new(|cx| {
            let mut input = TextInput::new("A few words about you", colors, cx).multiline(4);
            input.set_label("Bio", cx);
            input
        });
        let mut subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, window, cx| {
                this.save(window, cx)
            }),
        ];
        let status = cx.new(|cx| {
            let mut input = TextInput::new("On a train until 3", colors, cx);
            input.set_label("What you're up to", cx);
            input
        });
        subs.push(
            cx.subscribe_in(&status, window, |this, _, _: &Submit, window, cx| {
                this.save(window, cx)
            }),
        );
        for input in [&name, &bio, &status] {
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| cx.emit(Dismiss)));
            subs.push(cx.subscribe(input, |this, _, _: &TextChanged, cx| this.edited(cx)));
        }
        // Tab out of the bio to the next control, as from every other field (#118).
        subs.push(form::tab_moves_on_from(&bio, window, cx));
        let mut editor = ProfileEditor {
            extras: client.server_has_profile_extras(),
            status,
            status_end: None,
            saved_status: None,
            colour: None,
            local_time: None,
            saved_local_time: false,
            theme,
            rt,
            client,
            profile: Remote::Loading,
            name,
            bio,
            images: ProfileImages::default(),
            picture: None,
            banner: None,
            busy: false,
            result: None,
            _subs: subs,
            _tasks: Vec::new(),
        };
        editor.load(cx);
        editor
    }

    /// Load the profile again if the last load failed (#117).
    pub fn retry_if_failed(&mut self, cx: &mut Context<Self>) {
        if self.profile.retry() {
            self.load(cx);
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let me = client.user_id();
        let job = self.rt.spawn(async move { client.profile(me).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let profile = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| this.loaded(profile, cx));
        }));
    }

    /// The profile arrived (or didn't): show it, with what you changed last time
    /// Settings was open if you didn't save it.
    fn loaded(&mut self, profile: Remote<ProfileDto>, cx: &mut Context<Self>) {
        self.profile = profile;
        if let Remote::Loaded(p) = &self.profile {
            let p = p.clone();
            self.remember_extras(&p);
            match cx
                .try_global::<Drafts>()
                .and_then(|d| d.get(p.user.id))
                .cloned()
            {
                Some(draft) => {
                    let (picture, banner) = draft.base;
                    self.picture = changes::still_waiting(draft.picture, picture, p.user.avatar);
                    self.banner = changes::still_waiting(draft.banner, banner, p.banner);
                    self.status_end = draft.status_end;
                    self.colour = draft.colour;
                    self.local_time = draft.local_time;
                    self.fill_with(draft.name, draft.bio, draft.status, cx);
                }
                None => self.fill(&p, cx),
            }
        }
        cx.notify();
    }

    /// Your sentence and local time as saved, from `profile` and this device.
    fn remember_extras(&mut self, profile: &ProfileDto) {
        self.saved_status = self
            .client
            .status_text_of(profile.user.id)
            .or_else(|| profile.status_text.clone());
        self.saved_local_time = profile.utc_offset_minutes.is_some() || self.client.local_time_on();
    }

    /// Show `profile` in the fields.
    fn fill(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) {
        let (name, bio) = (profile.user.display_name.clone(), profile.bio.clone());
        let status = self
            .saved_status
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default();
        self.fill_with(name, bio, status, cx);
    }

    fn fill_with(&mut self, name: String, bio: String, status: String, cx: &mut Context<Self>) {
        self.name.update(cx, |i, cx| i.set_text(name, cx));
        self.bio.update(cx, |i, cx| i.set_text(bio, cx));
        self.status.update(cx, |i, cx| i.set_text(status, cx));
    }

    /// The name and bio Save would save now; nothing until the profile has loaded.
    fn edits(&self, cx: &App) -> Edits {
        let Remote::Loaded(current) = &self.profile else {
            return Edits::default();
        };
        edits(
            &current.user.display_name,
            &current.bio,
            self.name.read(cx).text(),
            self.bio.read(cx).text(),
        )
    }

    /// What changed since the saved profile, by part.
    fn changed(&self, cx: &App) -> Changed {
        let edits = self.edits(cx);
        let extras = self.extras_edits(cx, time::OffsetDateTime::now_utc());
        Changed {
            picture: self.picture.is_some(),
            banner: self.banner.is_some(),
            name: edits.name.is_some(),
            bio: edits.bio.is_some(),
            status: extras.status.is_some(),
            colour: extras.colour.is_some(),
            local_time: extras.local_time.is_some(),
        }
    }

    /// The status, colour and local time Save would send at `now`; none without the
    /// feature or before the profile has loaded.
    fn extras_edits(&self, cx: &App, now: time::OffsetDateTime) -> ExtrasEdits {
        let Remote::Loaded(current) = &self.profile else {
            return ExtrasEdits::default();
        };
        if !self.extras {
            return ExtrasEdits::default();
        }
        let saved = self.saved_status.as_ref();
        let status = changes::status_change(saved, self.status.read(cx).text(), self.status_end)
            .map(|change| (change, changes::clear_at(self.status_end, saved, now)));
        ExtrasEdits {
            status,
            colour: changes::changed_to(current.colour, self.colour),
            local_time: changes::changed_to(self.saved_local_time, self.local_time),
        }
    }

    /// The colour the card shows: one picked, else the saved one.
    fn shown_colour(&self, profile: &ProfileDto) -> Option<ProfileColour> {
        self.colour.unwrap_or(profile.colour)
    }

    /// The sentence the card shows: as typed, else none.
    fn shown_sentence(&self, cx: &App) -> Option<String> {
        let typed = self.status.read(cx).text().trim();
        (self.extras && !typed.is_empty()).then(|| typed.to_owned())
    }

    fn pick_colour(&mut self, colour: Option<ProfileColour>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.colour = Some(colour);
        self.result = None;
        self.edited(cx);
    }

    fn choose_status_end(&mut self, end: StatusEnd, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.status_end = Some(end);
        self.result = None;
        self.edited(cx);
    }

    fn toggle_local_time(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let on = self.local_time.unwrap_or(self.saved_local_time);
        self.local_time = Some(!on);
        self.result = None;
        self.edited(cx);
    }

    /// Something was typed, picked or removed: keep it as a draft while it differs from
    /// what's saved, and let the save bar follow.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(current) = &self.profile else {
            return;
        };
        let me = current.user.id;
        let unsaved = self.changed(cx).any();
        let draft = Draft {
            picture: self.picture.clone(),
            banner: self.banner.clone(),
            status: self.status.read(cx).text().to_owned(),
            status_end: self.status_end,
            colour: self.colour,
            local_time: self.local_time,
            base: (current.user.avatar, current.banner),
            ..Draft::new(self.name.read(cx).text(), self.bio.read(cx).text())
        };
        let drafts = cx.default_global::<Drafts>();
        if unsaved {
            drafts.keep(me, draft);
        } else {
            drafts.forget(me);
        }
        cx.notify();
    }

    /// Ask for an image, then show it on the card, waiting for Save.
    fn pick_image(&mut self, which: ProfileImage, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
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
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.stage(which, Some(ImageChange::Set(path)), cx)
            });
        })
        .detach();
    }

    /// Remove the picture or banner shown, waiting for Save.
    fn remove_image(&mut self, which: ProfileImage, cx: &mut Context<Self>) {
        let Remote::Loaded(p) = &self.profile else {
            return;
        };
        let saved = match which {
            ProfileImage::Avatar => p.user.avatar.is_some(),
            ProfileImage::Banner => p.banner.is_some(),
        };
        self.stage(which, changes::removal(saved), cx);
    }

    fn stage(&mut self, which: ProfileImage, change: Option<ImageChange>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match which {
            ProfileImage::Avatar => self.picture = change,
            ProfileImage::Banner => self.banner = change,
        }
        self.result = None;
        self.edited(cx);
    }

    /// Put back what's saved: the name, the bio, the picture and the banner.
    fn undo(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(p) = &self.profile else {
            return;
        };
        if self.busy {
            return;
        }
        let p = p.clone();
        self.picture = None;
        self.banner = None;
        self.status_end = None;
        self.colour = None;
        self.local_time = None;
        self.result = None;
        self.fill(&p, cx);
        self.edited(cx);
    }

    /// Save everything that changed.
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.changed(cx).any() {
            return;
        }
        self.busy = true;
        self.result = None;
        let job = self.rt.spawn(save_all(
            self.client.clone(),
            self.edits(cx),
            self.picture.clone(),
            self.banner.clone(),
            self.extras_edits(cx, time::OffsetDateTime::now_utc()),
        ));
        self._tasks.push(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(saved) => this.saved(saved, cx),
                    Err(e) => this.result = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Show what a save got done; whatever didn't go stays changed, to try again.
    fn saved(&mut self, saved: Saved, cx: &mut Context<Self>) {
        if let Some(profile) = saved.profile {
            self.profile = Remote::Loaded(profile);
        }
        if saved.picture {
            self.picture = None;
        }
        if saved.banner {
            self.banner = None;
        }
        if saved.status {
            self.status_end = None;
        }
        if saved.colour {
            self.colour = None;
        }
        if saved.local_time {
            self.local_time = None;
        }
        if let Remote::Loaded(p) = &self.profile {
            let p = p.clone();
            self.remember_extras(&p);
        }
        self.result = Some(match saved.error {
            None => Ok("Saved".into()),
            Some(e) => Err(errors::user_message(&e, "the server")),
        });
        // The fields keep what's typed: saved, it's no longer a change.
        self.edited(cx);
    }

    /// Draw in `theme` from now on.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.name, &self.bio, &self.status] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    /// The banner as it'll be saved: a picked file, the saved image (fetched if
    /// needed) or your colour's band.
    fn render_backdrop(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) -> Div {
        let fill = |path: PathBuf| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(img(path).size_full().object_fit(ObjectFit::Cover))
        };
        let paint = Paint::of(profile.user.id, self.shown_colour(profile));
        let band = || crate::profile_card::band(paint, BANNER_HEIGHT);
        match changes::shown(profile.banner, self.banner.as_ref()) {
            Shown::Picked(path) => fill(path),
            Shown::Saved(id) => {
                match self
                    .images
                    .get(id, &self.client, &self.rt, cx, |e| &mut e.images)
                {
                    Some(path) => fill(path),
                    None => band(),
                }
            }
            Shown::Nothing => band(),
        }
    }

    /// The picture as it'll be saved: a picked file, the saved picture or your initials.
    fn render_face(
        &mut self,
        user: &UserDto,
        colour: Option<ProfileColour>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match changes::shown(user.avatar, self.picture.as_ref()) {
            Shown::Picked(path) => img(path)
                .size(px(PICTURE))
                .rounded(px(corner(PICTURE)))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            Shown::Saved(id) => {
                let picture = self
                    .images
                    .picture(id, PICTURE, &self.client, &self.rt, cx, |e| &mut e.images);
                avatar::avatar_in(user, picture, PICTURE, colour)
            }
            Shown::Nothing => avatar::avatar_in(
                &UserDto {
                    avatar: None,
                    ..user.clone()
                },
                None,
                PICTURE,
                colour,
            ),
        }
    }

    /// The card others see, as the editor.
    fn render_card(
        &mut self,
        profile: &ProfileDto,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let backdrop = self.render_backdrop(profile, cx);
        let colour = self.shown_colour(profile);
        let face = self.render_face(&profile.user, colour, cx);
        let status = self.client.my_status();
        let ring = avatar::presence_ring(status, &t);
        let reach = Ring::for_size(PICTURE).reach();
        let top = px(t.radius.xl - 1.0);
        let pick = |which| cx.listener(move |this: &mut Self, _, _, cx| this.pick_image(which, cx));
        let change_banner = div()
            .id("change-banner")
            .role(Role::Button)
            .aria_label("Change banner")
            .map(reachable)
            .occlude()
            .absolute()
            .top(Theme::space(3))
            .right(Theme::space(3))
            .px(Theme::space(3))
            .py(px(6.0))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(c.toast.opacity(0.85))
            .text_color(c.toast_text)
            .text_size(px(t.size.small))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            // Shown while the pointer is over the banner, and whenever it has the keys.
            .opacity(0.0)
            .group_hover(BANNER_GROUP, |s| s.opacity(1.0))
            .focus_visible(|s| s.opacity(1.0).border_color(c.focus_ring))
            .on_click(pick(ProfileImage::Banner))
            .child("Change banner");
        let change_picture = div()
            .id("change-picture")
            .role(Role::Button)
            .aria_label("Change picture")
            .map(reachable)
            .occlude()
            .flex_none()
            .relative()
            .cursor_pointer()
            .rounded(px(corner(PICTURE) + reach + 1.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(|s| s.opacity(0.9))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(pick(ProfileImage::Avatar))
            .child(avatar::ringed(face, PICTURE, ring, Some(c.panel)))
            .child(
                div()
                    .absolute()
                    .right(px(-2.0))
                    .bottom(px(-2.0))
                    .size(px(24.0))
                    .rounded_full()
                    .bg(c.toast)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Edit, 12.0, c.toast_text)),
            );
        let name_focused = self.name.focus_handle(cx).is_focused(window);
        let bio_focused = self.bio.focus_handle(cx).is_focused(window);
        let plate = div()
            .occlude()
            .flex_1()
            .min_w_0()
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.lg))
            .bg(c.panel.opacity(0.9))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                in_place(self.name.clone(), name_focused, &t)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(match self.extras {
                true => crate::profile_card::status_line(
                    "editor-status-line",
                    &profile.user.username,
                    status_sentence::shown(self.shown_sentence(cx).as_deref(), status),
                    status,
                    &t,
                )
                .into_any_element(),
                false => div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .truncate()
                    .child(format!("@{}", profile.user.username))
                    .into_any_element(),
            });
        let banner = div()
            .relative()
            .group(BANNER_GROUP)
            .flex_none()
            .h(px(BANNER_HEIGHT))
            .w_full()
            .rounded_t(top)
            .overflow_hidden()
            .child(
                backdrop
                    .id("banner-backdrop")
                    .cursor_pointer()
                    .on_click(pick(ProfileImage::Banner)),
            )
            .child(change_banner)
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(INSET))
                    .bottom(px(INSET))
                    .flex()
                    .items_end()
                    .gap(Theme::space(3))
                    .child(change_picture)
                    .child(plate),
            );
        div()
            .w_full()
            .max_w(px(CARD_WIDTH))
            .rounded(px(t.radius.xl))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(banner)
            .child(
                div()
                    .p(px(INSET))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .text_size(px(t.size.body))
                    .text_color(c.soft)
                    .child(in_place(self.bio.clone(), bio_focused, &t))
                    .children(self.render_chips(profile)),
            )
            .into_any_element()
    }

    /// The local-time and here-since chips as others will see them.
    fn render_chips(&self, profile: &ProfileDto) -> Option<Div> {
        if !self.extras {
            return None;
        }
        let t = self.theme;
        let now = time::OffsetDateTime::now_utc();
        let name = match profile.user.display_name.is_empty() {
            true => profile.user.username.as_str(),
            false => profile.user.display_name.as_str(),
        };
        let local_time = self
            .local_time
            .unwrap_or(self.saved_local_time)
            .then(|| {
                let offset = yapp_client_core::profile_extras::device_utc_offset();
                crate::profile_card::local_time_chip(name, offset.minutes(), now)
            });
        let here_since = profile
            .here_since
            .map(crate::profile_card::here_since_chip);
        let chips: Vec<_> = [
            ("editor-local-time", local_time),
            ("editor-here-since", here_since),
        ]
        .into_iter()
        .filter_map(|(id, text)| text.map(|text| crate::profile_card::fact_chip(id, text, &t)))
        .collect();
        (!chips.is_empty()).then(|| div().flex().flex_wrap().gap(px(6.0)).children(chips))
    }

    /// Beside the card: your status sentence and when it clears, your colour, and what
    /// your card shows.
    fn render_extras(
        &self,
        profile: &ProfileDto,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.extras {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let heading = |text: &'static str| {
            div()
                .text_size(px(t.size.body))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let typed = self.status.read(cx).text().to_owned();
        let saved_end = self
            .saved_status
            .as_ref()
            .and_then(|s| s.clear_at)
            .filter(|_| self.status_end.is_none() && !typed.trim().is_empty());
        let now = time::OffsetDateTime::now_utc();
        let status = div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Status"))
            .child(form::field("What you're up to", &self.status, &t, window, cx))
            .child(status_sentence::counter_label(
                "profile-status-counter",
                &typed,
                &t,
            ))
            .child(div().font_weight(FontWeight::MEDIUM).child("Clear it"))
            .child(status_sentence::end_strip(
                "status-end",
                self.status_end,
                &t,
                cx,
                Self::choose_status_end,
            ))
            .children(saved_end.map(|at| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(status_sentence::clears_line(at, now))
            }));
        let chosen = self.shown_colour(profile);
        let swatches = std::iter::once(None)
            .chain(ProfileColour::ALL.into_iter().map(Some))
            .map(|colour| self.render_swatch(profile.user.id, colour, chosen == colour, cx));
        let colour = div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Your colour"))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(swatches))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child("Your card's band, and your picture when you have none, take it on."),
            );
        let on = self.local_time.unwrap_or(self.saved_local_time);
        let detail = "Shows the time where you are, which tells people roughly where you live.";
        let local_time = div()
            .id("local-time-toggle")
            .debug_selector(|| "local-time-toggle".to_owned())
            .role(Role::CheckBox)
            .aria_label(SharedString::from(format!("Show my local time: {detail}")))
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .map(reachable)
            .flex()
            .items_start()
            .gap(Theme::space(3))
            .px(Theme::space(2))
            .py(px(6.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_local_time(cx)))
            .child(crate::ui::check_box::check_box(&t, on).mt(px(2.0)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().child("Show my local time"))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(detail),
                    ),
            );
        let card = div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(heading("On your card"))
            .child(local_time);
        Some(
            div()
                .flex_1()
                .min_w(px(260.0))
                .max_w(px(380.0))
                .flex()
                .flex_col()
                .gap(Theme::space(5))
                .text_size(px(t.size.small))
                .child(status)
                .child(colour)
                .child(card),
        )
    }

    /// One colour to pick (`None`: the app's own, from your id), a ring round the chosen
    /// one, which its name also says.
    fn render_swatch(
        &self,
        me: UserId,
        colour: Option<ProfileColour>,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let name = colour.map_or("None", avatar::colour_name);
        let said = match chosen {
            true => format!("{name}, chosen"),
            false => name.to_owned(),
        };
        let hint = match colour {
            Some(_) => name.to_owned(),
            None => "None: the colour the app picks for you".to_owned(),
        };
        let key = name.to_lowercase();
        let selector = format!("swatch-{key}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(said))
            .map(reachable)
            .tooltip(crate::ui::tooltip::Tooltip::builder(hint, t))
            .flex_none()
            .p(px(2.0))
            .rounded_full()
            .border_2()
            .border_color(if chosen { c.text } else { gpui::transparent_black() })
            .cursor_pointer()
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_colour(colour, cx)))
            .child(
                div()
                    .size(px(24.0))
                    .rounded_full()
                    .bg(Paint::of(me, colour).fill())
                    .when(colour.is_none(), |d| {
                        // The app's own colour, marked so it doesn't read as one of the eight.
                        d.flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Profile, 12.0, gpui::white()))
                    }),
            )
    }

    /// Remove picture and Remove banner, for whichever the card shows.
    fn render_removals(&self, profile: &ProfileDto, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let shows = |saved, change: &Option<ImageChange>| {
            changes::shown(saved, change.as_ref()) != Shown::Nothing
        };
        let picture = shows(profile.user.avatar, &self.picture);
        let banner = shows(profile.banner, &self.banner);
        if !picture && !banner {
            return None;
        }
        let remove =
            |which| cx.listener(move |this: &mut Self, _, _, cx| this.remove_image(which, cx));
        Some(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .when(picture, |d| {
                    d.child(
                        button::secondary_button("remove-avatar", "Remove picture", &t)
                            .on_click(remove(ProfileImage::Avatar)),
                    )
                })
                .when(banner, |d| {
                    d.child(
                        button::secondary_button("remove-banner", "Remove banner", &t)
                            .on_click(remove(ProfileImage::Banner)),
                    )
                }),
        )
    }

    /// The bar that appears once something changed: what, with Undo and Save.
    fn render_save_bar(&self, summary: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let saving: SharedString = match self.busy {
            true => "Saving…".into(),
            false => "Save".into(),
        };
        let action = |id: &'static str, label: SharedString| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .map(reachable)
                .debug_selector(move || id.to_owned())
                .px(Theme::space(3))
                .py(px(6.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .focus_visible(|s| s.border_color(c.focus_ring))
                .child(label)
        };
        div()
            .id("save-bar")
            .role(Role::Status)
            .aria_label(SharedString::from(summary.clone()))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .pl(Theme::space(4))
            .pr(px(6.0))
            .py(px(6.0))
            .rounded(px(t.radius.xl))
            .bg(c.toast)
            .text_color(c.toast_text)
            .shadow_md()
            .child(div().flex_1().min_w_0().child(summary))
            .child(
                action("profile-undo", "Undo".into())
                    .text_color(c.toast_action)
                    .hover(|s| s.bg(c.toast_line))
                    .when(self.busy, |d| d.opacity(0.6).cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.undo(cx);
                        // The bar goes away with its buttons: keep the keyboard on the card.
                        window.focus(&this.name.focus_handle(cx), cx);
                    })),
            )
            .child(
                action("save-profile", saving)
                    .bg(c.toast_text)
                    .text_color(c.toast)
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|s| s.opacity(0.9))
                    .when(self.busy, |d| d.opacity(0.6).cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save(window, cx);
                        window.focus(&this.name.focus_handle(cx), cx);
                    })),
            )
    }
}

/// A field typed in place on the card: a dashed underline says it can be edited, solid
/// in the focus colour while it has the keys.
fn in_place(input: Entity<TextInput>, focused: bool, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .pb(px(2.0))
        .border_b_1()
        .when(!focused, |d| d.border_dashed())
        .border_color(if focused { c.focus_ring } else { c.faint })
        .child(input)
}

impl Render for ProfileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        let t = self.theme;
        let c = t.colors;
        let profile = match &self.profile {
            Remote::Loading => return div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => {
                let retry = retry_button("profile-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_if_failed(cx)));
                return div()
                    .flex()
                    .flex_col()
                    .child(load_failed(e.clone(), retry, &t));
            }
            Remote::Loaded(p) => p.clone(),
        };
        let card = self.render_card(&profile, window, cx);
        let extras = self.render_extras(&profile, window, cx);
        let removals = self.render_removals(&profile, cx);
        let result = self.result.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        let bar = self
            .changed(cx)
            .summary()
            .map(|summary| self.render_save_bar(summary, cx));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .text_color(c.muted)
                    .child("Click anything on your card to change it. This is how others see you."),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(Theme::space(6))
                    .child(div().flex_1().min_w(px(300.0)).max_w(px(CARD_WIDTH)).child(card))
                    .children(extras),
            )
            .children(removals)
            .children(result)
            .children(bar)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::a11y_tree;

    fn saved() -> ProfileDto {
        ProfileDto {
            bio: "Hi".into(),
            ..ProfileDto::default_for(UserDto {
                id: UserId::new(),
                username: "ada".into(),
                display_name: "Ada".into(),
                avatar: None,
                bot: false,
            })
        }
    }

    /// The editor with `saved()` loaded, in a window, and the runtime its jobs run on
    /// (never driven: nothing reaches a server).
    fn editor(
        cx: &mut TestAppContext,
        dark: bool,
    ) -> (
        Entity<ProfileEditor>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
    ) {
        cx.update(|cx| {
            form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let client = rt
            .block_on(ClientHandle::open_offline(
                &dir.path().join("c.sqlite3"),
                UserId::new(),
            ))
            .unwrap();
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(move |window, cx| {
            ProfileEditor::new(handle, client, Theme::load(dark), window, cx)
        });
        cx.update(|_, cx| view.update(cx, |e, cx| e.loaded(Remote::Loaded(saved()), cx)));
        cx.run_until_parked();
        (view, cx, rt)
    }

    /// The editor as on a server with profile extras.
    fn with_extras(
        cx: &mut TestAppContext,
        dark: bool,
    ) -> (
        Entity<ProfileEditor>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
    ) {
        let (view, cx, rt) = editor(cx, dark);
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                e.extras = true;
                cx.notify();
            })
        });
        cx.run_until_parked();
        (view, cx, rt)
    }

    fn type_status(view: &Entity<ProfileEditor>, cx: &mut VisualTestContext, text: &str) {
        cx.update(|_, cx| {
            let input = view.read(cx).status.clone();
            input.update(cx, |i, cx| i.set_text(text.to_owned(), cx));
        });
        cx.run_until_parked();
    }

    fn click_labelled(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} drawn"));
        cx.simulate_click(at.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn without_the_feature_the_page_is_as_before(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = editor(cx, false);
        for absent in ["None, chosen", "Teal", "What you're up to", "Clear it"] {
            assert!(!has_label(cx, absent), "{absent}");
        }
        let tree = a11y_tree::tree(cx);
        assert!(tree.with_role("CheckBox").is_empty(), "no local time toggle");
    }

    #[gpui::test]
    fn the_colours_are_named_buttons_with_the_chosen_one_said(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = with_extras(cx, false);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("None, chosen").role, "Button");
        for name in [
            "Amber", "Teal", "Blue", "Violet", "Rose", "Green", "Slate", "Coral",
        ] {
            let swatch = tree.labelled(name);
            assert_eq!(swatch.role, "Button", "{name}");
            assert!(swatch.accepts("Focus"), "{name} takes the keys");
        }
    }

    #[gpui::test]
    fn a_picked_colour_waits_for_save_and_undo_puts_it_back(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, true);
        click_labelled(cx, "swatch-teal");
        assert!(has_label(cx, "Teal, chosen"));
        assert!(has_label(cx, "None"), "no longer chosen");
        assert!(has_label(cx, "You changed your colour"));
        click_labelled(cx, "profile-undo");
        assert!(has_label(cx, "None, chosen"));
        assert!(!has_label(cx, "Save"));
        cx.update(|_, cx| assert_eq!(view.read(cx).colour, None));
    }

    #[gpui::test]
    fn local_time_is_off_by_default_and_waits_for_save(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = with_extras(cx, false);
        let tree = a11y_tree::tree(cx);
        let toggle = tree.one("CheckBox");
        assert!(toggle.label.as_deref().unwrap_or("").starts_with("Show my local time"));
        assert_eq!(toggle.toggled.as_deref(), Some("False"));
        click_labelled(cx, "local-time-toggle");
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("CheckBox").toggled.as_deref(), Some("True"));
        assert!(has_label(cx, "You changed your local time"));
    }

    #[gpui::test]
    fn a_typed_status_shows_on_the_card_and_waits_for_save(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        assert!(has_label(cx, "@ada · Offline"), "the word, with none set");
        type_status(&view, cx, "Focusing until 17:00");
        assert!(has_label(cx, "@ada · Focusing until 17:00"), "on the card at once");
        assert!(has_label(cx, "You changed your status"));
        assert!(has_label(cx, "20/80"));
        type_status(&view, cx, "");
        assert!(!has_label(cx, "Save"), "emptied again: nothing to save");
    }

    #[gpui::test]
    fn an_end_alone_is_no_change_without_a_sentence(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        assert_eq!(a11y_tree::tree(cx).labelled("In 1 hour").role, "RadioButton");
        click_labelled(cx, "status-end-1");
        assert!(!has_label(cx, "Save"));
        type_status(&view, cx, "Lunch");
        assert!(has_label(cx, "You changed your status"));
    }

    fn type_name(view: &Entity<ProfileEditor>, cx: &mut VisualTestContext, name: &str) {
        cx.update(|_, cx| {
            let input = view.read(cx).name.clone();
            input.update(cx, |i, cx| i.set_text(name.to_owned(), cx));
        });
        cx.run_until_parked();
    }

    fn has_label(cx: &mut VisualTestContext, label: &str) -> bool {
        let tree = a11y_tree::tree(cx);
        tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
    }

    #[gpui::test]
    fn the_card_is_the_editor_and_every_part_is_reachable(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = editor(cx, false);
        let tree = a11y_tree::tree(cx);
        for button in ["Change banner", "Change picture"] {
            let node = tree.labelled(button);
            assert_eq!(node.role, "Button", "{button}");
            assert!(node.accepts("Focus"), "{button} takes the keys");
        }
        tree.labelled("Display name");
        tree.labelled("Bio");
    }

    #[gpui::test]
    fn the_save_bar_shows_only_once_something_changed(cx: &mut TestAppContext) {
        let (view, cx, _rt) = editor(cx, false);
        assert!(!has_label(cx, "Save"), "nothing changed, no save bar");
        type_name(&view, cx, "Ada L.");
        assert!(has_label(cx, "You changed your name"));
        assert!(has_label(cx, "Save"));
        assert!(has_label(cx, "Undo"));
        type_name(&view, cx, "Ada");
        assert!(!has_label(cx, "Save"), "typed back: nothing to save");
    }

    #[gpui::test]
    fn a_picked_banner_waits_for_save_and_says_so(cx: &mut TestAppContext) {
        let (view, cx, _rt) = editor(cx, true);
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                e.banner = Some(ImageChange::Set("/tmp/banner.png".into()));
                cx.notify();
            })
        });
        type_name(&view, cx, "Ada L.");
        assert!(has_label(cx, "You changed your banner and name"));
    }

    #[gpui::test]
    fn undo_puts_back_what_was_saved(cx: &mut TestAppContext) {
        let (view, cx, _rt) = editor(cx, false);
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                e.picture = Some(ImageChange::Remove);
                cx.notify();
            })
        });
        type_name(&view, cx, "Ada L.");
        let undo = cx
            .debug_bounds("profile-undo")
            .expect("the save bar's Undo");
        cx.simulate_click(undo.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let e = view.read(cx);
            assert_eq!(e.name.read(cx).text(), "Ada");
            assert_eq!(e.bio.read(cx).text(), "Hi");
            assert_eq!(e.picture, None);
            assert_eq!(e.banner, None);
        });
        assert!(!has_label(cx, "Save"));
    }

    #[test]
    fn nothing_changed_means_nothing_to_save() {
        let none = edits("Ada", "Hi", "Ada", "Hi");
        assert!(none.is_empty());
        assert!(
            edits("Ada", "Hi", " Ada ", "Hi\n").is_empty(),
            "spaces around the words aren't a change"
        );
    }

    #[test]
    fn only_what_changed_is_saved() {
        let e = edits("Ada", "Hi", "Ada", "Hello");
        assert_eq!(e.name, None);
        assert_eq!(e.bio.as_deref(), Some("Hello"));
        assert!(!e.is_empty());
        let e = edits("Ada", "Hi", "Ada L.", "Hi");
        assert_eq!(e.name.as_deref(), Some("Ada L."));
        assert_eq!(e.bio, None);
    }

    #[test]
    fn an_unsaved_draft_is_kept_for_its_account_until_saved_or_undone() {
        let (ada, bob) = (UserId::new(), UserId::new());
        let mut drafts = Drafts::default();
        drafts.keep(ada, Draft::new("Ada", "Typed but not saved"));
        assert_eq!(
            drafts.get(ada),
            Some(&Draft::new("Ada", "Typed but not saved"))
        );
        assert_eq!(drafts.get(bob), None, "another account's draft isn't shown");
        drafts.forget(ada);
        assert_eq!(drafts.get(ada), None);
    }
}
