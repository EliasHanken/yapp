//! A person's profile card (#145): their banner, a large picture with their status,
//! name, @username, bio and the workspaces you share, then Edit profile on your own
//! card or Message and Call on someone else's. It floats beside what opened it: your
//! profile bar, a person in the Details panel, or a mention in a message.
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
    AnyElement, App, Div, FocusHandle, FontWeight, InteractiveElement as _, IntoElement as _,
    ObjectFit, ParentElement as _, RenderImage, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, hsla, img,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::Status;
use yapp_protocol::http::UserDto;

pub(crate) use model::{CardAction, Opener};
pub(crate) use opening::ProfileCards;

use crate::avatar::{self, corner, hue};
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::icons::Icon;
use crate::status;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::icon_button::IconButton;
use crate::ui::property_row::{property_list, property_row};

/// How wide a card is.
pub const WIDTH: f32 = 300.0;
/// The picture's size on the card.
pub const PICTURE: f32 = 64.0;
const BANNER_HEIGHT: f32 = 72.0;
/// The ring of card colour around the picture, lifting it off the banner.
const RING: f32 = 3.0;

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
    pub actions: Vec<CardAction>,
    /// What the Call button says ([`model::call_label`]).
    pub call_label: String,
}

type OnAction = Rc<dyn Fn(CardAction, &mut Window, &mut App)>;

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
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .text_color(c.text)
        .text_size(px(t.size.body))
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(banner(&content, t))
        .child(
            div()
                .px(Theme::space(4))
                .pb(Theme::space(4))
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(picture(&content, t))
                .child(identity(&content, t))
                .children(bio(&content.bio, t))
                .children(content.in_common.as_ref().map(|shared| {
                    div()
                        .pt(Theme::space(3))
                        .border_t_1()
                        .border_color(c.line)
                        .child(property_list(t).child(property_row(
                            "Workspaces",
                            in_common_value(shared, t),
                            t,
                        )))
                }))
                .child(buttons(&content, on, t)),
        )
}

/// The name a card goes by: the display name, or the username if there's none.
fn shown_name(user: &UserDto) -> String {
    match user.display_name.is_empty() {
        true => user.username.clone(),
        false => user.display_name.clone(),
    }
}

/// The banner: their image, or a band of their colour.
fn banner(content: &CardContent, t: &Theme) -> Div {
    let top = px(t.radius.md - 1.0);
    div()
        .h(px(BANNER_HEIGHT))
        .w_full()
        .rounded_t(top)
        .bg(hsla(hue(content.user.id), 0.45, 0.62, 1.0))
        .when_some(content.banner.clone(), |d, path| {
            d.child(
                img(path)
                    .size_full()
                    .rounded_t(top)
                    .object_fit(ObjectFit::Cover),
            )
        })
}

/// The large picture, pulled up over the banner, with their status on its corner.
fn picture(content: &CardContent, t: &Theme) -> Div {
    let c = t.colors;
    let face = avatar::avatar(&content.user, content.picture.clone(), PICTURE);
    div().mt(px(-PICTURE / 2.0 - RING)).child(
        div()
            .p(px(RING))
            .rounded(px(corner(PICTURE + 2.0 * RING)))
            .bg(c.panel)
            .w(px(PICTURE + 2.0 * RING))
            .child(status::with_status(
                face,
                PICTURE,
                content.status,
                c.panel,
                t,
            )),
    )
}

/// Name (with a Bot badge for an app's bot), then @username and their status in words.
fn identity(content: &CardContent, t: &Theme) -> Div {
    let c = t.colors;
    div()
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
                    row.child(crate::ui::pill::bot_tag(t))
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("@{}", content.user.username)),
                )
                .child(div().child("·"))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(Theme::space(1))
                        .child(status::badge(content.status, 8.0, c.panel, t))
                        .child(status::label(content.status)),
                ),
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

fn in_common_value(shared: &Fetched<Vec<String>>, t: &Theme) -> AnyElement {
    let c = t.colors;
    match shared {
        Fetched::Ready(names) => div()
            .whitespace_normal()
            .child(model::in_common_line(names))
            .into_any_element(),
        Fetched::Loading => div()
            .text_color(c.muted)
            .child("Loading…")
            .into_any_element(),
        Fetched::Failed(_) => div()
            .text_color(c.muted)
            .child("Couldn't check")
            .into_any_element(),
    }
}

