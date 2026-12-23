//! A person's profile card (#145), "A · Scene" (docs/plans/2026-12-19-identity-and-settings.md):
//! their banner fills the top, with their picture in it wearing a presence ring and
//! their name on a frosted plate beside it; then what they're doing now (in voice), their
//! bio, the workspaces you share, where you stand as friends (a quiet line with its one
//! action: "Friends", "Asked to be your friend · Accept", "Friend request sent ·
//! Cancel"), and Edit profile on your own card or Message, Join voice, Add friend, Call
//! and More on someone else's. It floats beside what opened it: your profile bar, a
//! person in the Details panel, or a mention in a message.
//!
//! [`card`] draws it from a [`CardContent`] and reports its buttons through a callback,
//! so it can be drawn and tested without the shell; `opening` is the shell's side
//! (opening, fetching, closing, focus).

mod model;
mod opening;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, RenderImage, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::friends::FriendState;
use yapp_domain::Status;
use yapp_protocol::http::UserDto;

pub(crate) use model::{CardAction, CardExtras, Opener, here_since_chip, local_time_chip};
pub(crate) use opening::{ProfileCards, menu_point};

use crate::avatar::{self, Paint};
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::friends::FriendAction;
use crate::icons::{Icon, icon};
use crate::person_roles::PersonRoles;
use crate::role_look::{self, RoleLook};
use crate::status;
use crate::status_sentence;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, ink_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::tooltip::Tooltip;

/// How wide a card is.
pub const WIDTH: f32 = 340.0;
/// The picture's size on the card.
pub const PICTURE: f32 = 64.0;
const BANNER_HEIGHT: f32 = 150.0;
/// Roles shown on a card before the rest is counted.
const MAX_ROLES: usize = 6;
/// How tall the switches for someone's roles may get on their card before they scroll.
const SETTING_ROLES_HEIGHT: f32 = 280.0;
/// How far the picture and plate sit in from the banner's edges.
const INSET: f32 = 16.0;

/// Something on the card fetched after it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched<T> {
    Loading,
    Ready(T),
    /// Why it couldn't be had.
    Failed(String),
}

/// Everything a card shows.
pub struct CardContent {
    pub user: UserDto,
    pub status: Status,
    /// Their picture made at [`PICTURE`], once it's here.
    pub picture: Option<Arc<RenderImage>>,
    /// Their banner's local copy, once it's here.
    pub banner: Option<PathBuf>,
    /// Their bio ("" when they wrote none).
    pub bio: Fetched<String>,
    /// The workspaces you're both in, by name; none on your own card.
    pub in_common: Option<Fetched<Vec<String>>>,
    /// Whether the workspaces-in-common chip is open, listing them.
    pub in_common_open: bool,
    /// What they're doing now ([`model::now_line`]), under the banner.
    pub now: Option<String>,
    pub actions: Vec<CardAction>,
    /// What the Call button says ([`model::call_label`]).
    pub call_label: String,
    /// Their sentence, colour, local time and here since, on a server with them.
    pub extras: CardExtras,
    /// Where you stand as friends; `None` where friends aren't offered (your own card,
    /// an app's bot, someone you blocked, a server without them).
    pub friend: Option<FriendState>,
    /// One of YAPP's own bots.
    pub official: bool,
    /// Their roles in the open workspace, beyond what every member has.
    pub roles: Vec<RoleLook>,
    /// Which of `roles` is being explained.
    pub explained: Option<usize>,
    /// Whether you may give them roles or take them, and the switches once you're at it.
    pub sets_roles: bool,
    pub setting_roles: Option<Entity<PersonRoles>>,
}

type OnAction = Rc<dyn Fn(CardAction, &ClickEvent, &mut Window, &mut App)>;

