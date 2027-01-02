//! The two lines for whoever is new to YAPP: how to talk, and how to find your way. They stand on
//! a community's welcome page.

use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, WorkspaceId};

use super::{About, line};
use crate::dm_requests::and_list;
use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::keycap::keycap;
use crate::ui::shortcut;

/// A voice room: which, and what it's called.
pub(crate) type Room = (ChannelId, String);

pub(crate) fn rooms_of(community: &WorkspaceView) -> Vec<Room> {
    let channels = community.channels.iter();
    let rooms = channels.filter(|c| c.medium == ChannelMedium::Voice);
    rooms.map(|c| (c.id, c.name.clone())).collect()
}

/// How to talk in a community now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Talk {
    /// These people are in this room.
    Join(Room, Vec<String>),
    /// The first room; whether nobody is in any.
    Go(Room, bool),
    /// There's none, and you may start one.
    Start,
}

/// Where to talk in `community`, of whose `rooms` those you may join count: where most people
/// are, else the first. None if you can't do anything about it.
pub(crate) fn talk(client: &ClientHandle, community: WorkspaceId, rooms: &[Room]) -> Option<Talk> {
    let me = client.user_id();
    let mut open = Vec::new();
    for room in rooms {
        if client.may_use(room.0, ChannelUse::Join) {
            let others = client.voice_in(room.0).into_iter().map(|seat| seat.user_id);
            let others: Vec<_> = others.filter(|user| *user != me).collect();
            open.push((room, others));
        }
    }
    let Some(first) = open.first().map(|(room, _)| (*room).clone()) else {
        return client.may_start_rooms(community).then_some(Talk::Start);
    };
    // The first of those with as many.
    let fullest = open
        .into_iter()
        .rev()
        .max_by_key(|(_, others)| others.len());
    Some(match fullest {
        Some((room, others)) if client.voice_known() && !others.is_empty() => {
            let name = |user| crate::calls::person_name(client.known_user(user).as_ref());
            Talk::Join(room.clone(), others.into_iter().map(name).collect())
        }
        _ => Talk::Go(
            first,
            client.voice_known() && client.my_voice_channel().is_none(),
        ),
    })
}

impl Talk {
    /// Where its button goes; none yet if it starts one.
    pub(crate) fn room(&self) -> Option<ChannelId> {
        match self {
            Talk::Join((id, _), _) | Talk::Go((id, _), _) => Some(*id),
            Talk::Start => None,
        }
    }

    pub(super) fn words(&self) -> String {
        match self {
            Talk::Join((_, room), people) => {
                let are = if people.len() == 1 { "is" } else { "are" };
                let who = match people.as_slice() {
                    [one, two, rest @ ..] if rest.len() > 1 => {
                        format!("{one}, {two} and {} others", rest.len())
                    }
                    all => and_list(all.iter().map(String::as_str).collect()),
                };
                format!("{who} {are} in {room}.")
            }
            Talk::Go((_, room), true) => {
                format!("Voice rooms are in the list, like {room}. Nobody is in one now.")
            }
            Talk::Go((_, room), false) => format!("Voice rooms are in the list, like {room}."),
            Talk::Start => "Start a voice room, and whoever is here can join you.".to_owned(),
        }
    }

    pub(crate) fn button(&self, t: &Theme) -> Stateful<Div> {
        let button = |words: &'static str| {
            secondary_button("first-day-talk", words, t).debug_selector(|| "first-day-talk".into())
        };
        match self {
            Talk::Join((_, room), _) | Talk::Go((_, room), _) => {
                button("Go there").aria_label(format!("Go to {room}"))
            }
            Talk::Start => button("Start a voice room"),
        }
    }

    pub(crate) fn line(&self, button: Stateful<Div>, t: &Theme) -> AnyElement {
        line(Icon::Voice, "Talk", self.words(), button, t)
    }
}

pub(crate) fn search_button(t: &Theme) -> Stateful<Div> {
    secondary_button("first-day-search", "Search", t).debug_selector(|| "first-day-search".into())
}

pub(crate) fn find_your_way(search: Stateful<Div>, t: &Theme) -> AnyElement {
    const THEN: &str = "and type a person, a channel or what you want to do.";
    let keys = crate::keys::SEARCH.shown();
    // Word by word, so that it goes on beside the key where it takes two lines.
    let drawn = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(3.5))
        .child("Press")
        .child(keycap(keys, t))
        .children(THEN.split(' '));
    let about = About {
        drawn: drawn.into_any_element(),
        spoken: format!("Press {} {THEN}", shortcut::spoken(keys)).into(),
    };
    line(Icon::Search, "Find your way", about, search, t)
}
