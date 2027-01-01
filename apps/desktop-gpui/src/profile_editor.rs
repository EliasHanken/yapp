//! The Profile tab of Settings: your profile card, as others see it, is the editor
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
mod extras;

use std::collections::HashMap;
use std::path::PathBuf;

use changes::{Changed, ImageChange, Shown, StatusChange};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _, FontWeight, Global,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement, Render, Role,
    StatefulInteractiveElement as _, Styled, StyledImage as _, Subscription, Task, Window, div,
    img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{AccountKey, ClientError, ClientHandle, ProfileImage};
#[cfg(test)]
use yapp_domain::UserId;
use yapp_domain::{ProfileColour, ProfileImageId};
use yapp_protocol::http::{ProfileDto, UserDto};
use yapp_protocol::profile::StatusTextDto;

use crate::avatar::{self, BannerFile, Paint, ProfileImages, Ring, corner};
use crate::errors;
use crate::file_dialog;
use crate::icons::{Icon, icon};
use crate::profile_card::{self, BANNER_ROOM, PICTURE, Under};
use crate::remote::Remote;
use crate::settings::SettingsTab;
use crate::settings::find::{Findable as _, available};
use crate::shell::input_colors;
use crate::status_sentence::{self, EndTimer, Ending, Plan, Sentence, StatusEnd};
use crate::text_input::{Changed as TextChanged, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::note::note;
use crate::ui::problem::{outcome, problem};
use crate::ui::save_bar::{SaveBarIds, save_bar};
use crate::ui::waiting::waiting;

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
    /// As typed; `None` for what wasn't touched, which is whatever's saved by then.
    name: Option<String>,
    bio: Option<String>,
    picture: Option<ImageChange>,
    banner: Option<ImageChange>,
    status: Option<String>,
    status_end: Ending,
    colour: Option<Option<ProfileColour>>,
    local_time: Option<bool>,
    /// The picture and banner saved when the draft was kept, so a change that has
    /// since been saved (or overtaken) isn't shown again.
    base: (Option<ProfileImageId>, Option<ProfileImageId>),
}

impl Draft {
    fn new(name: Option<String>, bio: Option<String>) -> Self {
        Draft {
            name,
            bio,
            picture: None,
            banner: None,
            status: None,
            status_end: Ending::default(),
            colour: None,
            local_time: None,
            base: (None, None),
        }
    }
}

/// Unsaved profile edits by account, for this run of the app: Settings is made anew
/// each time it opens, so they're kept here (in memory only, never written down).
#[derive(Default)]
struct Drafts(HashMap<AccountKey, Draft>);

impl Global for Drafts {}

impl Drafts {
    fn keep(&mut self, whose: AccountKey, draft: Draft) {
        self.0.insert(whose, draft);
    }

    fn get(&self, whose: AccountKey) -> Option<&Draft> {
        self.0.get(&whose)
    }

    fn forget(&mut self, whose: AccountKey) {
        self.0.remove(&whose);
    }
}

/// The banner's group, so Change banner shows while the pointer is over it.
const BANNER_GROUP: &str = "profile-banner";

/// How asking for the newest profile goes.
#[derive(Clone, Copy, PartialEq)]
enum Asking {
    /// By its number: an answer to an earlier one is dropped.
    Now(u64),
    /// There was no answer. What was seen before is shown, if anything was.
    Failed,
}

