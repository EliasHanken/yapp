//! Friends by what they're up for: those in a voice room you may drop in on, then those
//! around, then the rest. A room shows only when it's in one of your workspaces and you can
//! see it, which is all this app is told of; where a friend is otherwise stays theirs.
//!
//! Drop in opens your microphone, so it's never pressed by accident
//! ([`crate::ui::steady::Steady`]). A wave is a silent hello: one press, and one press to
//! answer it.

use std::collections::HashMap;

use gpui::Context;
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, Status, UserId};
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;

use super::{by_name, is_online};
use crate::blocking::shown_name;
use crate::room_row::all_of;
use crate::shell::Shell;

/// The voice room a friend is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InRoom {
    pub room: ChannelId,
    pub name: String,
    /// Who else is there, by the name shown.
    pub with: Vec<String>,
    /// What the button that takes you there says; none when you're there.
    pub join: Option<&'static str>,
}

impl InRoom {
    /// "In lounge with Ida and Ola".
    pub fn line(&self) -> String {
        match self.with.as_slice() {
            [] => format!("In {}", self.name),
            with => format!("In {} with {}", self.name, all_of(with)),
        }
    }
}

/// Your friends, each by name.
pub(crate) struct UpFor {
    pub in_a_room: Vec<UserDto>,
    pub around: Vec<UserDto>,
    pub away: Vec<UserDto>,
}

/// Sort `lists`' friends by what they're up for.
pub(crate) fn sorted(
    lists: &FriendsResponse,
    rooms: &HashMap<UserId, InRoom>,
    status_of: impl Fn(UserId) -> Status,
) -> UpFor {
    let mut all: Vec<UserDto> = lists.friends.iter().map(|f| f.user.clone()).collect();
    all.sort_by(by_name);
    let (in_a_room, rest): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|u| rooms.contains_key(&u.id));
    let (around, away) = rest.into_iter().partition(|u| is_online(status_of(u.id)));
    UpFor {
        in_a_room,
        around,
        away,
    }
}

/// Whether to offer waving at someone who shows as `status` where you stand at `wave`:
/// always to answer, else only while they're here and take hellos.
pub(crate) fn may_wave(status: Status, wave: Wave) -> bool {
    match wave {
        Wave::Theirs => true,
        Wave::None | Wave::Yours => matches!(status, Status::Online | Status::Idle),
    }
}

/// What the button that waves says.
pub(crate) fn wave_word(wave: Wave) -> &'static str {
    match wave {
        Wave::None => "Wave",
        Wave::Yours => "Waved",
        Wave::Theirs => "Wave back",
    }
}

/// What a screen reader says for it, naming the person.
pub(crate) fn wave_label(wave: Wave, name: &str) -> String {
    match wave {
        Wave::None => format!("Wave at {name}"),
        Wave::Yours => format!("You waved at {name}"),
        Wave::Theirs => format!("{name} waves at you, wave back"),
    }
}

impl Shell {
    /// Which of your friends are in a voice room you can see, and with whom.
    pub(crate) fn friends_in_rooms(&self) -> HashMap<UserId, InRoom> {
        let me = self.client.user_id();
        let friends = self.friend_lists.friends.iter();
        let found = friends.filter_map(|friend| {
            let (room, name) = self.voice_room_of(friend.user.id)?;
            let seats = self.client.voice_in(room);
            let mut with: Vec<String> = (seats.iter())
                .filter(|seat| seat.user_id != friend.user.id && seat.user_id != me)
                .filter_map(|seat| self.client.known_user(seat.user_id))
                .map(|user| shown_name(&user).to_owned())
                .collect();
            if seats.iter().any(|seat| seat.user_id == me) {
                with.insert(0, "you".to_owned());
            }
            let join = self.joinable(room).then(|| {
                match self.client.my_voice_channel() {
                    // In it on another device of yours.
                    Some(mine) if mine == room => "Join here",
                    Some(_) => "Switch",
                    None => "Drop in",
                }
            });
            let there = InRoom {
                room,
                name,
                with,
                join,
            };
            Some((friend.user.id, there))
        });
        found.collect()
    }

    /// Someone came to a voice room or left one: the open Friends page follows.
    pub(crate) fn friends_moved(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.friends {
            let rooms = self.friends_in_rooms();
            open.page.update(cx, |page, cx| page.set_rooms(rooms, cx));
        }
    }

    /// Wave at the friend `user`, or answer theirs.
    pub(crate) fn wave_at(&mut self, user: UserId, cx: &mut Context<Self>) {
        // It rests until they answer.
        if self.client.wave_with(user) == Wave::Yours {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.wave(user).await });
        cx.spawn(async move |this, cx| {
            let done = match job.await {
                Ok(done) => done,
                Err(e) => Err(yapp_client_core::ClientError::Network(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = done {
                    let why = super::why(&e, &this.client);
                    let said = format!("Couldn't wave at {}: {why}", this.friend_name(user));
                    this.show_toast(said, None, cx);
                }
                this.waves_changed(cx);
            });
        })
        .detach();
    }

    /// `from` waves at you: said quietly, without a sound or a notification. It waits
    /// beside their name in the sidebar and on the Friends page, so it's never put over an
    /// Undo you may be reaching for.
    pub(crate) fn waved(&mut self, from: UserId, answers: bool, cx: &mut Context<Self>) {
        let undo_showing = (self.toasts.showing()).is_some_and(|(_, undoable)| undoable);
        if !undo_showing {
            let name = self.friend_name(from);
            let said = match answers {
                true => format!("{name} waves back"),
                false => format!("{name} waves at you"),
            };
            self.show_toast(said, None, cx);
        }
        self.waves_changed(cx);
    }

    fn waves_changed(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.friends {
            open.page.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn friend_name(&self, user: UserId) -> String {
        let mut friends = self.friend_lists.friends.iter();
        match friends.find(|f| f.user.id == user) {
            Some(friend) => shown_name(&friend.user).to_owned(),
            None => crate::calls::person_name(self.client.known_user(user).as_ref()),
        }
    }
}
