//! Friends by what they're up for: the voice rooms they're in, those who are here, and the
//! rest. A room shows only when it's in one of your workspaces and you can see it, which is
//! all this app is told of; where a friend is otherwise stays theirs. Who else is in it is
//! only a number.
//!
//! Join opens your microphone, so it's never pressed by accident
//! ([`crate::ui::steady::Steady`]). A wave is a silent hello: one press, and one press to
//! answer it.

use std::collections::HashSet;

use gpui::Context;
use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, ChannelMedium, Status, UserId, WorkspaceId};
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;

use super::{by_name, is_online};
use crate::blocking::shown_name;
use crate::dm_requests::and_list;
use crate::room_row::join_word;
use crate::shell::Shell;

/// How many are named on a card; more than one more than that are a number.
const NAMED: usize = 2;

/// A voice room friends of yours are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Together {
    pub room: ChannelId,
    pub name: String,
    pub workspace: String,
    /// Your friends there, by name.
    pub friends: Vec<UserDto>,
    /// You're there too, on this device or another.
    pub you: bool,
    /// How many are there besides. They're no friends of yours, so none is named.
    pub others: usize,
    /// What the button that takes you there says; none when you're there or may not go.
    pub join: Option<&'static str>,
}

impl Together {
    fn names(&self) -> Vec<&str> {
        let you = self.you.then_some("You");
        you.into_iter()
            .chain(self.friends.iter().map(shown_name))
            .collect()
    }

    /// "Maya, Tom and 2 more".
    pub fn words(&self) -> String {
        let mut names = self.names();
        if self.others == 0 && names.len() <= NAMED + 1 {
            return and_list(names);
        }
        let more = names.len().saturating_sub(NAMED) + self.others;
        names.truncate(NAMED);
        let more = format!("{more} more");
        names.push(&more);
        and_list(names)
    }

    /// The same with every friend by name: "Maya, Per, Tom and 1 other".
    pub fn says(&self) -> String {
        let mut names = self.names();
        let others = match self.others {
            0 => return and_list(names),
            1 => "1 other".to_owned(),
            n => format!("{n} others"),
        };
        names.push(&others);
        and_list(names)
    }
}

/// Your friends who are in no room, as the Online tab lists them.
pub(crate) struct UpFor {
    /// Those who are here, by name. Whoever waves at you comes first, from a room too: they
    /// can be answered.
    pub here: Vec<UserDto>,
    pub away: Vec<UserDto>,
}

/// Sort `lists`' friends by what they're up for.
pub(crate) fn sorted(
    lists: &FriendsResponse,
    rooms: &[Together],
    status_of: impl Fn(UserId) -> Status,
    waving: impl Fn(UserId) -> bool,
) -> UpFor {
    let in_a_room = |user: UserId| room_of(rooms, user).is_some();
    let all = by_names(lists);
    let left = all.into_iter().filter(|u| waving(u.id) || !in_a_room(u.id));
    let (mut here, away): (Vec<_>, Vec<_>) =
        left.partition(|u| waving(u.id) || is_online(status_of(u.id)));
    here.sort_by_key(|u| !waving(u.id));
    UpFor { here, away }
}

/// All of `lists`' friends, by name.
pub(crate) fn by_names(lists: &FriendsResponse) -> Vec<UserDto> {
    let mut all: Vec<UserDto> = lists.friends.iter().map(|f| f.user.clone()).collect();
    all.sort_by(by_name);
    all
}

/// The one of `rooms` that the friend `user` is in.
pub(crate) fn room_of(rooms: &[Together], user: UserId) -> Option<&Together> {
    (rooms.iter()).find(|there| there.friends.iter().any(|friend| friend.id == user))
}

