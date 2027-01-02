//! What's between you and the person on a card: whether you're friends, the workspaces
//! you share, and a friend request waiting on one of you.

use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::friends::FriendState;

use super::{CardAction, CardContent, OnAction, model, shown_name};
use crate::friends::FriendAction;
use crate::icons::{Icon, icon};
use crate::remote::Known;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::ui::waiting::waiting;

/// The narrowest a fact is: half the card, so two stand side by side.
const HALF: f32 = 146.0;
/// The place of a fact that isn't known yet: its line and the room for its ring.
const FACT_PLACE: (f32, f32) = (HALF, 21.5);

/// "Friends" and "2 workspaces shared" beside each other, and under them the names of
/// those workspaces once asked for.
pub fn facts(content: &CardContent, on: OnAction, t: &Theme) -> Option<Div> {
    let friends = (content.friend == Some(FriendState::Friends)).then(|| friends(content, t));
    let asked = content.in_common.as_ref();
    let count = asked.map(|names| in_common(names, content, on, t));
    if friends.is_none() && count.is_none() {
        return None;
    }
    let shared = content.in_common.as_ref().and_then(Known::value);
    let names = match shared {
        Some(names) if content.in_common_open && !names.is_empty() => Some(
            div()
                .debug_selector(|| "in-common-names".to_owned())
                .text_size(px(t.size.small))
                .text_color(t.colors.soft)
                .child(model::every_name(names)),
        ),
        _ => None,
    };
    let row = div()
        .flex()
        .flex_wrap()
        .gap_x(px(14.0))
        .gap_y(px(6.0))
        .children(friends)
        .children(count);
    Some(
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(row)
            .children(names),
    )
}

/// A fact's look: an icon and a few words.
fn fact(glyph: Icon, words: String, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .min_w(px(HALF))
        .max_w_full()
        .flex()
        .items_center()
        .gap(px(7.0))
        // Room for the ring a fact you can press wears.
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded(px(t.radius.xs))
        .text_size(px(t.size.small))
        .text_color(c.soft)
        .child(icon(glyph, 13.0, c.muted))
        .child(div().min_w_0().truncate().child(words))
}

fn friends(content: &CardContent, t: &Theme) -> AnyElement {
    let name = shown_name(&content.user);
    fact(Icon::Friends, "Friends".to_owned(), t)
        .id("card-friends")
        .role(Role::Label)
        .aria_value(SharedString::from(format!("You and {name} are friends")))
        .into_any_element()
}

/// How many workspaces you share: once they're known, a button that names them all under
/// it. Its tooltip names the first few and its accessible name every one.
fn in_common(
    shared: &Known<Vec<String>>,
    content: &CardContent,
    on: OnAction,
    t: &Theme,
) -> AnyElement {
    let open = content.in_common_open;
    let c = t.colors;
    let count = model::in_common_count(shared);
    if *shared == Known::Unknown {
        return waiting(
            super::for_person("card-in-common-coming", content),
            count,
            FACT_PLACE,
            t,
        )
        .into_any_element();
    }
    let fact = fact(Icon::Members, count.clone(), t).id("card-in-common");
    let names = match shared.value() {
        Some(names) if !names.is_empty() => names,
        _ => {
            return fact
                .role(Role::Label)
                .aria_value(SharedString::from(count))
                .into_any_element();
        }
    };
    let said = format!("{count}: {}", model::every_name(names));
    fact.role(Role::Button)
        .aria_label(SharedString::from(said))
        .aria_expanded(open)
        .map(reachable)
        .cursor_pointer()
        .hover(|s| s.text_color(c.text))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .tip(Tooltip::builder(model::in_common_line(names), *t))
        .debug_selector(|| format!("{:?}", CardAction::ShowInCommon))
        .on_click(move |click, window, cx| on(CardAction::ShowInCommon, click, window, cx))
        .into_any_element()
}

/// A friend request between you, with the one thing to do about it: "Asked to be your
/// friend" with Accept (Decline is in More), "Friend request sent" with Cancel. Nothing
/// while neither has asked: Add friend is a button beside Message.
pub fn friend_request(content: &CardContent, on: OnAction, t: &Theme) -> Option<Stateful<Div>> {
    let c = t.colors;
    let state = content.friend?;
    let name = shown_name(&content.user);
    let (glyph, words, spoken) = match state {
        FriendState::None | FriendState::Friends => return None,
        FriendState::AsksYou => (
            Icon::AddFriend,
            "Asked to be your friend",
            format!("{name} asked to be your friend"),
        ),
        FriendState::Asked(_) => (
            Icon::Pending,
            "Friend request sent",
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
            .py(px(4.0))
            .text_size(px(t.size.small))
            .aria_label(SharedString::from(action.spoken(&name)))
            .debug_selector(move || format!("{card_action:?}"))
            .on_click(move |click, window, cx| on(card_action, click, window, cx))
    });
    Some(
        div()
            .id("card-friend-line")
            .role(Role::Group)
            .aria_label(SharedString::from(spoken))
            .debug_selector(|| "card-friend-line".to_owned())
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
