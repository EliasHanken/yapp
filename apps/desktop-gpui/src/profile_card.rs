//! Your profile card (#145): how others see you, opened from your name or picture in
//! the profile bar. It shows your banner, a large picture with your status, your name,
//! @username, status and bio, and Edit profile, which opens Settings on its Profile tab.
//!
//! The bio and banner aren't kept with your account in client-core, so the card fetches
//! your profile each time it opens and shows what it had (or that it's loading) meanwhile.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    MouseDownEvent, ObjectFit, ParentElement as _, Pixels, Point, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, hsla, img,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{Presence, Status};
use yapp_protocol::http::{ProfileDto, UserDto};

use crate::avatar::{corner, hue};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell};
use crate::status;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::section_label::section_label;

/// The card's width: room for a long name beside nothing, and a bio of a few lines.
pub(crate) const CARD_WIDTH: f32 = 300.0;
const AVATAR: f32 = 64.0;
const BANNER_HEIGHT: f32 = 72.0;
/// The panel-coloured frame that lifts the picture off the banner.
const AVATAR_FRAME: f32 = 3.0;

/// What the card says under "About".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum About {
    /// Your bio.
    Text(String),
    /// You haven't written one.
    Empty,
    /// Your profile is being fetched.
    Loading,
    /// Fetching it failed, and why.
    Failed(String),
}

/// What the card says about you, from your profile as last fetched.
pub(crate) fn about(profile: &Remote<ProfileDto>) -> About {
    match profile {
        Remote::Loading => About::Loading,
        Remote::Failed(e) => About::Failed(e.clone()),
        Remote::Loaded(p) if p.bio.trim().is_empty() => About::Empty,
        Remote::Loaded(p) => About::Text(p.bio.trim().to_owned()),
    }
}

/// Your status in words: Invisible if you chose it (others see you offline), else what
/// others see, which says Idle when you've gone quiet while Online.
pub(crate) fn status_words(mine: Presence, shown: Status) -> &'static str {
    match mine {
        Presence::Invisible => status::choice_label(Presence::Invisible),
        _ => status::label(shown),
    }
}

/// What the card shows; the caller fetches the pictures.
pub(crate) struct CardContent<'a> {
    pub user: &'a UserDto,
    /// Your picture, [`AVATAR`] across.
    pub picture: AnyElement,
    /// The banner image's local copy, once fetched; else the banner is your colour.
    pub banner: Option<PathBuf>,
    pub shown: Status,
    pub status_words: &'static str,
    pub about: About,
}

/// The card, with `edit` (the Edit profile button, its handler added by the caller) at
/// the bottom. It takes the keys through `focus`, so Escape reaches the shell.
pub(crate) fn card(
    content: CardContent<'_>,
    edit: impl IntoElement,
    focus: &FocusHandle,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let CardContent {
        user,
        picture,
        banner,
        shown,
        status_words,
        about,
    } = content;
    let about = match about {
        About::Text(bio) => div().whitespace_normal().child(bio),
        About::Empty => div()
            .text_color(c.muted)
            .child("No bio yet. Add a few words in Edit profile."),
        About::Loading => div().text_color(c.muted).child("Loading…"),
        About::Failed(e) => div()
            .whitespace_normal()
            .text_color(c.danger)
            .child(format!("Couldn't load your bio: {e}")),
    };
    let picture = status::with_status(picture, AVATAR, shown, c.panel, t);
    div()
        .id("profile-card")
        .role(Role::Dialog)
        .aria_label("Your profile")
        .track_focus(focus)
        .w(px(CARD_WIDTH))
        .flex()
        .flex_col()
        .bg(c.panel)
        .border_1()
        .border_color(c.line)
        .rounded(px(t.radius.md))
        .shadow_md()
        .overflow_hidden()
        .child(
            div()
                .h(px(BANNER_HEIGHT))
                .w_full()
                // Concentric with the card's corners (GPUI clips to a rectangle).
                .rounded_t(px(t.radius.md - 1.0))
                .bg(hsla(hue(user.id), 0.45, 0.62, 1.0))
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
                .px(Theme::space(3))
                .pb(Theme::space(3))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(
                    div().flex().child(
                        div()
                            .mt(px(-AVATAR / 2.0))
                            .p(px(AVATAR_FRAME))
                            .rounded(px(corner(AVATAR + 2.0 * AVATAR_FRAME)))
                            .bg(c.panel)
                            .child(picture),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(t.size.title))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(user.display_name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(t.size.small))
                                .text_color(c.muted)
                                .child(format!("@{}", user.username)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .text_size(px(t.size.small))
                        .child(status::badge(shown, 10.0, c.panel, t))
                        .child(status_words),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(1))
                        .text_size(px(t.size.small))
                        .child(section_label("About", t))
                        .child(about),
                )
                .child(div().flex().pt(Theme::space(1)).child(edit)),
        )
}

