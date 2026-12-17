//! The Profile tab of Settings (M1 slice 7b): how others see you, edited in place.
//! A preview card on top (banner, picture, name, bio) shows changes as they're saved.
//!
//! Save is offered only once the name or bio changed. An unsaved change outlives
//! Settings closing: it's kept for this run of the app ([`Drafts`]) and shown again
//! when Settings next opens, until it's saved or typed back.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, Global,
    IntoElement, ObjectFit, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled, StyledImage as _, Subscription, Task, Window, div,
    hsla, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, ProfileImage};
use yapp_domain::UserId;
use yapp_protocol::http::ProfileDto;

use crate::avatar::{self, ProfileImages, corner, hue};
use crate::errors;
use crate::form;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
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

/// The name and bio as typed, not saved.
#[derive(Debug, Clone, PartialEq)]
struct Draft {
    name: String,
    bio: String,
}

impl Draft {
    fn new(name: impl Into<String>, bio: impl Into<String>) -> Self {
        Draft {
            name: name.into(),
            bio: bio.into(),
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

const AVATAR: f32 = 64.0;
const BANNER_HEIGHT: f32 = 96.0;

pub struct ProfileEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    profile: Remote<ProfileDto>,
    name: Entity<TextInput>,
    bio: Entity<TextInput>,
    images: ProfileImages,
    /// A save or image change in flight (the buttons wait for it).
    busy: bool,
    /// Outcome of the last change: a confirmation or an error.
    result: Option<Result<String, String>>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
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
        let name = cx.new(|cx| TextInput::new("How others see your name", colors, cx));
        let bio = cx.new(|cx| TextInput::new("A few words about you", colors, cx).multiline(4));
        let mut subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, window, cx| {
                this.save(window, cx)
            }),
        ];
        for input in [&name, &bio] {
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| cx.emit(Dismiss)));
            subs.push(cx.subscribe(input, |this, _, _: &Changed, cx| this.edited(cx)));
        }
        // Tab out of the bio to the next control, as from every other field (#118).
        subs.push(form::tab_moves_on_from(&bio, window, cx));
        let mut editor = ProfileEditor {
            theme,
            rt,
            client,
            profile: Remote::Loading,
            name,
            bio,
            images: ProfileImages::default(),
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
            let _ = this.update(cx, |this, cx| {
                this.profile = profile;
                if let Remote::Loaded(p) = &this.profile {
                    let p = p.clone();
                    // What you typed last time Settings was open, if you didn't save it.
                    let me = p.user.id;
                    match cx.try_global::<Drafts>().and_then(|d| d.get(me)).cloned() {
                        Some(draft) => this.fill_with(draft.name, draft.bio, cx),
                        None => this.fill(&p, cx),
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Show `profile` in the fields.
    fn fill(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) {
        let (name, bio) = (profile.user.display_name.clone(), profile.bio.clone());
        self.fill_with(name, bio, cx);
    }

    fn fill_with(&mut self, name: String, bio: String, cx: &mut Context<Self>) {
        self.name.update(cx, |i, cx| i.set_text(name, cx));
        self.bio.update(cx, |i, cx| i.set_text(bio, cx));
    }

    /// What Save would save now; nothing until the profile has loaded.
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

    /// The name or bio was typed in, or filled: keep it as a draft while it differs
    /// from what's saved, and let Save follow.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(current) = &self.profile else {
            return;
        };
        let me = current.user.id;
        let unsaved = !self.edits(cx).is_empty();
        let draft = Draft::new(self.name.read(cx).text(), self.bio.read(cx).text());
        let drafts = cx.default_global::<Drafts>();
        if unsaved {
            drafts.keep(me, draft);
        } else {
            drafts.forget(me);
        }
        cx.notify();
    }

    /// Save the name and bio if they changed.
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Edits { name, bio } = self.edits(cx);
        if name.is_none() && bio.is_none() {
            return;
        }
        let client = self.client.clone();
        self.run("Saved", cx, async move {
            client.update_profile(name.as_deref(), bio.as_deref()).await
        });
    }

    /// Ask for an image, then make it your picture or banner.
    fn pick_image(&mut self, which: ProfileImage, cx: &mut Context<Self>) {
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
            let _ = this.update(cx, |this, cx| this.set_image(which, path, cx));
        })
        .detach();
    }

    fn set_image(&mut self, which: ProfileImage, path: PathBuf, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.run("Updated", cx, async move {
            client.set_profile_image(which, &path).await
        });
    }

    fn remove_image(&mut self, which: ProfileImage, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.run("Removed", cx, async move {
            client.remove_profile_image(which).await
        });
    }

    /// Run a profile change on the runtime; show its outcome and the new profile.
    fn run(
        &mut self,
        done: &'static str,
        cx: &mut Context<Self>,
        change: impl std::future::Future<Output = Result<ProfileDto, ClientError>> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.result = None;
        let job = self.rt.spawn(change);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(profile)) => {
                        this.profile = Remote::Loaded(profile);
                        // The fields keep what's typed: saved, it's no longer a draft,
                        // and a name or bio not yet saved survives a new picture.
                        this.edited(cx);
                        this.result = Some(Ok(done.into()));
                    }
                    Ok(Err(e)) => this.result = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.result = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Draw in `theme` from now on.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.name, &self.bio] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    /// The banner's local copy, fetching it if needed.
    fn banner(
        &mut self,
        id: Option<yapp_domain::ProfileImageId>,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let id = id?;
        self.images
            .get(id, &self.client, &self.rt, cx, |e| &mut e.images)
    }

    /// The card others see: banner, picture, name and bio.
    fn render_preview(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let banner = self.banner(profile.banner, cx);
        let picture = profile.user.avatar.and_then(|id| {
            self.images
                .picture(id, AVATAR, &self.client, &self.rt, cx, |e| &mut e.images)
        });
        let ring = 3.0;
        div()
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .overflow_hidden()
            .bg(c.sidebar)
            .child(
                div()
                    .h(px(BANNER_HEIGHT))
                    .w_full()
                    // Concentric with the card's corners (GPUI clips to a rectangle).
                    .rounded_t(px(t.radius.md - 1.0))
                    .bg(hsla(hue(profile.user.id), 0.45, 0.62, 1.0))
                    .when_some(banner, |d, path| {
                        d.child(
                            img(path)
                                .size_full()
                                .rounded_t(px(t.radius.md - 1.0))
                                .object_fit(ObjectFit::Cover),
                        )
                    }),
            )
            .child(
                div()
                    .px(Theme::space(4))
                    .pb(Theme::space(4))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .mt(px(-AVATAR / 2.0))
                                    .p(px(ring))
                                    .rounded(px(corner(AVATAR + 2.0 * ring)))
                                    .bg(c.sidebar)
                                    .child(avatar::avatar(&profile.user, picture, AVATAR)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(t.size.body))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(profile.user.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption))
                                            .text_color(c.muted)
                                            .child(format!("@{}", profile.user.username)),
                                    ),
                            ),
                    )
                    .when(!profile.bio.is_empty(), |d| {
                        d.child(div().whitespace_normal().child(profile.bio.clone()))
                    }),
            )
            .into_any_element()
    }

    fn image_controls(
        &self,
        which: ProfileImage,
        label: &'static str,
        has_one: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let (change_id, remove_id) = match which {
            ProfileImage::Avatar => ("change-avatar", "remove-avatar"),
            ProfileImage::Banner => ("change-banner", "remove-banner"),
        };
        let change: SharedString = if has_one {
            "Change…".into()
        } else {
            "Upload…".into()
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().font_weight(FontWeight::MEDIUM).child(label))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .when(has_one, |d| {
                        d.child(
                            form::link(remove_id, "Remove", c.muted, &t)
                                .focusable()
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.remove_image(which, cx)),
                                ),
                        )
                    })
                    .child(
                        button::secondary_button(change_id, change, &t)
                            .focusable()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick_image(which, cx)),
                            ),
                    ),
            )
    }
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
        let preview = self.render_preview(&profile, cx);
        let result = self.result.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        let button: SharedString = if self.busy {
            "Saving…".into()
        } else {
            "Save".into()
        };
        let unsaved = !self.edits(cx).is_empty();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(preview)
            .child(self.image_controls(
                ProfileImage::Avatar,
                "Picture",
                profile.user.avatar.is_some(),
                cx,
            ))
            .child(self.image_controls(
                ProfileImage::Banner,
                "Banner",
                profile.banner.is_some(),
                cx,
            ))
            .child(form::field("Display name", &self.name, &t, window, cx))
            .child(form::field("Bio", &self.bio, &t, window, cx))
            .children(result)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        button::primary_button("save-profile", button, unsaved && !self.busy, &t)
                            .focusable()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .when(unsaved && !self.busy, |d| {
                        d.child(
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child("Not saved yet"),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
