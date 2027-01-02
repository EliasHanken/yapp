//! A person's profile card (#145), "A. The person"
//! (docs/plans/2026-12-19-identity-and-settings.md): who is this, before anything else.
//! Their banner with nothing on it; their name, status and picture (`head`); the voice
//! room they're in (`room`); their bio and roles; what's between you (`facts`); and
//! Message, Add friend, Call and More, or Edit profile on your own card. It floats beside
//! what opened it: your profile bar, a person in the Details panel, or a mention in a
//! message. Your own card is where you say how you're shown and what you're up to (`own`,
//! `status_line`).
//!
//! [`card`] draws it from a [`CardContent`] and reports its buttons through a callback,
//! so it can be drawn and tested without the shell; `opening` is the shell's side
//! (opening, fetching, closing, focus).

mod banner;
mod facts;
mod head;
mod model;
mod opening;
mod own;
mod room;
mod status_line;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, RenderImage, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::friends::FriendState;
use yapp_domain::Status;
use yapp_protocol::http::UserDto;

pub(crate) use banner::{ROOM as BANNER_ROOM, banner};
pub(crate) use head::{Under, head, name_size};
pub(crate) use model::{CardAction, CardExtras, LocalTime, Opener, local_time, mentioned};
pub(crate) use opening::ProfileCards;
pub(crate) use own::Own;
pub(crate) use room::Room;
pub(crate) use status_line::{StatusFailed, StatusLine};

use crate::avatar::{self, Banner, Paint};
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::friends::FriendAction;
use crate::icons::{Icon, icon};
use crate::person_roles::PersonRoles;
use crate::remote::Known;
use crate::role_look::{self, RoleLook};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, ghost_place, primary_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::UnderButton;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::steady::Steady;
use crate::ui::waiting::waiting;

/// How wide a card is.
pub const WIDTH: f32 = 340.0;
/// The picture's size on the card.
pub const PICTURE: f32 = 72.0;
/// Roles shown on a card before the rest is counted.
const MAX_ROLES: usize = 6;
/// How tall the switches for someone's roles may get on their card before they scroll.
const SETTING_ROLES_HEIGHT: f32 = 280.0;
/// The place of a role that isn't known yet: a tag's.
const ROLE_PLACE: (f32, f32) = (76.0, 23.0);
/// The place of a bio that isn't known yet: a line of it.
const BIO_PLACE: (f32, f32) = (190.0, 21.0);
/// How large the icon buttons beside Message are: as tall as it is.
const ICON_BUTTON: f32 = 32.0;

/// On your own card while what you choose can't reach the server.
const CONNECT: &str = "Connect to change your status.";

/// Everything a card shows.
pub struct CardContent {
    pub user: UserDto,
    pub status: Status,
    /// Their picture made at [`PICTURE`], or its stand-in; `None` when they have none.
    pub picture: Option<Arc<RenderImage>>,
    /// Their banner made for [`BANNER_ROOM`], or its empty place; `None` when they have none.
    pub banner: Option<Banner>,
    /// Their bio ("" when they wrote none).
    pub bio: Known<String>,
    /// The workspaces you're both in, by name; none on your own card.
    pub in_common: Option<Known<Vec<String>>>,
    /// Whether the workspaces you share are named.
    pub in_common_open: bool,
    /// The voice room they're in, while they're in one you can open.
    pub room: Option<Room>,
    /// Since when its Join shows.
    pub join: Steady,
    pub actions: Vec<CardAction>,
    /// Where the menu of its More opens.
    pub more: UnderButton,
    /// What the Call button says ([`model::call_label`]).
    pub call_label: String,
    /// Their sentence, colour and local time, on a server with them.
    pub extras: CardExtras,
    /// Where you stand as friends; `None` where friends aren't offered (your own card,
    /// an app's bot, someone you blocked, a server without them).
    pub friend: Option<FriendState>,
    /// Your own card's part; `None` on anyone else's.
    pub own: Option<Own>,
    /// One of YAPP's own bots.
    pub official: bool,
    /// Their roles in the open workspace, beyond what every member has; `None` while they
    /// aren't known and on their way.
    pub roles: Option<Vec<RoleLook>>,
    /// Which of `roles` is being explained.
    pub explained: Option<usize>,
    /// Whether you may give them roles or take them, and the switches once you're at it.
    pub sets_roles: bool,
    /// The server has yet to say whether you may: its button's place is kept.
    pub may_set_roles: bool,
    /// It couldn't be refreshed: what shows is from before.
    pub from_before: bool,
    pub setting_roles: Option<Entity<PersonRoles>>,
}