impl Shell {
    /// Open or close your profile card (its button was pressed at `pressed_at`, `None`
    /// from the keyboard). Opening it closes the status menu and fetches your profile.
    pub(crate) fn toggle_profile_card(
        &mut self,
        pressed_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status_menu.close();
        self.profile_card.clicked(pressed_at);
        if self.profile_card.is_open() {
            window.focus(&self.profile_card_focus, cx);
            self.load_my_profile(cx);
        }
        cx.notify();
    }

    /// Close your profile card and give the keys back to the composer.
    pub(crate) fn close_profile_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_card.close();
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Fetch your profile for the card. What was there stays until the answer comes, so
    /// a bio already shown doesn't flicker to "Loading…".
    fn load_my_profile(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.my_profile, Remote::Loaded(_)) {
            self.my_profile = Remote::Loading;
        }
        let client = self.client.clone();
        let me = client.user_id();
        let job = self.rt.spawn(async move { client.profile(me).await });
        // Detached: the answer only fills the card, and a late one is harmless.
        cx.spawn(async move |this, cx| {
            let profile = Remote::from_result(job.await);
            let _ = this.update(cx, |s, cx| {
                s.my_profile = profile;
                cx.notify();
            });
        })
        .detach();
    }

    /// Your profile card, for the profile bar to float above itself.
    pub(crate) fn render_profile_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let me = self.client.user();
        let picture = self.render_avatar(&me, AVATAR, cx);
        let banner = match &self.my_profile {
            Remote::Loaded(p) => p.banner.and_then(|id| {
                self.profile_images
                    .get(id, &self.client, &self.rt, cx, |s| &mut s.profile_images)
            }),
            _ => None,
        };
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.client.my_status()
        };
        let content = CardContent {
            user: &me,
            picture,
            banner,
            shown,
            status_words: status_words(self.client.my_presence(), shown),
            about: about(&self.my_profile),
        };
        let edit = button::secondary_button("edit-profile", "Edit profile", &t).on_click(
            cx.listener(|this, _, window, cx| {
                this.profile_card.close();
                // Settings opens on its Profile tab; if it's open already, it stays.
                if !this.modal_is(ModalKind::Settings) {
                    this.toggle_settings(window, cx);
                }
                cx.notify();
            }),
        );
        card(content, edit, &self.profile_card_focus, &t)
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                this.profile_card.pressed_outside(press.position);
                // Give the keys back to the composer, unless the press put them
                // somewhere else.
                cx.defer_in(window, |this, window, cx| {
                    if this.profile_card_focus.is_focused(window) {
                        this.focus_composer(window, cx);
                    }
                });
                cx.notify();
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Render, TestAppContext};
    use yapp_domain::UserId;

    use super::*;

    fn profile(bio: &str) -> ProfileDto {
        ProfileDto {
            user: user(),
            bio: bio.to_owned(),
            banner: None,
        }
    }

    fn user() -> UserDto {
        UserDto {
            id: UserId::new(),
            username: "ada".into(),
            display_name: "Ada Lovelace".into(),
            avatar: None,
        }
    }

    #[test]
    fn the_card_shows_your_bio_or_why_there_is_none() {
        assert_eq!(
            about(&Remote::Loaded(profile(" Hi! "))),
            About::Text("Hi!".into())
        );
        assert_eq!(about(&Remote::Loaded(profile("  \n"))), About::Empty);
        assert_eq!(about(&Remote::Loading), About::Loading);
        assert_eq!(
            about(&Remote::Failed("the server didn't answer".into())),
            About::Failed("the server didn't answer".into())
        );
    }

    #[test]
    fn invisible_says_so_and_online_says_idle_when_you_went_quiet() {
        assert_eq!(
            status_words(Presence::Invisible, Status::Offline),
            "Invisible"
        );
        assert_eq!(status_words(Presence::Online, Status::Idle), "Idle");
        assert_eq!(
            status_words(Presence::DoNotDisturb, Status::DoNotDisturb),
            "Do not disturb"
        );
    }

    struct Card {
        focus: FocusHandle,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let me = user();
            let content = CardContent {
                user: &me,
                picture: div().size(px(AVATAR)).into_any_element(),
                banner: None,
                shown: Status::Online,
                status_words: "Online",
                about: About::Empty,
            };
            let edit =
                button::secondary_button("edit-profile", "Edit profile", &t).on_click(|_, _, _| {});
            div()
                .size_full()
                .child(card(content, edit, &self.focus, &t))
        }
    }

    #[gpui::test]
    fn the_card_is_a_named_dialog_with_an_edit_profile_button(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| Card {
            focus: cx.focus_handle(),
        });
        cx.run_until_parked();
        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(tree.one("Dialog").label.as_deref(), Some("Your profile"));
        assert!(tree.labelled("Edit profile").accepts("Click"));
    }
}