/// Edit profile across the card, or Message across it with Call beside.
fn buttons(content: &CardContent, on: OnAction, t: &Theme) -> Div {
    let name = shown_name(&content.user);
    let row = div().flex().items_center().gap(Theme::space(2));
    content.actions.iter().fold(row, |row, action| {
        let on = on.clone();
        let action = *action;
        let fire =
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| on(action, window, cx);
        match action {
            CardAction::EditProfile => row.child(
                secondary_button("card-edit-profile", "Edit profile", t)
                    .flex_1()
                    .debug_selector(move || format!("{action:?}"))
                    .on_click(fire),
            ),
            CardAction::Message => row.child(
                primary_button("card-message", format!("Message {name}"), true, t)
                    .flex_1()
                    .debug_selector(move || format!("{action:?}"))
                    .on_click(fire),
            ),
            CardAction::Call => row.child(
                IconButton::new("card-call", Icon::Call, content.call_label.clone())
                    .build(t)
                    .debug_selector(move || format!("{action:?}"))
                    .border_1()
                    .border_color(t.colors.line)
                    .on_click(fire),
            ),
        }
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

    struct Card {
        actions: Vec<CardAction>,
        bio: Fetched<String>,
        in_common: Option<Fetched<Vec<String>>>,
        heard: Rc<RefCell<Vec<CardAction>>>,
        focus: FocusHandle,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let heard = self.heard.clone();
            let content = CardContent {
                user: alice(),
                status: Status::Idle,
                picture: None,
                banner: None,
                bio: self.bio.clone(),
                in_common: self.in_common.clone(),
                actions: self.actions.clone(),
                call_label: "Call Alice".into(),
            };
            div().size_full().child(card(
                content,
                &self.focus,
                Rc::new(move |a, _, _| heard.borrow_mut().push(a)),
                &t,
            ))
        }
    }

    type Heard = Rc<RefCell<Vec<CardAction>>>;

    fn draw(
        cx: &mut TestAppContext,
        actions: Vec<CardAction>,
        bio: Fetched<String>,
        in_common: Option<Fetched<Vec<String>>>,
    ) -> (&mut gpui::VisualTestContext, Heard) {
        cx.update(form::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Card {
            actions,
            bio,
            in_common,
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

    #[gpui::test]
    fn someone_elses_card_is_a_dialog_named_for_them_with_message_and_call(
        cx: &mut TestAppContext,
    ) {
        let (cx, _) = draw(
            cx,
            vec![CardAction::Message, CardAction::Call],
            Fetched::Ready("Builds things.".into()),
            Some(Fetched::Ready(vec!["Dev".into(), "Games".into()])),
        );
        let tree = a11y_tree::tree(cx);
        assert_eq!(
            tree.one("Dialog").label.as_deref(),
            Some("Profile of Alice")
        );
        let buttons: Vec<_> = tree
            .with_role("Button")
            .iter()
            .map(|b| b.label.clone().unwrap_or_default())
            .collect();
        assert_eq!(buttons, ["Message Alice", "Call Alice"]);
        for b in tree.with_role("Button") {
            assert!(b.accepts("Click"), "{b:?}");
        }
    }

    #[gpui::test]
    fn your_own_card_offers_edit_profile(cx: &mut TestAppContext) {
        let (cx, _) = draw(
            cx,
            vec![CardAction::EditProfile],
            Fetched::Ready(String::new()),
            None,
        );
        let tree = a11y_tree::tree(cx);
        let buttons: Vec<_> = tree
            .with_role("Button")
            .iter()
            .map(|b| b.label.clone().unwrap_or_default())
            .collect();
        assert_eq!(buttons, ["Edit profile"]);
    }

    #[gpui::test]
    fn pressing_a_button_reports_what_it_does(cx: &mut TestAppContext) {
        let (cx, heard) = draw(
            cx,
            vec![CardAction::Message, CardAction::Call],
            Fetched::Loading,
            Some(Fetched::Loading),
        );
        for (selector, action) in [("Call", CardAction::Call), ("Message", CardAction::Message)] {
            let bounds = cx.debug_bounds(selector).expect("drawn");
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            assert_eq!(heard.borrow().last(), Some(&action));
        }
    }
}