impl CardContent {
    /// What's painted for them where there's no picture. Their colour comes with their
    /// profile: until that's here it's nobody's.
    fn paint(&self) -> Paint {
        match self.bio {
            Known::Unknown | Known::Failed(_) => Paint::UNKNOWN,
            _ => Paint::of(self.user.id, self.extras.colour),
        }
    }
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
        .debug_selector(|| "profile-card".to_owned())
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
        .child(banner(content.banner.as_ref(), content.paint(), t))
        .child(
            div()
                .flex_none()
                .p(Theme::space(4))
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(who(&content, on.clone(), t))
                .children(content.own.as_ref().and_then(|own| own.status.clone()))
                .children(content.own.as_ref().filter(|own| !own.connected).map(|_| {
                    head::label("card-connect", CONNECT)
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(CONNECT)
                }))
                .children(
                    (content.room.clone())
                        .map(|room| room::room_row(room, content.join.clone(), on.clone(), t)),
                )
                .children(bio(&content, t))
                .children(roles(&content, on.clone(), t))
                .children(facts::facts(&content, on.clone(), t))
                .children(facts::friend_request(&content, on.clone(), t))
                .children(from_before(&content, t))
                .children(content.own.is_some().then(|| div().h(px(1.0)).bg(c.line)))
                .child(buttons(&content, on.clone(), t))
                .children(stop_agents(&content, on, t)),
        )
}

/// `id` on this person's card alone: how long something is awaited is counted by its id.
fn for_person(id: &str, content: &CardContent) -> SharedString {
    format!("{id}-{}", content.user.id).into()
}

/// Who it is; on your own card, how you're shown.
fn who(content: &CardContent, on: OnAction, t: &Theme) -> Div {
    let name = head::name(shown_name(&content.user), t).into_any_element();
    let picture = picture(content, t).into_any_element();
    if let Some(own) = &content.own {
        return own::own_head(name, &content.user.username, own, picture, on, t);
    }
    let under = Under {
        username: content.user.username.clone(),
        bot: content.user.bot.then_some(content.official),
        status: content.status,
        local_time: content.extras.local_time.clone(),
        sentence: content.extras.sentence.clone(),
    };
    head(name, under, picture, t)
}

/// That what shows couldn't be refreshed. Your own card says so of the connection itself.
fn from_before(content: &CardContent, t: &Theme) -> Option<Stateful<Div>> {
    const SAYS: &str = "Couldn't refresh this. It may have changed.";
    let told = content.own.as_ref().is_some_and(|own| !own.connected);
    (content.from_before && !told).then(|| {
        head::label("card-from-before", SAYS)
            .debug_selector(|| "card-from-before".to_owned())
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(SAYS)
    })
}