/// The card, its buttons reporting to `on`. It tracks `focus`, and Tab and Shift+Tab
/// go round its buttons without leaving it.
pub fn card(content: CardContent, focus: &FocusHandle, on: OnAction, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let name = shown_name(&content.user);
    let (ahead, back) = (focus.clone(), focus.clone());
    div()
        .id("profile-card")
        .key_context(form::KEY_CONTEXT)
        .track_focus(focus)
        .on_action(move |_: &FocusNextField, window, cx| {
            form::step_focus_within(&ahead, true, window, cx)
        })
        .on_action(move |_: &FocusPrevField, window, cx| {
            form::step_focus_within(&back, false, window, cx)
        })
        .role(Role::Dialog)
        .aria_label(SharedString::from(format!("Profile of {name}")))
        .w(px(WIDTH))
        .rounded(px(t.radius.xl))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .text_color(c.text)
        .text_size(px(t.size.body))
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(scene(&content, t))
        .child(
            div()
                .flex_none()
                .p(Theme::space(4))
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(content.now.clone().map(|now| now_line(now, t)))
                .children(roles(&content, on.clone(), t))
                .children(bio(&content.bio, t))
                .children(chips(&content, on.clone(), t))
                .children(friend_line(&content, on.clone(), t))
                .child(buttons(&content, on, t)),
        )
}

/// Their roles, each a button that says what it lets them do; then Roles… for whoever may
/// give or take them, with the switches under it.
fn roles(content: &CardContent, on: OnAction, t: &Theme) -> Option<Div> {
    let looks = &content.roles;
    if looks.is_empty() && !content.sets_roles {
        return None;
    }
    let c = t.colors;
    let shown = looks.iter().take(MAX_ROLES).enumerate();
    let role = shown.map(|(i, look)| {
        let (on, open) = (on.clone(), content.explained == Some(i));
        role_look::tag(look, t)
            .id(("card-role", i))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("What {} means", look.name)))
            .aria_expanded(open)
            .map(reachable)
            .cursor_pointer()
            .when(open, |d| d.bg(c.hover).text_color(c.text))
            .hover(|s| s.bg(c.hover).text_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .debug_selector(move || format!("{:?}", CardAction::ExplainRole(i)))
            .on_click(move |click, window, cx| on(CardAction::ExplainRole(i), click, window, cx))
    });
    let name = shown_name(&content.user);
    let set = content.sets_roles.then(|| {
        let on = on.clone();
        ghost_button("card-set-roles", "Roles…", t)
            .aria_label(SharedString::from(format!("Set roles for {name}")))
            .aria_expanded(content.setting_roles.is_some())
            .debug_selector(|| format!("{:?}", CardAction::SetRoles))
            .on_click(move |click, window, cx| on(CardAction::SetRoles, click, window, cx))
    });
    let line = div()
        .id("card-roles")
        .role(Role::Group)
        .aria_label(match looks.is_empty() {
            true => "No roles".into(),
            false => role_look::said(looks),
        })
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .children(role)
        .children(role_look::more(looks, MAX_ROLES, t))
        .children(set);
    let explained = content.explained.and_then(|i| looks.get(i)).map(|look| {
        div()
            .id("card-role-says")
            .role(Role::Status)
            .aria_label(look.says.clone())
            .text_size(px(t.size.small))
            .text_color(c.soft)
            .child(look.says.clone())
    });
    let setting = content.setting_roles.clone().map(|switches| {
        div()
            .id("card-setting-roles")
            .max_h(px(SETTING_ROLES_HEIGHT))
            .overflow_y_scroll()
            .child(switches)
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(line)
            .children(explained)
            .children(setting),
    )
}

/// The name a card goes by: the display name, or the username if there's none.
fn shown_name(user: &UserDto) -> String {
    match user.display_name.is_empty() {
        true => user.username.clone(),
        false => user.display_name.clone(),
    }
}

/// The banner, with their picture and the plate bearing their name in it.
fn scene(content: &CardContent, t: &Theme) -> Div {
    let top = px(t.radius.xl - 1.0);
    let paint = Paint::of(content.user.id, content.extras.colour);
    div()
        .relative()
        .flex_none()
        .h(px(BANNER_HEIGHT))
        .w_full()
        .rounded_t(top)
        .overflow_hidden()
        .child(backdrop(paint, content.banner.clone(), BANNER_HEIGHT, t))
        .child(
            div()
                .absolute()
                .left(px(INSET))
                .right(px(INSET))
                .bottom(px(INSET))
                .flex()
                .items_end()
                .gap(Theme::space(3))
                .child(picture(content, t))
                .child(plate(content, t)),
        )
}

