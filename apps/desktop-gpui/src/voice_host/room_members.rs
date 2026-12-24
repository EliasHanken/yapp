//! Who may be in each private voice room, so a drag or Move to… can say beforehand that
//! a room isn't someone's. Fetched when one of those starts, and again after channels or
//! people changed: at once if one of those goes on, with what was known until then. A public
//! room is everyone's.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use yapp_domain::{ChannelId, ChannelKind, UserId};

use crate::shell::Shell;

#[derive(Default)]
pub(crate) struct RoomMembers {
    people: HashMap<ChannelId, HashSet<UserId>>,
    /// The rooms asked about since anything changed.
    asked: HashSet<ChannelId>,
    /// Counts the changes, so an answer from before one is dropped.
    changes: u64,
}

impl RoomMembers {
    /// Who may be in them may have changed. Returns the rooms that were asked about.
    fn may_be_old(&mut self) -> HashSet<ChannelId> {
        self.changes += 1;
        std::mem::take(&mut self.asked)
    }

    /// Whether `user` is one of private `room`'s people, if that's here.
    fn has(&self, room: ChannelId, user: UserId) -> Option<bool> {
        Some(self.people.get(&room)?.contains(&user))
    }

    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, room: ChannelId, people: &[UserId]) {
        self.asked.insert(room);
        self.people.insert(room, people.iter().copied().collect());
    }
}

impl Shell {
    /// Whether `user` can see the voice room `room`, if that's known.
    pub(super) fn may_see_room(
        &self,
        room: ChannelId,
        kind: ChannelKind,
        user: UserId,
    ) -> Option<bool> {
        match kind {
            // You see every room listed.
            _ if user == self.client.user_id() => Some(true),
            ChannelKind::Public => Some(true),
            ChannelKind::Private | ChannelKind::Unknown => self.room_members.has(room, user),
        }
    }

    /// Fetch the people of `rooms`, private ones, that aren't here or on their way.
    pub(super) fn load_room_members(
        &mut self,
        rooms: impl IntoIterator<Item = ChannelId>,
        cx: &mut Context<Self>,
    ) {
        let change = self.room_members.changes;
        for room in rooms {
            if !self.room_members.asked.insert(room) {
                continue;
            }
            let client = self.client.clone();
            let job = self
                .rt
                .spawn(async move { client.channel_members(room).await });
            cx.spawn(async move |this, cx| {
                let people = match job.await {
                    Ok(Ok(people)) => Some(people.into_iter().map(|p| p.id).collect()),
                    // Unknown then: the server still answers whether they can join.
                    _ => None,
                };
                let _ = this.update(cx, |this, cx| {
                    let known = &mut this.room_members;
                    if change != known.changes {
                        return;
                    }
                    match people {
                        Some(people) => drop(known.people.insert(room, people)),
                        None => {
                            known.people.remove(&room);
                            known.asked.remove(&room);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Who may be in the rooms may have changed: ask again now if it's being read.
    pub(crate) fn room_members_may_be_old(&mut self, cx: &mut Context<Self>) {
        let asked = self.room_members.may_be_old();
        if self.person_dragging.is_some() || self.person_menu.target().is_some() {
            self.load_room_members(asked, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_known_of_a_room_holds_until_its_asked_again() {
        let (office, kim) = (ChannelId::new(), UserId::new());
        let mut rooms = RoomMembers::default();
        assert_eq!(rooms.has(office, kim), None);
        rooms.arrived_for_tests(office, &[kim]);
        assert_eq!(
            rooms.may_be_old(),
            HashSet::from([office]),
            "to ask of again"
        );
        assert_eq!(rooms.has(office, kim), Some(true));
        assert!(rooms.asked.is_empty() && rooms.may_be_old().is_empty());
    }
}