/// Their roles, each a button that says what it lets them do; then Roles… for whoever may
/// give or take them, with the switches under it.
fn roles(content: &CardContent, on: OnAction, t: &Theme) -> Option<Div> {
    let Some(looks) = &content.roles else {
        let place = waiting(
            for_person("card-roles-coming", content),
            "Loading their roles…",
            ROLE_PLACE,
            t,
        );
        return Some(div().child(place));
    };
    let set_soon = content.may_set_roles && !content.sets_roles;
    if looks.is_empty() && !content.sets_roles && !set_soon {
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
            .map(|d| match open {
                true => d.bg(c.accent_pill).text_color(c.accent_text),
                false => d.hover(|s| s.bg(c.hover).text_color(c.text)),
            })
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
            // First in its line, its words start where the rest of the card's do.
            .when(looks.is_empty(), |d| d.ml(-Theme::space(3) - px(1.0)))
            .debug_selector(|| format!("{:?}", CardAction::SetRoles))
            .on_click(move |click, window, cx| on(CardAction::SetRoles, click, window, cx))
    });
    // As tall as the button, so nothing under it moves when that comes.
    let set_soon = set_soon.then(|| ghost_place("Roles…", t));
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
        .children(set)
        .children(set_soon);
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
            .child(switches)
            .scrolls(t)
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
pub fn shown_name(user: &UserDto) -> String {
    match user.display_name.is_empty() {
        true => user.username.clone(),
        false => user.display_name.clone(),
    }
}

/// Their picture in its presence ring, named with their status for a screen reader.
fn picture(content: &CardContent, t: &Theme) -> Stateful<Div> {
    let face = avatar::avatar_on(
        &content.user,
        content.picture.clone(),
        PICTURE,
        content.paint(),
    );
    // Said for tests: never initials for someone who has a picture.
    let face = div()
        .when(content.picture.is_none(), |d| {
            d.debug_selector(|| "card-initials".to_owned())
        })
        .child(face)
        .into_any_element();
    let name = avatar::presence_name(&shown_name(&content.user), content.status);
    let ring = avatar::presence_ring(content.status, t);
    div()
        .id("card-picture")
        .debug_selector(|| "card-picture".to_owned())
        .role(Role::Image)
        .aria_label(SharedString::from(name))
        .flex_none()
        .child(avatar::ringed(face, PICTURE, ring))
}

/// The bio, if they wrote one; its place until that's known; why it isn't, if it failed.
fn bio(content: &CardContent, t: &Theme) -> Option<Stateful<Div>> {
    let c = t.colors;
    match &content.bio {
        Known::Seen(text) | Known::Here(text) if text.is_empty() => None,
        Known::Seen(text) | Known::Here(text) => Some(
            div()
                .id("card-bio")
                .role(Role::Label)
                .aria_value(SharedString::from(text.clone()))
                .whitespace_normal()
                .text_color(c.soft)
                .child(text.clone()),
        ),
        Known::Unknown => Some(div().id("card-bio").child(waiting(
            for_person("card-bio-coming", content),
            "Loading their profile…",
            BIO_PLACE,
            t,
        ))),
        Known::Failed(why) => Some(
            problem(format!("Couldn't load the profile: {why}"), t).text_size(px(t.size.small)),
        ),
    }
}