/// What fills a banner `height` tall at the top of a card: their band, under a `picture` too,
/// which may be see-through. Each has the card's corners: GPUI clips to a plain rectangle.
pub fn backdrop(paint: Paint, picture: Option<PathBuf>, height: f32, t: &Theme) -> Div {
    let top = px(t.radius.xl - 1.0);
    let fill = || div().absolute().top_0().left_0().size_full();
    fill()
        .child(
            band(paint, height)
                .rounded_t(top)
                .debug_selector(|| "card-band".into()),
        )
        .children(picture.map(|path| {
            let picture = img(path).size_full().rounded_t(top);
            fill().child(picture.object_fit(ObjectFit::Cover))
        }))
}

/// A band of someone's colour (`paint`) for a banner `height` tall, with a quiet drawn
/// scene (a sun over two hills) so a card without a banner image never looks empty.
pub fn band(paint: Paint, height: f32) -> Div {
    let disc = |size: f32, color| div().absolute().size(px(size)).rounded_full().bg(color);
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(paint.shade(0.45, 0.62, 1.0))
        .overflow_hidden()
        .child(
            disc(height * 0.3, paint.shade(0.7, 0.86, 0.9))
                .top(px(height * 0.14))
                .right(px(height * 0.36)),
        )
        .child(
            disc(height * 1.9, paint.shade(0.42, 0.52, 1.0))
                .top(px(height * 0.5))
                .left(px(-height * 0.5)),
        )
        .child(
            disc(height * 2.2, paint.shade(0.42, 0.44, 1.0))
                .top(px(height * 0.66))
                .right(px(-height * 0.7)),
        )
}

/// Their picture in its presence ring, named with their status for a screen reader.
fn picture(content: &CardContent, t: &Theme) -> Stateful<Div> {
    let face = avatar::avatar_in(
        &content.user,
        content.picture.clone(),
        PICTURE,
        content.extras.colour,
    );
    let name = avatar::presence_name(&shown_name(&content.user), content.status);
    let ring = avatar::presence_ring(content.status, t);
    div()
        .id("card-picture")
        .role(Role::Image)
        .aria_label(SharedString::from(name))
        .flex_none()
        .child(avatar::ringed(face, PICTURE, ring, Some(t.colors.panel)))
}

/// The frosted plate on the banner: their name (with a Bot tag for an app's bot), then
/// @username and their status sentence, or else their status as a word, in its colour.
fn plate(content: &CardContent, t: &Theme) -> Div {
    let c = t.colors;
    let shown = status_sentence::shown(content.extras.sentence.as_deref(), content.status);
    div()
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
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(t.size.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(shown_name(&content.user)),
                )
                .when(content.user.bot, |row| {
                    row.child(crate::ui::pill::bot_tag(content.official, t))
                }),
        )
        .child(status_line(
            "card-status-line",
            &content.user.username,
            shown,
            content.status,
            t,
        ))
}

/// Under a name on a card: "@username · <sentence or status word>", the second part in
/// `status`'s colour. A long sentence gives way before the username does; when it takes
/// the word's place, hovering it says the word, so the status never rests on colour.
pub fn status_line(
    id: &'static str,
    username: &str,
    shown: String,
    status: Status,
    t: &Theme,
) -> Stateful<Div> {
    let handle = format!("@{username}");
    let word = status::label(status);
    let color = status::color(status, t);
    let sentence = shown != word;
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(SharedString::from(format!("{handle} · {shown}")))
        .when(sentence, |d| {
            d.tooltip(Tooltip::builder(format!("{word} · {shown}"), *t))
        })
        .flex()
        .items_center()
        .gap(px(4.0))
        .min_w_0()
        .text_size(px(t.size.small))
        .text_color(t.colors.muted)
        .map(|line| match sentence {
            // A sentence gives way first; the username keeps a fair share.
            true => line
                .child(div().flex_none().max_w(px(140.0)).truncate().child(handle))
                .child(div().flex_none().child("·"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color)
                        .child(shown),
                ),
            // The short word always shows whole.
            false => line
                .child(div().min_w_0().truncate().child(handle))
                .child(div().flex_none().child("·"))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color)
                        .child(shown),
                ),
        })
}

/// What they're doing now ("In voice · lounge"), on a soft green.
fn now_line(now: String, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .debug_selector(|| "now-line".to_owned())
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .px(Theme::space(3))
        .py(Theme::space(2))
        .rounded(px(t.radius.lg))
        .bg(c.success.opacity(0.12))
        .child(icon(Icon::Voice, t.layout.icon, c.success))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(now),
        )
}