/// Whether `typed` is in how `user` shows, or in their username.
pub(crate) fn is_called(user: &UserDto, typed: &str) -> bool {
    let typed = typed.trim().trim_start_matches('@').to_lowercase();
    shown_name(user).to_lowercase().contains(&typed)
        || user.username.to_lowercase().contains(&typed)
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

fn is_voice(channel: &ChannelSummary) -> bool {
    channel.medium == ChannelMedium::Voice
}

impl Shell {
    /// The workspaces with a voice room that a friend of yours is in, by what this device was
    /// told already.
    pub(crate) fn where_friends_talk(&self) -> HashSet<WorkspaceId> {
        let friends = &self.friend_lists.friends;
        if friends.is_empty() || !self.client.voice_known() {
            return HashSet::new();
        }
        let friends: HashSet<UserId> = friends.iter().map(|f| f.user.id).collect();
        let is_there = |room: &ChannelSummary| {
            let seats = self.client.voice_in(room.id);
            seats.iter().any(|seat| friends.contains(&seat.user_id))
        };
        let talks = |w: &&WorkspaceView| w.channels.iter().any(|c| is_voice(c) && is_there(c));
        self.workspaces.iter().filter(talks).map(|w| w.id).collect()
    }

    /// The voice rooms you can see that friends of yours are in, in your workspaces' order:
    /// a room stays where it is while people come and go.
    pub(crate) fn friends_in_rooms(&self) -> Vec<Together> {
        if !self.client.voice_known() {
            return Vec::new();
        }
        let (me, mine) = (self.client.user_id(), self.client.my_voice_channel());
        let rooms = self.workspaces.iter().flat_map(|workspace| {
            let rooms = workspace.channels.iter().filter(|room| is_voice(room));
            rooms.map(move |room| (workspace, room))
        });
        let found = rooms.filter_map(|(workspace, room)| {
            let seats = self.client.voice_in(room.id);
            let is_there = |user: UserId| seats.iter().any(|seat| seat.user_id == user);
            let friends = self.friend_lists.friends.iter().map(|f| &f.user);
            let mut friends: Vec<UserDto> = friends.filter(|u| is_there(u.id)).cloned().collect();
            if friends.is_empty() {
                return None;
            }
            friends.sort_by(by_name);
            let you = is_there(me);
            Some(Together {
                room: room.id,
                name: room.name.clone(),
                workspace: workspace.name.clone(),
                others: seats.len().saturating_sub(friends.len() + usize::from(you)),
                friends,
                you,
                join: self.joinable(room.id).then(|| join_word(room.id, mine)),
            })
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

    /// Where you stand with waves with `user`, if they're a friend you may wave at now, as on
    /// the Friends page: not at who's in a room, where you can join them, and one more waits
    /// until they answer.
    pub(crate) fn wave_to_offer(&self, user: UserId) -> Option<Wave> {
        let client = &self.client;
        let friend = (self.friend_lists.friends.iter()).any(|f| f.user.id == user);
        let wave = client.wave_with(user);
        let may = match wave {
            Wave::Theirs => true,
            Wave::Yours => false,
            Wave::None => client.voice_channel_of(user).is_none(),
        };
        (friend && may && client.server_has_waves() && may_wave(client.status_of(user), wave))
            .then_some(wave)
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

#[cfg(test)]
mod tests {
    use super::super::tests::person;
    use super::*;

    fn room(friends: &[&str], you: bool, others: usize) -> Together {
        Together {
            room: ChannelId::new(),
            name: "lounge".into(),
            workspace: "Home".into(),
            friends: friends.iter().map(|name| person(name)).collect(),
            you,
            others,
            join: None,
        }
    }

    #[test]
    fn a_card_names_two_and_counts_the_rest() {
        let words = |friends: &[&str], you, others| room(friends, you, others).words();
        assert_eq!(words(&["Leo"], false, 0), "Leo");
        assert_eq!(
            words(&["Leo", "Vera", "Finn"], false, 0),
            "Leo, Vera and Finn"
        );
        let four = ["Maya", "Tom", "Per", "Rut"];
        assert_eq!(words(&four, false, 0), "Maya, Tom and 2 more");
        assert_eq!(words(&["Maya"], false, 3), "Maya and 3 more");
        assert_eq!(words(&["Maya"], true, 0), "You and Maya");
        assert_eq!(words(&four, true, 1), "You, Maya and 4 more");
        assert_eq!(room(&four, false, 0).says(), "Maya, Tom, Per and Rut");
        assert_eq!(room(&["Maya"], true, 1).says(), "You, Maya and 1 other");
    }

    #[test]
    fn a_friend_is_found_by_either_name_in_any_case() {
        let mut ada = person("Ada");
        ada.username = "lovelace".into();
        for typed in ["ad", "ADA", " love", "@Lovelace"] {
            assert!(is_called(&ada, typed), "{typed}");
        }
        assert!(!is_called(&ada, "mira"));
    }
}