pub struct ProfileEditor {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// As it was last seen, then as the server has it.
    profile: Remote<ProfileDto>,
    /// The server is being asked for it; `None` once it answered.
    asking: Option<Asking>,
    asks: u64,
    name: Entity<TextInput>,
    bio: Entity<TextInput>,
    images: ProfileImages,
    /// A picture picked or removed, waiting for Save.
    picture: Option<ImageChange>,
    /// A banner picked or removed, waiting for Save.
    banner: Option<ImageChange>,
    /// A save in flight (the card and the save bar wait for it).
    busy: bool,
    /// Settings draws the save bar under its page ([`Self::save_bar`]), so it stays in
    /// view however far the page scrolls; otherwise it's drawn under the card.
    save_bar_pinned: bool,
    /// Outcome of the last save: a confirmation or an error.
    result: Option<Result<String, String>>,
    /// Your status sentence as typed.
    status: Entity<TextInput>,
    /// When it goes: as its words say, as picked, or as the saved one does.
    status_end: Ending,
    /// Redraws what's said of that when it changes.
    end_changes: EndTimer,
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
    status: Option<StatusChange>,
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
    if let Some(change) = extras.status {
        let done = match change {
            StatusChange::Clear => client.clear_status_text().await,
            StatusChange::Set { text, clear_at } => client.set_status_text(&text, clear_at).await,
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
        rt: crate::job::Jobs,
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
            subs.push(cx.subscribe(input, |this, _, _: &TextChanged, cx| this.edited(cx)));
        }
        let mut editor = ProfileEditor {
            status,
            status_end: Ending::default(),
            end_changes: EndTimer::default(),
            saved_status: None,
            colour: None,
            local_time: None,
            saved_local_time: false,
            theme,
            rt,
            client,
            profile: Remote::Loading,
            asking: None,
            asks: 0,
            name,
            bio,
            images: ProfileImages::default(),
            picture: None,
            banner: None,
            busy: false,
            save_bar_pinned: false,
            result: None,
            _subs: subs,
            _tasks: Vec::new(),
        };
        let me = editor.client.user_id();
        if let Some(seen) = editor.client.remembered_profile(me) {
            editor.loaded(Remote::Loaded(seen), cx);
        }
        editor.load(cx);
        editor
    }