/// The bio, if they wrote one; "Loading…" until it's here; why it isn't, if it failed.
fn bio(bio: &Fetched<String>, t: &Theme) -> Option<Div> {
    let c = t.colors;
    let line = |text: String, color| {
        div()
            .text_size(px(t.size.small))
            .text_color(color)
            .child(text)
    };
    match bio {
        Fetched::Ready(text) if text.is_empty() => None,
        Fetched::Ready(text) => Some(
            div()
                .whitespace_normal()
                .text_color(c.soft)
                .child(text.clone()),
        ),
        Fetched::Loading => Some(line("Loading…".to_owned(), c.muted)),
        Fetched::Failed(why) => Some(line(format!("Couldn't load the profile: {why}"), c.danger)),
    }
}

/// The chips under the bio: their local time and here since (from a server with them),
/// then the workspaces you share, which opens to name them.
fn chips(content: &CardContent, on: OnAction, t: &Theme) -> Option<Div> {
    let extras = &content.extras;
    let about = [
        ("card-local-time", extras.local_time.clone()),
        ("card-here-since", extras.here_since.clone()),
    ]
    .into_iter()
    .filter_map(|(id, text)| text.map(|text| fact_chip(id, text, t).into_any_element()));
    let (common, opened) = match in_common(content, on, t) {
        Some((chip, opened)) => (Some(chip), opened),
        None => (None, None),
    };
    let row: Vec<_> = about.chain(common).collect();
    if row.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(row))
            .children(opened),
    )
}

/// A chip's look.
fn chip_base(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(c.hover)
        .text_size(px(t.size.small))
        .text_color(c.soft)
}

/// A chip that says something about them ("Here since Dec 2026"), read as it says.
pub fn fact_chip(id: &'static str, text: String, t: &Theme) -> Stateful<Div> {
    chip_base(t)
        // A long name ("14:32 where …") shortens with an ellipsis rather than running
        // off the card; its name keeps the whole text.
        .flex_shrink(1.0)
        .min_w_0()
        .max_w_full()
        .truncate()
        .id(id)
        .role(Role::Label)
        .aria_label(SharedString::from(text.clone()))
        .child(text)
}

/// The workspaces-in-common chip, and the names it opens to: once they're known, a
/// button that opens to name them all (its tooltip names the first few); its name says
/// them all for a screen reader.
fn in_common(
    content: &CardContent,
    on: OnAction,
    t: &Theme,
) -> Option<(gpui::AnyElement, Option<Div>)> {
    let c = t.colors;
    let shared = content.in_common.as_ref()?;
    let label = model::in_common_chip(shared);
    let chip = chip_base(t).child(label.clone());
    let names = match shared {
        Fetched::Ready(names) if !names.is_empty() => Some(names),
        _ => None,
    };
    let chip = match names {
        Some(names) => chip
            .id("card-in-common")
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{label}: {}",
                model::every_name(names)
            )))
            .map(reachable)
            .cursor_pointer()
            .hover(|s| s.bg(c.selected).text_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .tooltip(Tooltip::builder(model::in_common_line(names), *t))
            .debug_selector(|| format!("{:?}", CardAction::ShowInCommon))
            .on_click(move |click, window, cx| on(CardAction::ShowInCommon, click, window, cx))
            .into_any_element(),
        None => chip.into_any_element(),
    };
    let opened = names.filter(|_| content.in_common_open).map(|names| {
        div()
            .debug_selector(|| "in-common-names".to_owned())
            .whitespace_normal()
            .text_size(px(t.size.small))
            .text_color(c.soft)
            .child(model::every_name(names))
    });
    Some((chip, opened))
}