/// The last row: on your own card whether people see your local time, with Edit profile;
/// on someone else's Message across it, then Add friend (while neither has asked), Call
/// and More.
fn buttons(content: &CardContent, on: OnAction, t: &Theme) -> Div {
    let name = shown_name(&content.user);
    let square = |glyph: IconButton| {
        glyph
            .build(t)
            .size(px(ICON_BUTTON))
            .border_color(t.colors.line)
    };
    let shares_time = content.own.is_some() && content.extras.local_time.is_some();
    let note = shares_time.then(|| {
        note("People see your local time", t)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.small))
    });
    let row = div()
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .children(note);
    content.actions.iter().fold(row, |row, action| {
        let on = on.clone();
        let action = *action;
        let fire = move |click: &ClickEvent, window: &mut Window, cx: &mut App| {
            on(action, click, window, cx)
        };
        let button = match action {
            CardAction::EditProfile => edit_profile(t).when(!shares_time, |b| b.flex_1()),
            CardAction::Message => primary_button("card-message", "Message", true, t)
                .aria_label(SharedString::from(format!("Message {name}")))
                .flex_1(),
            CardAction::Call => square(IconButton::new(
                "card-call",
                Icon::Call,
                content.call_label.clone(),
            )),
            CardAction::More => square(IconButton::new(
                "card-more",
                Icon::More,
                format!("More for {name}"),
            ))
            .relative()
            .child(content.more.watch()),
            CardAction::Friend(FriendAction::Add) => square(IconButton::new(
                "card-add-friend",
                Icon::AddFriend,
                FriendAction::Add.spoken(&name),
            )),
            // Under this row, and those of the room, the facts, the friend request and the roles, not buttons
            // in this row.
            CardAction::StopAgents
            | CardAction::JoinVoice
            | CardAction::GoToRoom
            | CardAction::ShowAs(_)
            | CardAction::ShowInCommon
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

/// Under the others on your own card, across it.
fn stop_agents(content: &CardContent, on: OnAction, t: &Theme) -> Option<Stateful<Div>> {
    let action = CardAction::StopAgents;
    content.actions.contains(&action).then(|| {
        secondary_button("card-stop-agents", crate::stop_agents::LABEL, t)
            .debug_selector(move || format!("{action:?}"))
            .py(px(4.0))
            .text_size(px(t.size.small))
            .flex_row_reverse()
            .items_center()
            .gap(px(7.0))
            .child(icon(Icon::Stop, 13.0, t.colors.soft))
            .on_click(move |click, window, cx| on(action, click, window, cx))
    })
}

fn edit_profile(t: &Theme) -> Stateful<Div> {
    secondary_button("card-edit-profile", "Edit profile", t)
        .py(px(4.0))
        .text_size(px(t.size.small))
        // The pencil comes before the words.
        .flex_row_reverse()
        .items_center()
        .gap(px(7.0))
        .child(icon(Icon::Edit, 13.0, t.colors.soft))
}

#[cfg(test)]
mod tests {
    use crate::status_sentence::Sentence;
    use std::cell::RefCell;

    use gpui::{Context, IntoElement, Render, TestAppContext};
    use yapp_domain::{Presence, UserId};

    use super::*;
    use crate::a11y_tree;
    use crate::avatar::Fit;

    fn alice() -> UserDto {
        UserDto {
            id: UserId::new(),
            username: "alice".into(),
            display_name: "Alice".into(),
            avatar: None,
            bot: false,
        }
    }

    fn a_banner(fit: Fit) -> Banner {
        let pixel = image::Frame::new(image::RgbaImage::new(1, 1));
        Banner {
            picture: Arc::new(RenderImage::new(vec![pixel])),
            fit,
        }
    }

    /// A room they share a screen in, with two others.
    fn lounge(person: &UserDto) -> Room {
        let seat = |user: UserId| {
            let seat = serde_json::json!({
                "user_id": user,
                "channel_id": yapp_domain::ChannelId::new(),
                "sharing": { "kind": "screen", "since": "2026-12-23T14:00:00Z" },
            });
            serde_json::from_value(seat).expect("a seat")
        };
        let seats = [seat(person.id), seat(UserId::new()), seat(UserId::new())];
        Room::new(
            "lounge".into(),
            &seats,
            person.id,
            UserId::new(),
            Some("Join"),
        )
    }

    /// What a test card shows.
    #[derive(Clone)]
    struct Shown {
        actions: Vec<CardAction>,
        bio: Known<String>,
        in_common: Option<Known<Vec<String>>>,
        in_common_open: bool,
        room: Option<Room>,
        banner: Option<Fit>,
        user: UserDto,
        status: Status,
        /// Your own card: how you're shown, and whether you're connected.
        own: Option<(Presence, bool)>,
        extras: CardExtras,
        friend: Option<FriendState>,
        roles: Vec<RoleLook>,
        explained: Option<usize>,
        sets_roles: bool,
        dark: bool,
    }

    impl Default for Shown {
        fn default() -> Self {
            Shown {
                actions: vec![CardAction::Message, CardAction::Call, CardAction::More],
                bio: Known::Here("Builds things.".into()),
                in_common: Some(Known::Here(vec!["Dev".into(), "Games".into()])),
                in_common_open: false,
                room: None,
                banner: None,
                user: alice(),
                status: Status::Idle,
                own: None,
                extras: CardExtras::default(),
                friend: None,
                roles: Vec::new(),
                explained: None,
                sets_roles: false,
                dark: false,
            }
        }
    }

    struct Card {
        shown: Shown,
        join: Steady,
        heard: Rc<RefCell<Vec<CardAction>>>,
        focus: FocusHandle,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(self.shown.dark);
            let heard = self.heard.clone();
            let shown = self.shown.clone();
            let content = CardContent {
                user: shown.user,
                status: shown.status,
                picture: None,
                banner: shown.banner.map(a_banner),
                bio: shown.bio,
                in_common: shown.in_common,
                in_common_open: shown.in_common_open,
                room: shown.room,
                join: self.join.clone(),
                actions: shown.actions,
                more: UnderButton::default(),
                call_label: "Call Alice".into(),
                extras: shown.extras,
                friend: shown.friend,
                own: shown.own.map(|(presence, connected)| Own {
                    presence,
                    connected,
                    status: None,
                }),
                official: false,
                roles: Some(shown.roles),
                may_set_roles: false,
                from_before: false,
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
            join: Steady::default(),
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
    fn that_it_didnt_load_is_said_at_once(cx: &mut TestAppContext) {
        let bio = Known::Failed("no connection".into());
        let (cx, _) = draw(
            cx,
            Shown {
                bio,
                ..Shown::default()
            },
        );
        let tree = a11y_tree::tree(cx);
        let why = "Couldn't load the profile: no connection";
        assert!(
            tree.said().contains(&("Assertive", why)),
            "{:?}",
            tree.said()
        );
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
                "2 workspaces shared: Dev and Games",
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
            bio: Known::Here(String::new()),
            in_common: None,
            own: Some((Presence::Online, true)),
            extras: here(),
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        assert_eq!(button_names(cx), ["Edit profile"]);
        let labels = labels(cx);
        assert!(!labels.iter().any(|l| l.contains("where Alice is")));
    }

    /// The ways to be shown, by name, and whether each is the chosen one.
    fn ways(cx: &mut gpui::VisualTestContext) -> Vec<(String, bool)> {
        let tree = a11y_tree::tree(cx);
        (tree.children_of(tree.labelled("Show me as")).iter())
            .map(|way| {
                assert_eq!(way.role, "RadioButton");
                let chosen = way.toggled.as_deref() == Some("True");
                (way.label.clone().unwrap_or_default(), chosen)
            })
            .collect()
    }

    fn yours(presence: Presence, connected: bool) -> Shown {
        Shown {
            actions: vec![CardAction::EditProfile],
            in_common: None,
            own: Some((presence, connected)),
            ..Shown::default()
        }
    }

    #[gpui::test]
    fn your_own_card_is_where_you_choose_how_youre_shown(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, yours(Presence::DoNotDisturb, true));
        let of = |name: &str, chosen| (name.to_owned(), chosen);
        assert_eq!(
            ways(cx),
            [
                of("Online", false),
                of("Idle", false),
                of("Do not disturb", true),
                of("Invisible", false),
            ]
        );
        let invisible = a11y_tree::tree(cx)
            .labelled("Invisible")
            .description
            .clone();
        assert_eq!(invisible.as_deref(), Some("Look offline, use everything"));
        let strip = |cx: &mut gpui::VisualTestContext, way| cx.debug_bounds(way).expect("drawn");
        // The longest word still leaves the picture its place.
        let last = strip(cx, "show-me-Invisible");
        let picture = strip(cx, "card-picture");
        assert!(
            last.right() <= picture.left(),
            "{last:?} beside {picture:?}"
        );
        cx.simulate_click(last.center(), gpui::Modifiers::none());
        assert_eq!(*heard.borrow(), [CardAction::ShowAs(Presence::Invisible)]);
    }

    #[gpui::test]
    fn offline_your_card_says_why_you_cant_choose(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, yours(Presence::Online, false));
        let idle = cx.debug_bounds("show-me-Idle").expect("drawn");
        cx.simulate_click(idle.center(), gpui::Modifiers::none());
        assert_eq!(*heard.borrow(), []);
        assert!(labels(cx).contains(&"Connect to change your status.".to_owned()));
    }

    /// The extras of someone who shares their local time.
    fn here() -> CardExtras {
        let now = time::macros::datetime!(2026-12-23 13:32 UTC);
        CardExtras {
            local_time: Some(local_time("Alice", 60, now)),
            ..CardExtras::default()
        }
    }

    #[gpui::test]
    fn the_picture_wears_their_status_and_says_it(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("Alice, Idle").role, "Image");
    }

    #[gpui::test]
    fn their_voice_room_says_whats_going_on_and_lets_you_in(cx: &mut TestAppContext) {
        let shown = Shown::default();
        let shown = Shown {
            room: Some(lounge(&shown.user)),
            ..shown
        };
        let (cx, heard) = draw(cx, shown);
        let tree = a11y_tree::tree(cx);
        let room = "In lounge. Sharing a screen, with 2 others";
        assert_eq!(tree.buttons_in(room), ["Join lounge"]);
        press(cx, CardAction::JoinVoice);
        assert!(heard.borrow().is_empty(), "it has only just turned up");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        press(cx, CardAction::JoinVoice);
        assert_eq!(*heard.borrow(), [CardAction::JoinVoice]);
    }

    #[gpui::test]
    fn out_of_voice_there_is_no_room(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("card-room").is_none());
    }

    #[gpui::test]
    fn nothing_lies_on_the_banner(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        let banner = cx.debug_bounds("banner-drawn").expect("drawn");
        assert_eq!(banner.size.height, px(124.0));
        for part in ["card-picture", "card-name"] {
            let part = cx.debug_bounds(part).expect(part);
            assert!(part.top() >= banner.bottom(), "{part:?} under {banner:?}");
        }
    }

    #[gpui::test]
    fn a_see_through_banner_stands_whole_and_a_photo_fills(cx: &mut TestAppContext) {
        for (fit, drawn) in [(Fit::Whole, "banner-whole"), (Fit::Filled, "banner-filled")] {
            let shown = Shown {
                banner: Some(fit),
                ..Shown::default()
            };
            let (cx, _) = draw(cx, shown);
            assert!(cx.debug_bounds(drawn).is_some(), "{drawn}");
            assert!(cx.debug_bounds("banner-drawn").is_none());
        }
    }

    #[gpui::test]
    fn a_long_name_many_roles_and_a_long_sentence_stay_on_the_card(cx: &mut TestAppContext) {
        let look = two_roles().remove(1);
        let mut user = alice();
        user.username = "a".repeat(32);
        for name in ["W".repeat(64), "Bartholomew Featherstone-Lindqvist".into()] {
            user.display_name = name;
            let shown = Shown {
                user: user.clone(),
                status: Status::DoNotDisturb,
                extras: CardExtras {
                    sentence: Some(Sentence {
                        text: "M".repeat(80),
                        end: Some(" until 24 Dec, 09:00".into()),
                    }),
                    ..here()
                },
                roles: vec![look.clone(); 12],
                sets_roles: true,
                friend: Some(FriendState::Friends),
                ..Shown::default()
            };
            let (cx, _) = draw(cx, shown);
            let card = cx.debug_bounds("banner-drawn").expect("drawn");
            for part in [
                "card-name",
                "card-picture",
                "card-sentence",
                "SetRoles",
                "More",
            ] {
                let part = cx.debug_bounds(part).expect(part);
                assert!(part.right() <= card.right() - px(15.0), "{part:?}");
                assert!(part.left() >= card.left() + px(15.0), "{part:?}");
            }
            let name = cx.debug_bounds("card-name").expect("drawn").size.height;
            assert!(name <= px(48.0), "two lines at most: {name:?}");
        }
    }

    fn labels(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        tree.nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    #[gpui::test]
    fn a_card_says_their_name_status_and_time(cx: &mut TestAppContext) {
        let shown = Shown {
            extras: here(),
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        let tree = a11y_tree::tree(cx);
        for said in ["@alice", "Idle", "14:32 where Alice is"] {
            assert_eq!(tree.labelled(said).role, "Label", "{said}");
        }
    }

    #[gpui::test]
    fn their_sentence_and_its_end_come_beside_the_word(cx: &mut TestAppContext) {
        let shown = Shown {
            extras: CardExtras {
                sentence: Some(Sentence {
                    text: "🎨 Painting the boat".into(),
                    end: Some(" until 17:00".into()),
                }),
                ..CardExtras::default()
            },
            dark: true,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        let tree = a11y_tree::tree(cx);
        tree.labelled("🎨 Painting the boat until 17:00");
        tree.labelled("Idle");
    }

    #[gpui::test]
    fn without_extras_the_card_says_nothing_of_them(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("card-sentence").is_none());
        let labels = labels(cx);
        assert!(!labels.iter().any(|l| l.contains(" where ")), "{labels:?}");
    }

    #[gpui::test]
    fn a_bot_is_never_taken_for_a_person(cx: &mut TestAppContext) {
        let mut user = alice();
        user.bot = true;
        let shown = Shown {
            user,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, shown);
        assert!(cx.debug_bounds("card-bot").is_some());
    }

    #[gpui::test]
    fn pressing_the_workspaces_you_share_asks_to_name_them(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, Shown::default());
        assert!(cx.debug_bounds("in-common-names").is_none(), "closed");
        let chip = cx.debug_bounds("ShowInCommon").expect("drawn");
        cx.simulate_click(chip.center(), gpui::Modifiers::none());
        assert_eq!(heard.borrow().last(), Some(&CardAction::ShowInCommon));
    }

    #[gpui::test]
    fn asked_for_the_workspaces_are_named(cx: &mut TestAppContext) {
        let open = Shown {
            in_common_open: true,
            dark: true,
            ..Shown::default()
        };
        let (cx, _) = draw(cx, open);
        assert!(cx.debug_bounds("in-common-names").is_some());
    }

    #[gpui::test]
    fn that_you_share_no_workspace_is_said_with_nothing_to_press(cx: &mut TestAppContext) {
        let none = Shown {
            in_common: Some(Known::Here(Vec::new())),
            ..Shown::default()
        };
        let (cx, _) = draw(cx, none);
        assert!(a11y_tree::tree(cx).has("Label", "No workspaces shared"));
    }

    #[gpui::test]
    fn pressing_a_button_reports_what_it_does(cx: &mut TestAppContext) {
        let shown = Shown {
            bio: Known::Unknown,
            in_common: Some(Known::Unknown),
            ..Shown::default()
        };
        let (cx, heard) = draw(cx, shown);
        for (selector, action) in [
            ("Call", CardAction::Call),
            ("Message", CardAction::Message),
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
            actions: model::actions(UserId::new(), UserId::new(), true, Some(friend)),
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
                "2 workspaces shared: Dev and Games",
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
    fn a_friend_is_a_fact_with_nothing_to_press(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, friends_card(FriendState::Friends));
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("You and Alice are friends").role, "Label");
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
                "2 workspaces shared: Dev and Games",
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
        let edge = cx.debug_bounds("card-name").expect("drawn").left();
        let button = cx.debug_bounds("SetRoles").expect("drawn").left();
        let words = button + Theme::space(3) + px(1.0);
        assert_eq!(words, edge, "in line with the rest");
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