    /// Load the profile again if the last load failed (#117).
    pub fn retry_if_failed(&mut self, cx: &mut Context<Self>) {
        if self.profile.retry() || self.asking == Some(Asking::Failed) {
            self.load(cx);
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let me = client.user_id();
        self.asks += 1;
        let this_ask = Asking::Now(self.asks);
        self.asking = Some(this_ask);
        let job = self.rt.spawn(async move { client.profile(me).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let profile = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                if this.asking == Some(this_ask) {
                    this.newest_answered(profile, cx);
                }
            });
        }));
    }

    #[cfg(test)]
    pub(crate) fn status_field(&self) -> &Entity<TextInput> {
        &self.status
    }

    /// The server has status sentences, colours and local time (`profile_extras.v1`).
    fn has_extras(&self) -> bool {
        available(&self.client, SettingsTab::Profile, "Status")
    }

    /// Your profile is `saved`.
    #[cfg(test)]
    pub(crate) fn pretend_saved(&mut self, saved: ProfileDto, cx: &mut Context<Self>) {
        self.loaded(Remote::Loaded(saved), cx);
    }

    fn newest_answered(&mut self, profile: Remote<ProfileDto>, cx: &mut Context<Self>) {
        let answered = profile.loaded().is_some();
        self.asking = (!answered).then_some(Asking::Failed);
        match answered || self.profile.loaded().is_none() {
            true => self.loaded(profile, cx),
            false => cx.notify(),
        }
    }

    /// The profile arrived (or didn't): show it, with what you changed last time
    /// Settings was open if you didn't save it.
    fn loaded(&mut self, profile: Remote<ProfileDto>, cx: &mut Context<Self>) {
        self.profile = profile;
        if let Remote::Loaded(p) = &self.profile {
            let p = p.clone();
            self.remember_extras(&p);
            let whose = self.client.account_key();
            let draft = (cx.try_global::<Drafts>().and_then(|d| d.get(whose))).cloned();
            if let Some(draft) = &draft {
                let (picture, banner) = draft.base;
                self.picture =
                    changes::still_waiting(draft.picture.clone(), picture, p.user.avatar);
                self.banner = changes::still_waiting(draft.banner.clone(), banner, p.banner);
                self.status_end = draft.status_end.clone();
                self.colour = draft.colour;
                self.local_time = draft.local_time;
            }
            // What wasn't touched is as it's saved now, so saving never puts back what it
            // was.
            self.fill(&p, draft, cx);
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

    /// Show `profile` in the fields, with what `draft` has typed over it.
    fn fill(&mut self, profile: &ProfileDto, draft: Option<Draft>, cx: &mut Context<Self>) {
        let (name, bio, status) = draft.map_or((None, None, None), |d| (d.name, d.bio, d.status));
        let saved_status = self.saved_status.as_ref().map(|s| s.text.clone());
        let fields = [
            (
                &self.name,
                name.unwrap_or_else(|| profile.user.display_name.clone()),
            ),
            (&self.bio, bio.unwrap_or_else(|| profile.bio.clone())),
            (&self.status, status.or(saved_status).unwrap_or_default()),
        ];
        for (field, text) in fields {
            // Set only if it differs: whoever is typing keeps their place.
            if field.read(cx).text() != text {
                field.update(cx, |i, cx| i.set_text(text, cx));
            }
        }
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
        let extras = self.extras_edits(cx);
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

    /// The status, colour and local time Save would send; none without the feature or
    /// before the profile has loaded.
    fn extras_edits(&self, cx: &App) -> ExtrasEdits {
        let Remote::Loaded(current) = &self.profile else {
            return ExtrasEdits::default();
        };
        if !self.has_extras() {
            return ExtrasEdits::default();
        }
        let planned = self.planned_status(cx);
        let status = changes::status_change(self.saved_status.as_ref(), planned);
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

    /// The sentence the card shows at `now`: as typed, with the end it would have, else
    /// none.
    fn shown_sentence(&self, cx: &App, now: time::OffsetDateTime) -> Option<Sentence> {
        let Plan { text, clear_at, .. } = self.planned_status(cx);
        let shows = self.has_extras() && !text.is_empty();
        shows.then(|| Sentence::new(text, clear_at, false, now))
    }

    /// The status Save would set.
    fn planned_status(&self, cx: &App) -> Plan {
        let (typed, saved) = (self.status.read(cx).text(), self.saved_status.as_ref());
        status_sentence::plan(typed, &self.status_end, saved)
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
        self.result = None;
        let (saved, now) = (self.saved_status.as_ref(), time::OffsetDateTime::now_utc());
        let typed = self.status.read(cx).text();
        if let Some(instead) = self.status_end.pick(end, typed, saved, now) {
            self.status.update(cx, |i, cx| i.set_text(instead, cx));
        }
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
        let (saved, now) = (self.saved_status.as_ref(), time::OffsetDateTime::now_utc());
        self.status_end
            .follow(self.status.read(cx).text(), saved, now);
        let unsaved = self.changed(cx).any();
        let typed = |field: &Entity<TextInput>, saved: &str| {
            let text = field.read(cx).text();
            (text != saved).then(|| text.to_owned())
        };
        let status = self.saved_status.as_ref().map_or("", |s| s.text.as_str());
        let draft = Draft {
            picture: self.picture.clone(),
            banner: self.banner.clone(),
            status: typed(&self.status, status),
            status_end: self.status_end.clone(),
            colour: self.colour,
            local_time: self.local_time,
            base: (current.user.avatar, current.banner),
            ..Draft::new(
                typed(&self.name, &current.user.display_name),
                typed(&self.bio, &current.bio),
            )
        };
        let whose = self.client.account_key();
        let drafts = cx.default_global::<Drafts>();
        if unsaved {
            drafts.keep(whose, draft);
        } else {
            drafts.forget(whose);
        }
        cx.notify();
    }

    /// Ask for an image, then [try](Self::picked) it.
    fn pick_image(&mut self, which: ProfileImage, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let picked = file_dialog::one("Choose", cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.picked(which, path, cx));
        })
        .detach();
    }

    /// Show the image at `path` on the card, waiting for Save, or say why it can't be.
    fn picked(&mut self, which: ProfileImage, path: PathBuf, cx: &mut Context<Self>) {
        let tried = self.rt.spawn(avatar::refusal(path.clone(), which));
        cx.spawn(async move |this, cx| {
            let refusal = tried.await.unwrap_or_else(|e| Some(e.to_string()));
            let _ = this.update(cx, |this, cx| match refusal {
                None => this.stage(which, Some(ImageChange::Set(path)), cx),
                Some(why) => {
                    this.result = Some(Err(why));
                    cx.notify();
                }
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
        self.status_end = Ending::default();
        self.colour = None;
        self.local_time = None;
        self.result = None;
        self.fill(&p, None, cx);
        self.edited(cx);
    }

    /// Save everything that changed.
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.changed(cx).any() {
            return;
        }
        let extras = self.extras_edits(cx);
        if let Some(StatusChange::Set { clear_at, .. }) = &extras.status
            && clear_at.is_some_and(|at| at <= time::OffsetDateTime::now_utc())
        {
            // The line under the status says when, and what to do.
            self.result = Some(Err("Not saved: your status's end has passed.".into()));
            return cx.notify();
        }
        self.busy = true;
        self.result = None;
        let job = self.rt.spawn(save_all(
            self.client.clone(),
            self.edits(cx),
            self.picture.clone(),
            self.banner.clone(),
            extras,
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
        let newer = saved.profile.is_some();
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
            self.status_end = Ending::default();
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
        if saved.status {
            self.leave_the_end_out(cx);
        }
        self.result = Some(match saved.error {
            None => Ok("Saved".into()),
            Some(e) => Err(errors::user_message(&e, "the server")),
        });
        // The fields keep what's typed: saved, it's no longer a change.
        self.edited(cx);
        // An answer from before the save would undo it on the page.
        if matches!(self.asking, Some(Asking::Now(_))) {
            match newer {
                true => self.asking = None,
                false => self.load(cx),
            }
        }
    }

    /// The status was saved without the end its words said: the field shows it as saved.
    fn leave_the_end_out(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved_status.as_ref();
        let without = status_sentence::without_end(self.status.read(cx).text(), saved);
        if let Some(text) = without.filter(|text| saved.is_some_and(|s| s.text == *text)) {
            self.status.update(cx, |i, cx| i.set_text(text, cx));
        }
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

    /// The banner as it'll be saved: a picked file, the saved one (fetched if needed) or
    /// your colour's band.
    fn render_banner(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) -> Div {
        let file = match changes::shown(profile.banner, self.banner.as_ref()) {
            Shown::Picked(path) => Some(BannerFile::Picked(path)),
            Shown::Saved(id) => Some(BannerFile::Saved(id)),
            Shown::Nothing => None,
        };
        let made = file.map(|file| {
            self.images
                .banner(file, BANNER_ROOM, &self.client, &self.rt, cx, |e| {
                    &mut e.images
                })
        });
        let paint = Paint::of(profile.user.id, self.shown_colour(profile));
        profile_card::banner(made.as_ref(), paint, &self.theme)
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
        let banner = self.render_banner(profile, cx);
        let colour = self.shown_colour(profile);
        let face = self.render_face(&profile.user, colour, cx);
        let status = self.client.my_status();
        let ring = avatar::presence_ring(status, &t);
        let reach = Ring::for_size(PICTURE).reach();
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
            // Shown while the pointer is over the banner or it, and whenever it has the keys.
            .opacity(0.0)
            .group_hover(BANNER_GROUP, |s| s.opacity(1.0))
            .hover(|s| s.opacity(1.0))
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
            .child(avatar::ringed(face, PICTURE, ring))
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
        let name = in_place(self.name.clone(), name_focused, &t)
            .text_size(px(profile_card::name_size(self.name.read(cx).text())))
            .font_weight(FontWeight::SEMIBOLD)
            .into_any_element();
        let now = time::OffsetDateTime::now_utc();
        let under = Under {
            username: profile.user.username.clone(),
            bot: None,
            status,
            local_time: self.shown_local_time(profile, now),
            sentence: self.shown_sentence(cx, now),
        };
        let head = profile_card::head(name, under, change_picture.into_any_element(), &t);
        div()
            .debug_selector(|| "your-card".to_owned())
            .w_full()
            .rounded(px(t.radius.xl))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_color(c.text)
            .text_size(px(t.size.body))
            .child(
                banner
                    .id("banner")
                    .group(BANNER_GROUP)
                    .cursor_pointer()
                    .on_click(pick(ProfileImage::Banner))
                    .child(change_banner),
            )
            .child(
                div()
                    .p(Theme::space(4))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .child(head)
                    .child(in_place(self.bio.clone(), bio_focused, &t).text_color(c.soft)),
            )
            .into_any_element()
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
    /// From now on the save bar is drawn by whoever shows this, through [`Self::save_bar`].
    pub fn pin_save_bar(&mut self) {
        self.save_bar_pinned = true;
    }

    /// The save bar while something changed, for Settings to pin under its page.
    pub fn save_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let summary = self.changed(cx).summary()?;
        Some(self.render_save_bar(summary, cx).into_any_element())
    }

    /// Save, from the bar or by ⌘S. The bar goes with its button: the keys go to the name.
    pub fn save_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changed(cx).any() {
            self.save(window, cx);
            window.focus(&self.name.focus_handle(cx), cx);
        }
    }

    fn render_save_bar(&self, summary: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ids = SaveBarIds {
            undo: "profile-undo",
            save: "save-profile",
        };
        // The bar goes away with its buttons: keep the keyboard on the card.
        let undo = cx.listener(|this: &mut Self, _, window, cx| {
            this.undo(cx);
            window.focus(&this.name.focus_handle(cx), cx);
        });
        let save = cx.listener(|this: &mut Self, _, window, cx| this.save_by_key(window, cx));
        save_bar(ids, summary, self.busy, undo, save, &self.theme)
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
        let profile = match &self.profile {
            Remote::Loading => {
                let place = (profile_card::WIDTH, 260.0);
                return div().child(waiting("editor-coming", "Loading your profile…", place, &t));
            }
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
        let changes = (self.has_extras().then(|| self.planned_status(cx)))
            .and_then(|planned| planned.says_until(time::OffsetDateTime::now_utc()));
        self.end_changes.follow(changes, cx);
        let card = self.render_card(&profile, window, cx);
        let extras = self.render_extras(&profile, window, cx);
        let removals = self.render_removals(&profile, cx);
        let old = (self.asking == Some(Asking::Failed)).then(|| {
            let retry = retry_button("profile-again", &t)
                .on_click(cx.listener(|this, _, _, cx| this.retry_if_failed(cx)));
            let says = "Your profile may have changed since. It couldn't be refreshed.";
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Theme::space(3))
                .child(problem(says, &t))
                .child(retry)
        });
        let result = self.result.clone().map(|r| outcome(r, &t));
        let bar = match self.save_bar_pinned {
            true => None,
            false => self.save_bar(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(note(
                "Click anything on your card to change it. This is how others see you.",
                &t,
            ))
            .children(old)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(Theme::space(6))
                    .child(
                        div()
                            .flex_none()
                            .w(px(profile_card::WIDTH))
                            // A small window's page is narrower than a card.
                            .max_w_full()
                            .findable("Your card")
                            .child(card),
                    )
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
    use crate::form;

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
        cx.update(crate::keys::bind_keys);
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
        let handle = crate::job::Jobs::on(rt.handle());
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
                e.client.pretend_server_has_profile_extras(true);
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
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} drawn"));
        cx.simulate_click(at.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn without_the_feature_the_page_is_as_before(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = editor(cx, false);
        for absent in ["None, chosen", "Teal", "What you're up to", "When it goes"] {
            assert!(!has_label(cx, absent), "{absent}");
        }
        let tree = a11y_tree::tree(cx);
        assert!(
            tree.with_role("CheckBox").is_empty(),
            "no local time toggle"
        );
    }

    #[gpui::test]
    fn the_card_is_no_wider_than_the_page(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = with_extras(cx, false);
        // As wide as the page is in a window of 1200, of 600 and in the narrowest.
        for (page, wide) in [(640.0, profile_card::WIDTH), (336.0, 336.0), (296.0, 296.0)] {
            cx.simulate_resize(gpui::size(px(page), px(900.0)));
            cx.run_until_parked();
            let card = cx.debug_bounds("your-card").expect("drawn");
            assert_eq!((card.left(), card.right()), (px(0.0), px(wide)), "{page}");
        }
    }

    #[gpui::test]
    fn the_colours_are_named_buttons_with_the_chosen_one_said(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = with_extras(cx, false);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("None, chosen").role, "Button");
        tree.explains(&[
            "Click anything on your card to change it. This is how others see you.",
            "Your card's band, and your picture when you have none, take it on.",
        ]);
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
        assert!(
            toggle
                .label
                .as_deref()
                .unwrap_or("")
                .starts_with("Show my local time")
        );
        assert_eq!(toggle.toggled.as_deref(), Some("False"));
        click_labelled(cx, "local-time-toggle");
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("CheckBox").toggled.as_deref(), Some("True"));
        assert!(has_label(cx, "You changed your local time"));
    }

    #[gpui::test]
    fn a_typed_status_shows_on_the_card_and_waits_for_save(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        assert!(cx.debug_bounds("card-sentence").is_none(), "none set");
        type_status(&view, cx, "Focusing");
        assert!(has_label(cx, "Focusing"), "on the card at once");
        assert!(has_label(cx, "Offline"), "beside the word");
        assert!(has_label(cx, "You changed your status"));
        assert!(has_label(cx, "8/80"));
        type_status(&view, cx, "");
        assert!(!has_label(cx, "Save"), "emptied again: nothing to save");
    }

    #[gpui::test]
    fn an_end_alone_is_no_change_without_a_sentence(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        assert_eq!(a11y_tree::tree(cx).labelled("1 hour").role, "RadioButton");
        click_labelled(cx, "status-end-2");
        assert!(!has_label(cx, "Save"));
        type_status(&view, cx, "Lunch");
        assert!(has_label(cx, "You changed your status"));
    }

    #[gpui::test]
    fn the_card_shows_when_the_status_would_end(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        type_status(&view, cx, "Lunch");
        click_labelled(cx, "status-end-3");
        assert!(has_label(cx, "Lunch until midnight"));
        assert!(has_label(cx, "Goes at midnight."));
    }

    #[gpui::test]
    fn an_end_in_the_words_is_read_here_too(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        let planned =
            |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).planned_status(cx));
        type_status(&view, cx, "Lunch until midnight");
        let read = planned(cx);
        assert!(read.text == "Lunch" && read.clear_at.is_some());
        assert!(has_label(cx, "Lunch until midnight"), "on the card");
        assert!(has_label(cx, "Goes at midnight, read from your words."));
        assert!(has_label(cx, "5/80"), "what's saved is counted");
        click_labelled(cx, "status-end-0");
        let kept = planned(cx);
        assert_eq!(
            (kept.text.as_str(), kept.clear_at),
            ("Lunch until midnight", None)
        );
        click_labelled(cx, "status-end-2");
        cx.update(|_, cx| assert_eq!(view.read(cx).status.read(cx).text(), "Lunch"));
    }

    #[gpui::test]
    fn a_saved_status_is_shown_without_the_end_that_was_read(cx: &mut TestAppContext) {
        let (view, cx, _rt) = with_extras(cx, false);
        type_status(&view, cx, "Lunch until midnight");
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                let mut profile = e.profile.loaded().expect("loaded").clone();
                let Plan { text, clear_at, .. } = e.planned_status(cx);
                profile.status_text = Some(StatusTextDto { text, clear_at });
                let saved = Saved {
                    profile: Some(profile),
                    status: true,
                    ..Saved::default()
                };
                e.saved(saved, cx)
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).status.read(cx).text(), "Lunch"));
        assert!(!has_label(cx, "You changed your status"));
    }

    /// Settings with "Lunch until midnight" typed, and that end behind you.
    fn too_late(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProfileEditor>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
    ) {
        let (view, cx, rt) = with_extras(cx, false);
        type_status(&view, cx, "Lunch until midnight");
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                let passed = time::OffsetDateTime::now_utc() - time::Duration::minutes(1);
                e.status_end.pretend_at(passed);
                e.edited(cx);
            })
        });
        cx.run_until_parked();
        (view, cx, rt)
    }

    #[gpui::test]
    fn an_end_that_has_passed_isnt_saved_as_tomorrows(cx: &mut TestAppContext) {
        let (view, cx, _rt) = too_late(cx);
        let tree = a11y_tree::tree(cx);
        let said = |start: &str| {
            let labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            labels.filter(|l| l.starts_with(start)).count()
        };
        assert_eq!(said("Its end passed "), 1);
        assert_eq!(said("Goes "), 0);
        cx.update(|window, cx| view.update(cx, |e, cx| e.save(window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let e = view.read(cx);
            assert!(!e.busy, "nothing is sent");
            let why = e.result.clone().and_then(Result::err);
            assert_eq!(
                why.as_deref(),
                Some("Not saved: your status's end has passed.")
            );
        });
        type_status(&view, cx, "Long lunch until midnight");
        cx.update(|_, cx| {
            let plan = view.read(cx).planned_status(cx);
            assert!(
                !plan.has_ended(time::OffsetDateTime::now_utc()),
                "new words"
            );
        });
    }

    #[gpui::test]
    fn a_draft_opened_again_has_the_end_it_had(cx: &mut TestAppContext) {
        let (view, cx, _rt) = too_late(cx);
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                let saved = e.profile.loaded().expect("loaded").clone();
                e.status_end = Ending::default();
                e.pretend_saved(saved, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let plan = view.read(cx).planned_status(cx);
            assert_eq!(plan.text, "Lunch");
            assert!(plan.has_ended(time::OffsetDateTime::now_utc()));
        });
    }

    #[gpui::test]
    fn the_card_is_the_one_others_see(cx: &mut TestAppContext) {
        let (_view, cx, _rt) = editor(cx, true);
        let banner = cx.debug_bounds("banner-drawn").expect("their band");
        let (width, height) = (profile_card::WIDTH - 2.0, BANNER_ROOM.height);
        assert_eq!(banner.size, gpui::size(px(width), px(height)));
        let picture = a11y_tree::tree(cx);
        assert_eq!(picture.labelled("Change picture").role, "Button");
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
    fn pinned_the_save_bar_is_drawn_by_settings_not_in_the_page(cx: &mut TestAppContext) {
        let (view, cx, _rt) = editor(cx, false);
        cx.update(|_, cx| view.update(cx, |e, _| e.pin_save_bar()));
        type_name(&view, cx, "Ada L.");
        assert!(
            !has_label(cx, "Save"),
            "not in the page, which scrolls away"
        );
        let bar = cx.update(|_, cx| view.update(cx, |e, cx| e.save_bar(cx).is_some()));
        assert!(bar, "handed to Settings to pin under the page");
        type_name(&view, cx, "Ada");
        let bar = cx.update(|_, cx| view.update(cx, |e, cx| e.save_bar(cx).is_some()));
        assert!(!bar, "nothing to save");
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
    fn a_picture_nobody_would_see_is_refused_where_its_picked(cx: &mut TestAppContext) {
        use yapp_rendition::samples::{png, png_claiming};
        let (view, cx, rt) = editor(cx, false);
        // The runtime is driven here, so let the profile it asked for fail first.
        assert!(form::testing::run_jobs_until(&rt, cx, |cx| {
            cx.update(|_, cx| view.read(cx).asking == Some(Asking::Failed))
        }));
        cx.update(|_, cx| view.update(cx, |e, cx| e.pretend_saved(saved(), cx)));
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let small = png(&image::RgbaImage::new(30, 20));
        let (small, large) = (
            file("small", small),
            file("large", png_claiming(6000, 6000)),
        );
        // Picks it, and waits until it's on the card or refused.
        let pick = |cx: &mut VisualTestContext, which, path: &PathBuf| {
            cx.update(|_, cx| view.update(cx, |e, cx| e.picked(which, path.clone(), cx)));
            assert!(form::testing::run_jobs_until(&rt, cx, |cx| {
                cx.update(|_, cx| {
                    let e = view.read(cx);
                    e.result.is_some() || e.changed(cx).any()
                })
            }));
            cx.run_until_parked();
            cx.update(|_, cx| view.read(cx).result.clone())
        };
        for which in [ProfileImage::Banner, ProfileImage::Avatar] {
            let refused = pick(cx, which, &large).expect("an answer");
            let why = refused.expect_err("refused");
            assert!(why.contains("36 megapixels"), "{why}");
            assert!(has_label(cx, &why), "in words on the page");
            assert!(!has_label(cx, "Save"), "{which:?}: nothing to save");
            cx.update(|_, cx| view.update(cx, |e, _| e.result = None));
            assert_eq!(pick(cx, which, &small), None);
            assert!(has_label(cx, "Save"), "{which:?}");
            cx.update(|_, cx| view.update(cx, |e, cx| e.undo(cx)));
        }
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
        let [ada, elsewhere, bob] = crate::equal_ids_tests::keys();
        let mut drafts = Drafts::default();
        let typed = Draft::new(None, Some("Typed but not saved".into()));
        drafts.keep(ada, typed.clone());
        assert_eq!(drafts.get(ada), Some(&typed));
        assert_eq!(drafts.get(bob), None, "another account's draft isn't shown");
        assert_eq!(drafts.get(elsewhere), None, "nor another server's");
        drafts.forget(ada);
        assert_eq!(drafts.get(ada), None);
    }

    /// An editor over a server that takes a moment, for someone whose profile was `before`
    /// when last seen and is `now` by now.
    fn seen_before(
        cx: &mut TestAppContext,
        before: ProfileDto,
        now: ProfileDto,
    ) -> (
        Entity<ProfileEditor>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
        tempfile::TempDir,
    ) {
        cx.update(crate::keys::bind_keys);
        let held = std::sync::Arc::new(std::sync::Mutex::new(before.clone()));
        let at = held.clone();
        let (rt, client, dir) = form::testing::client_served(move |_| {
            let profile = serde_json::to_string(&*at.lock().unwrap()).unwrap();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                (200, profile)
            }
        });
        let me = client.user_id();
        let of_me = |profile: ProfileDto| ProfileDto {
            user: UserDto {
                id: me,
                ..profile.user
            },
            ..profile
        };
        *held.lock().unwrap() = of_me(before);
        rt.block_on(client.profile(me)).expect("seen");
        *held.lock().unwrap() = of_me(now);
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(move |window, cx| {
            ProfileEditor::new(handle, client, Theme::load(true), window, cx)
        });
        (view, cx, rt, dir)
    }

    fn typed(cx: &mut VisualTestContext, view: &Entity<ProfileEditor>) -> (String, String) {
        cx.update(|_, cx| {
            let e = view.read(cx);
            let text = |i: &Entity<TextInput>| i.read(cx).text().to_owned();
            (text(&e.name), text(&e.bio))
        })
    }

    #[gpui::test]
    fn the_newest_profile_replaces_what_wasnt_touched_and_only_that(cx: &mut TestAppContext) {
        let newer = ProfileDto {
            bio: "Newer".into(),
            user: UserDto {
                display_name: "Ada L.".into(),
                ..saved().user
            },
            ..saved()
        };
        let (view, cx, rt, _dir) = seen_before(cx, saved(), newer);
        assert_eq!(typed(cx, &view), ("Ada".into(), "Hi".into()), "at once");
        let name = cx.update(|_, cx| view.read(cx).name.clone());
        name.update(cx, |i, cx| i.set_text("Countess", cx));
        let came = form::testing::run_jobs_until(&rt, cx, |cx| typed(cx, &view).1 == "Newer");
        assert!(came, "the bio wasn't touched");
        assert_eq!(typed(cx, &view).0, "Countess", "what's typed stays");
        let edits = cx.update(|_, cx| view.read(cx).edits(cx));
        assert_eq!(edits.name.as_deref(), Some("Countess"));
        assert_eq!(edits.bio, None, "saving doesn't put the old one back");
    }

    #[gpui::test]
    fn a_draft_from_before_doesnt_bring_back_what_wasnt_typed(cx: &mut TestAppContext) {
        let (view, cx, _rt) = editor(cx, true);
        let bio = cx.update(|_, cx| view.read(cx).bio.clone());
        bio.update(cx, |i, cx| i.set_text("Mine", cx));
        cx.run_until_parked();
        // Settings opened again: by now you're called something else.
        let mut newer = cx.update(|_, cx| view.read(cx).profile.loaded().cloned().unwrap());
        newer.user.display_name = "Ada L.".into();
        cx.update(|_, cx| view.update(cx, |e, cx| e.loaded(Remote::Loaded(newer), cx)));
        assert_eq!(typed(cx, &view), ("Ada L.".into(), "Mine".into()));
    }

    #[gpui::test]
    fn a_profile_that_couldnt_be_refreshed_says_so_and_can_be_asked_for_again(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, rt, _dir) = seen_before(cx, saved(), saved());
        view.update(cx, |e, cx| {
            e.newest_answered(Remote::Failed("Nope.".into()), cx)
        });
        let old = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            labels.any(|l| l.starts_with("Your profile may have changed since. "))
        };
        assert!(old(cx));
        assert_eq!(typed(cx, &view).1, "Hi", "still there to edit");
        let again = a11y_tree::tree(cx).labelled("Try again").clone();
        assert!(again.accepts("Click"));
        view.update(cx, |e, cx| e.retry_if_failed(cx));
        assert!(form::testing::run_jobs_until(&rt, cx, |cx| !old(cx)));
    }
}