/// Where you stand as friends, quietly, with the one thing to do about it: "Friends"
/// (ending it is in More), "Asked to be your friend" with Accept (Decline is in More),
/// "Friend request sent" with Cancel. Nothing while neither has asked: Add friend is
/// a button beside Message.
fn friend_line(content: &CardContent, on: OnAction, t: &Theme) -> Option<Stateful<Div>> {
    let c = t.colors;
    let state = content.friend?;
    let name = shown_name(&content.user);
    let (glyph, words, spoken) = match state {
        FriendState::None => return None,
        FriendState::Friends => (
            Icon::Members,
            "Friends".to_owned(),
            format!("You and {name} are friends"),
        ),
        FriendState::AsksYou => (
            Icon::AddFriend,
            "Asked to be your friend".to_owned(),
            format!("{name} asked to be your friend"),
        ),
        FriendState::Asked(_) => (
            Icon::Pending,
            "Friend request sent".to_owned(),
            format!("You asked {name} to be friends"),
        ),
    };
    let button = FriendAction::on_card(state).map(|action| {
        let id = SharedString::from(format!("card-friend-{action:?}").to_lowercase());
        let button = match action {
            FriendAction::Accept => secondary_button(id, "Accept", t),
            _ => ghost_button(id, "Cancel request", t),
        };
        let card_action = CardAction::Friend(action);
        button
            .aria_label(SharedString::from(action.spoken(&name)))
            .debug_selector(move || format!("{card_action:?}"))
            .on_click(move |click, window, cx| on(card_action, click, window, cx))
    });
    Some(
        div()
            .id("card-friend-line")
            .role(Role::Group)
            .aria_label(SharedString::from(spoken))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .min_h(px(28.0))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(icon(glyph, 14.0, c.muted))
            .child(div().flex_1().min_w_0().truncate().child(words))
            .children(button),
    )
}

