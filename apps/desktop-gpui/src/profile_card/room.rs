//! The voice room someone is in, on their card: its name, what they share there and with
//! how many, and the way in.

use gpui::{
    Div, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareKind;

use super::{CardAction, OnAction};
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button::button_over;
use crate::ui::steady::Steady;

/// A room, as `person`'s card tells `viewer` about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub name: String,
    /// "Sharing a screen, with 3 others"; nothing when they're there alone.
    detail: Option<String>,
    door: Option<Door>,
}

/// The way into a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    /// Into theirs, by a button that says this ([`join_word`](crate::room_row::join_word)).
    Join(&'static str),
    /// Back to your own.
    GoThere,
}

impl Room {
    /// The room called `name` with these `seats` taken, one of them by `person`. `join` is
    /// what Join says where `viewer` may.
    pub fn new(
        name: String,
        seats: &[VoiceStateDto],
        person: UserId,
        viewer: UserId,
        join: Option<&'static str>,
    ) -> Self {
        let yours = person == viewer;
        let with_you = !yours && seats.iter().any(|seat| seat.user_id == viewer);
        let others = seats
            .iter()
            .filter(|seat| seat.user_id != person && seat.user_id != viewer)
            .count();
        let theirs = seats.iter().find(|seat| seat.user_id == person);
        Room {
            name,
            detail: detail(theirs.and_then(sharing), company(with_you, others)),
            door: match yours {
                true => Some(Door::GoThere),
                false => join.map(Door::Join),
            },
        }
    }
}

fn sharing(seat: &VoiceStateDto) -> Option<&'static str> {
    match (seat.sharing.or(seat.second_share), &seat.terminal) {
        (Some(share), _) if share.kind == Some(ShareKind::Window) => Some("sharing a window"),
        (Some(_), _) => Some("sharing a screen"),
        (None, Some(_)) => Some("sharing a terminal"),
        (None, None) => None,
    }
}

fn company(with_you: bool, others: usize) -> Option<String> {
    let others = match others {
        0 => None,
        1 => Some("1 other".to_owned()),
        n => Some(format!("{n} others")),
    };
    match (with_you, others) {
        (true, Some(others)) => Some(format!("with you and {others}")),
        (true, None) => Some("with you".to_owned()),
        (false, others) => others.map(|others| format!("with {others}")),
    }
}

/// Both in one line that starts with a capital.
fn detail(sharing: Option<&str>, company: Option<String>) -> Option<String> {
    let line = match (sharing, company) {
        (Some(sharing), Some(company)) => format!("{sharing}, {company}"),
        (Some(sharing), None) => sharing.to_owned(),
        (None, company) => company?,
    };
    let (first, rest) = line.split_at(1);
    Some(format!("{}{rest}", first.to_uppercase()))
}

/// `room` on a soft green, with its button. Join opens your microphone, and their room can
/// turn up under the pointer, so a press on it counts only when it was meant (`steady`).
pub fn room_row(room: Room, steady: Steady, on: OnAction, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let place = format!("In {}", room.name);
    let said = match &room.detail {
        Some(detail) => format!("{place}. {detail}"),
        None => place.clone(),
    };
    let button = room.door.map(|door| {
        let (words, action) = match door {
            Door::Join(word) => (word, CardAction::JoinVoice),
            Door::GoThere => ("Go there", CardAction::GoToRoom),
        };
        let said = match words {
            "Switch" => format!("Switch to {}", room.name),
            "Go there" => format!("Go to {}", room.name),
            _ => format!("Join {}", room.name),
        };
        steady
            .watch(button_over(
                "card-join-voice",
                words,
                c.panel,
                t.radius.sm,
                t,
            ))
            .aria_label(SharedString::from(said))
            .flex_none()
            .px(px(10.0))
            .py(px(4.0))
            .text_size(px(t.size.small))
            .debug_selector(move || format!("{action:?}"))
            .on_click(move |click, window, cx| {
                if action != CardAction::JoinVoice || steady.meant(click) {
                    on(action, click, window, cx);
                }
            })
    });
    let words = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(place),
        )
        .children(room.detail.map(|detail| {
            div()
                .truncate()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(detail)
        }));
    div()
        .id("card-room")
        .role(Role::Group)
        .aria_label(SharedString::from(said))
        .debug_selector(|| "card-room".to_owned())
        .flex()
        .items_center()
        .gap(px(9.0))
        .pl(Theme::space(3))
        .pr(Theme::space(2))
        .py(Theme::space(2))
        .rounded(px(t.radius.lg))
        .bg(c.success.opacity(0.12))
        .child(icon(Icon::Voice, t.layout.icon, c.success))
        .child(words)
        .children(button)
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;

    use super::*;

    fn seat(user: UserId, share: Option<&str>) -> VoiceStateDto {
        let mut seat = serde_json::json!({ "user_id": user, "channel_id": ChannelId::new() });
        if let Some(kind) = share {
            seat["sharing"] = serde_json::json!({ "kind": kind, "since": "2026-12-23T14:00:00Z" });
        }
        serde_json::from_value(seat).expect("a seat")
    }

    fn room(seats: &[VoiceStateDto], person: UserId, viewer: UserId) -> Room {
        Room::new("lobby".into(), seats, person, viewer, None)
    }

    #[test]
    fn a_room_says_what_they_share_and_with_how_many() {
        let (ida, me) = (UserId::new(), UserId::new());
        let mut seats = vec![seat(ida, None)];
        let said = |seats: &[VoiceStateDto]| room(seats, ida, me).detail;
        assert_eq!(said(&seats), None, "alone");
        seats.push(seat(UserId::new(), None));
        assert_eq!(said(&seats).as_deref(), Some("With 1 other"));
        seats.push(seat(UserId::new(), Some("screen")));
        assert_eq!(said(&seats).as_deref(), Some("With 2 others"), "not theirs");
        seats[0] = seat(ida, Some("screen"));
        let screen = "Sharing a screen, with 2 others";
        assert_eq!(said(&seats).as_deref(), Some(screen));
        seats[0] = seat(ida, Some("window"));
        assert_eq!(said(&seats[..1]).as_deref(), Some("Sharing a window"));
        seats[0] = seat(ida, Some("hologram"));
        assert_eq!(said(&seats[..1]).as_deref(), Some("Sharing a screen"));
    }

    #[test]
    fn a_room_youre_in_too_says_so() {
        let (ida, me) = (UserId::new(), UserId::new());
        let mut seats = vec![seat(ida, None), seat(me, None)];
        let both = room(&seats, ida, me);
        assert_eq!(both.detail.as_deref(), Some("With you"));
        seats.push(seat(UserId::new(), None));
        let three = room(&seats, ida, me);
        assert_eq!(three.detail.as_deref(), Some("With you and 1 other"));
    }

    #[test]
    fn theres_a_way_in_where_you_may_join() {
        let (ida, me) = (UserId::new(), UserId::new());
        let seats = [seat(ida, None)];
        let door = |join| Room::new("lobby".into(), &seats, ida, me, join).door;
        assert_eq!(door(Some("Switch")), Some(Door::Join("Switch")));
        assert_eq!(door(None), None, "you're in it");
    }

    #[test]
    fn your_own_card_leads_back_to_your_room() {
        let me = UserId::new();
        let seats = [seat(me, None), seat(UserId::new(), None)];
        let mine = room(&seats, me, me);
        assert_eq!(mine.door, Some(Door::GoThere));
        assert_eq!(mine.detail.as_deref(), Some("With 1 other"));
    }
}
