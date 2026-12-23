//! Who may be in each private voice room, so a drag or Move to… can say beforehand that
//! a room isn't someone's. Fetched when one of those starts, and forgotten when channels
//! or people change. A public room is everyone's.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use yapp_domain::{ChannelId, ChannelKind, UserId};

use crate::shell::Shell;

/// `None` while a room's people are on their way.
#[derive(Default)]
pub(crate) struct RoomMembers(HashMap<ChannelId, Option<HashSet<UserId>>>);

impl RoomMembers {
    pub(crate) fn forget(&mut self) {
        self.0.clear();
    }

    /// Whether `user` is one of private `room`'s people, if that's here.
    fn has(&self, room: ChannelId, user: UserId) -> Option<bool> {
        let people = self.0.get(&room)?.as_ref()?;
        Some(people.contains(&user))
    }

    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, room: ChannelId, people: &[UserId]) {
        self.0.insert(room, Some(people.iter().copied().collect()));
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
        for room in rooms {
            if self.room_members.0.contains_key(&room) {
                continue;
            }
            self.room_members.0.insert(room, None);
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
                    match people {
                        Some(people) => this.room_members.0.insert(room, Some(people)),
                        None => this.room_members.0.remove(&room),
                    };
                    cx.notify();
                });
            })
            .detach();
        }
    }
}