/// Edit profile across your own card; on someone else's, Message across it, then Join
/// voice (while they're in a room), Add friend (while neither has asked), Call and More.
fn buttons(content: &CardContent, on: OnAction, t: &Theme) -> Div {
    let name = shown_name(&content.user);
    let framed = |b: Stateful<Div>| b.border_1().border_color(t.colors.line);
    let row = div().flex().items_center().gap(Theme::space(2));
    content.actions.iter().fold(row, |row, action| {
        let on = on.clone();
        let action = *action;
        let fire = move |click: &ClickEvent, window: &mut Window, cx: &mut App| {
            on(action, click, window, cx)
        };
        let button = match action {
            CardAction::EditProfile => {
                secondary_button("card-edit-profile", "Edit profile", t).flex_1()
            }
            CardAction::Message => ink_button("card-message", "Message", t)
                .aria_label(SharedString::from(format!("Message {name}")))
                .flex_1(),
            CardAction::JoinVoice => secondary_button("card-join-voice", "Join voice", t),
            CardAction::Call => framed(
                IconButton::new("card-call", Icon::Call, content.call_label.clone()).build(t),
            ),
            CardAction::More => framed(
                IconButton::new("card-more", Icon::More, format!("More for {name}")).build(t),
            ),
            CardAction::Friend(FriendAction::Add) => framed(
                IconButton::new(
                    "card-add-friend",
                    Icon::AddFriend,
                    FriendAction::Add.spoken(&name),
                )
                .build(t),
            ),
            // The chip's, the friend line's and the roles' own, not buttons in this row.
            CardAction::ShowInCommon
            | CardAction::Friend(_)
            | CardAction::ExplainRole(_)
            | CardAction::SetRoles => return row,
        };
        row.child(
            button
                .debug_selector(move || format!("{action:?}"))
                .on_click(fire),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, IntoElement, Render, TestAppContext};
    use yapp_domain::UserId;

    use super::*;
    use crate::a11y_tree;

    fn alice() -> UserDto {
        UserDto {
            id: UserId::new(),
            username: "alice".into(),
            display_name: "Alice".into(),
            avatar: None,
            bot: false,
        }
    }

    /// What a test card shows.
    #[derive(Clone)]
    struct Shown {
        actions: Vec<CardAction>,
        bio: Fetched<String>,
        in_common: Option<Fetched<Vec<String>>>,
        in_common_open: bool,
        now: Option<String>,
        extras: CardExtras,
        friend: Option<FriendState>,
        roles: Vec<RoleLook>,
        explained: Option<usize>,
        sets_roles: bool,
        banner: Option<PathBuf>,
        dark: bool,
    }

    impl Default for Shown {
        fn default() -> Self {
            Shown {
                actions: vec![CardAction::Message, CardAction::Call, CardAction::More],
                bio: Fetched::Ready("Builds things.".into()),
                in_common: Some(Fetched::Ready(vec!["Dev".into(), "Games".into()])),
                in_common_open: false,
                now: None,
                extras: CardExtras::default(),
                friend: None,
                roles: Vec::new(),
                explained: None,
                sets_roles: false,
                banner: None,
                dark: false,
            }
        }
    }

    struct Card {
        shown: Shown,
        user: UserDto,
        heard: Rc<RefCell<Vec<CardAction>>>,
        focus: FocusHandle,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(self.shown.dark);
            let heard = self.heard.clone();
            let shown = self.shown.clone();
            let content = CardContent {
                user: self.user.clone(),
                status: Status::Idle,
                picture: None,
                banner: shown.banner,
                bio: shown.bio,
                in_common: shown.in_common,
                in_common_open: shown.in_common_open,
                now: shown.now,
                actions: shown.actions,
                call_label: "Call Alice".into(),
                extras: shown.extras,
                friend: shown.friend,
                official: false,
                roles: shown.roles,
                explained: shown.explained,
                sets_roles: shown.sets_roles,
                setting_roles: None,
            };
            div().size_full().child(card(
                content,
                &self.focus,
                Rc::new(move |a, _, _, _| heard.borrow_mut().push(a)),
                &t,
            ))
        }
    }

    type Heard = Rc<RefCell<Vec<CardAction>>>;

    fn draw(cx: &mut TestAppContext, shown: Shown) -> (&mut gpui::VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Card {
            shown,
            user: alice(),
            heard: log,
            focus: cx.focus_handle(),
        });
        cx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (cx, heard)
    }

    fn button_names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        tree.with_role("Button")
            .iter()
            .map(|b| b.label.clone().unwrap_or_default())
            .collect()
    }

    #[gpui::test]
    fn someone_elses_card_is_a_dialog_named_for_them_with_its_buttons(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let tree = a11y_tree::tree(cx);
        assert_eq!(
            tree.one("Dialog").label.as_deref(),
            Some("Profile of Alice")
        );
        for b in tree.with_role("Button") {
            assert!(b.accepts("Click"), "{b:?}");
        }
        assert_eq!(
            button_names(cx),
            [
                "2 workspaces in common: Dev and Games",
                "Message Alice",
                "Call Alice",
                "More for Alice"
            ]
        );
    }

    #[gpui::test]
    fn your_own_card_offers_edit_profile(cx: &mut TestAppContext) {
        let shown = Shown {
            actions: vec![CardAction::EditProfile],
            bio: Fetched::Ready(String::new()),
            in_common: None,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        assert_eq!(button_names(cx), ["Edit profile"]);
    }

    #[gpui::test]
    fn the_picture_wears_their_status_and_says_it(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("Alice, Idle").role, "Image");
    }

    #[gpui::test]
    fn the_now_line_and_join_voice_show_while_they_are_in_voice(cx: &mut TestAppContext) {
        let shown = Shown {
            actions: vec![
                CardAction::Message,
                CardAction::JoinVoice,
                CardAction::Call,
                CardAction::More,
            ],
            now: Some("In voice · lounge".into()),
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        assert!(cx.debug_bounds("now-line").is_some());
        assert!(button_names(cx).contains(&"Join voice".to_owned()));
    }

    #[gpui::test]
    fn there_is_no_now_line_out_of_voice(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("now-line").is_none());
    }

    #[gpui::test]
    fn a_see_through_banner_has_the_drawn_one_behind_it(cx: &mut TestAppContext) {
        let shown = Shown {
            banner: Some("/no/such/picture.png".into()),
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        assert!(cx.debug_bounds("card-band").is_some());
    }

    fn labels(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        tree.nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    #[gpui::test]
    fn the_plate_says_their_status_word_without_a_sentence(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("@alice · Idle").role, "Label");
    }

    #[gpui::test]
    fn the_plate_says_their_sentence_in_place_of_the_word(cx: &mut TestAppContext) {
        let shown = Shown {
            extras: CardExtras {
                sentence: Some("Focusing until 17:00".into()),
                ..CardExtras::default()
            },
            dark: true,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        let tree = a11y_tree::tree(cx);
        tree.labelled("@alice · Focusing until 17:00");
        assert_eq!(
            tree.labelled("Alice, Idle").role,
            "Image",
            "the word is still said with the picture"
        );
    }

    #[gpui::test]
    fn local_time_and_here_since_show_as_chips(cx: &mut TestAppContext) {
        let shown = Shown {
            extras: CardExtras {
                local_time: Some("14:32 where Alice is".into()),
                here_since: Some("Here since Dec 2026".into()),
                ..CardExtras::default()
            },
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        let tree = a11y_tree::tree(cx);
        tree.labelled("14:32 where Alice is");
        tree.labelled("Here since Dec 2026");
    }

    #[gpui::test]
    fn without_extras_the_card_shows_no_chips_of_them(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let labels = labels(cx);
        assert!(
            !labels
                .iter()
                .any(|l| l.contains(" where ") || l.starts_with("Here since")),
            "{labels:?}"
        );
    }

    #[gpui::test]
    fn pressing_the_in_common_chip_asks_to_name_the_workspaces(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("in-common-names").is_none(), "closed");
        let chip = cx.debug_bounds("ShowInCommon").expect("drawn");
        cx.simulate_click(chip.center(), gpui::Modifiers::none());
        assert_eq!(heard.borrow().last(), Some(&CardAction::ShowInCommon));
    }

    #[gpui::test]
    fn the_open_chip_names_every_workspace(cx: &mut TestAppContext) {
        let open = Shown {
            in_common_open: true,
            dark: true,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, open);
        assert!(cx.debug_bounds("in-common-names").is_some());
    }

    #[gpui::test]
    fn pressing_a_button_reports_what_it_does(cx: &mut TestAppContext) {
        let shown = Shown {
            actions: vec![
                CardAction::Message,
                CardAction::JoinVoice,
                CardAction::Call,
                CardAction::More,
            ],
            bio: Fetched::Loading,
            in_common: Some(Fetched::Loading),
            now: Some("In voice · lounge".into()),
            ..Shown::default()
        };
        let (cx, heard) = draw(cx, shown);
        for (selector, action) in [
            ("Call", CardAction::Call),
            ("Message", CardAction::Message),
            ("JoinVoice", CardAction::JoinVoice),
            ("More", CardAction::More),
        ] {
            let bounds = cx.debug_bounds(selector).expect("drawn");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            assert_eq!(heard.borrow().last(), Some(&action));
        }
    }

    #[gpui::test]
    fn tab_goes_round_the_cards_buttons_without_leaving_it(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let mut seen = Vec::new();
        for _ in 0..5 {
            cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(cx);
            let focused = tree.focus.clone().expect("something has the keys");
            let node = tree
                .nodes
                .iter()
                .find(|n| n.key == focused)
                .expect("in tree");
            seen.push(node.label.clone().unwrap_or_default());
        }
        assert_eq!(seen[0], seen[4], "round again after four: {seen:?}");
        assert_eq!(seen.len(), 5);
    }

    /// Someone else's card where you stand with them as `friend`, with the buttons the
    /// model gives for it.
    fn friends_card(friend: FriendState) -> Shown {
        Shown {
            actions: model::actions(UserId::new(), UserId::new(), true, false, Some(friend)),
            friend: Some(friend),
            ..Shown::default()
        }
    }

    #[gpui::test]
    fn neither_having_asked_add_friend_sits_beside_message(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, friends_card(FriendState::None));
        assert_eq!(
            button_names(cx),
            [
                "2 workspaces in common: Dev and Games",
                "Message Alice",
                "Add Alice as a friend",
                "Call Alice",
                "More for Alice"
            ]
        );
        assert!(cx.debug_bounds("card-friend-line").is_none(), "no line yet");
        let add = cx.debug_bounds("Friend(Add)").expect("drawn");
        cx.simulate_click(add.center(), gpui::Modifiers::none());
        assert_eq!(
            heard.borrow().last(),
            Some(&CardAction::Friend(FriendAction::Add))
        );
    }

    #[gpui::test]
    fn a_friend_shows_as_a_quiet_line_with_nothing_to_press(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, friends_card(FriendState::Friends));
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("You and Alice are friends").role, "Group");
        let names = button_names(cx);
        assert!(
            !names.iter().any(|n| n.contains("friend")),
            "ending it is in More: {names:?}"
        );
    }

    #[gpui::test]
    fn someone_who_asks_you_gets_accept_on_the_card(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, friends_card(FriendState::AsksYou));
        let tree = a11y_tree::tree(cx);
        tree.labelled("Alice asked to be your friend");
        assert_eq!(
            tree.labelled("Accept Alice's friend request").role,
            "Button"
        );
        let accept = cx.debug_bounds("Friend(Accept)").expect("drawn");
        cx.simulate_click(accept.center(), gpui::Modifiers::none());
        assert_eq!(
            heard.borrow().last(),
            Some(&CardAction::Friend(FriendAction::Accept))
        );
    }

    #[gpui::test]
    fn a_request_you_sent_says_so_with_cancel(cx: &mut TestAppContext) {
        let asked = FriendState::Asked(yapp_domain::FriendRequestId::new());
        let (cx, heard) = draw(cx, friends_card(asked));
        let tree = a11y_tree::tree(cx);
        tree.labelled("You asked Alice to be friends");
        tree.labelled("Cancel your friend request to Alice");
        let cancel = cx.debug_bounds("Friend(Cancel)").expect("drawn");
        cx.simulate_click(cancel.center(), gpui::Modifiers::none());
        assert_eq!(
            heard.borrow().last(),
            Some(&CardAction::Friend(FriendAction::Cancel))
        );
    }

    #[gpui::test]
    fn without_friends_offered_the_card_says_nothing_of_them(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("card-friend-line").is_none());
        let names = button_names(cx);
        assert!(!names.iter().any(|n| n.contains("friend")), "{names:?}");
    }

    #[gpui::test]
    fn tab_reaches_the_friend_action_before_message(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, friends_card(FriendState::AsksYou));
        let mut seen = Vec::new();
        for _ in 0..5 {
            cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(cx);
            let focused = tree.focus.clone().expect("something has the keys");
            let node = tree
                .nodes
                .iter()
                .find(|n| n.key == focused)
                .expect("in tree");
            seen.push(node.label.clone().unwrap_or_default());
        }
        assert_eq!(
            seen,
            [
                "2 workspaces in common: Dev and Games",
                "Accept Alice's friend request",
                "Message Alice",
                "Call Alice",
                "More for Alice"
            ]
        );
    }

    fn press(cx: &mut gpui::VisualTestContext, action: CardAction) {
        let name: &'static str = Box::leak(format!("{action:?}").into_boxed_str());
        let button = cx.debug_bounds(name).expect("it's on the card");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
    }

    fn two_roles() -> Vec<RoleLook> {
        let look = |name: &str, says: &str| RoleLook {
            name: name.to_owned().into(),
            icon: yapp_domain::RoleIcon::Smile,
            colour: Some(yapp_domain::ProfileColour::Rose),
            says: says.to_owned().into(),
        };
        vec![
            look("Host", "Can move people."),
            look("Raid team", "No extra powers."),
        ]
    }

    #[gpui::test]
    fn a_card_says_which_roles_they_have_and_what_each_means(cx: &mut TestAppContext) {
        let shown = Shown {
            roles: two_roles(),
            explained: Some(1),
            ..Shown::default()
        };
        let (cx, heard) = draw(cx, shown);
        let tree = crate::a11y_tree::tree(cx);
        assert!(tree.has("Group", "Roles: Host, Raid team"));
        assert_eq!(
            tree.one("Status").label.as_deref(),
            Some("No extra powers.")
        );
        assert!(tree.has("Button", "What Host means"));
        assert!(!tree.has("Button", "Set roles for Alice"));
        press(cx, CardAction::ExplainRole(0));
        assert_eq!(*heard.borrow(), [CardAction::ExplainRole(0)]);
    }

    #[gpui::test]
    fn whoever_may_give_roles_can_from_the_card_even_to_someone_without_any(
        cx: &mut TestAppContext,
    ) {
        let shown = Shown {
            sets_roles: true,
            ..Shown::default()
        };
        let (cx, heard) = draw(cx, shown);
        assert_eq!(button_names(cx)[0], "Set roles for Alice");
        press(cx, CardAction::SetRoles);
        assert_eq!(*heard.borrow(), [CardAction::SetRoles]);
    }

    #[gpui::test]
    fn someone_without_roles_has_no_empty_line_for_them(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let labels = crate::a11y_tree::tree(cx);
        let labels = labels.with_role("Group").into_iter();
        let mut labels = labels.filter_map(|n| n.label.as_deref());
        assert!(!labels.any(|l| l.contains("ole")));
    }
}
