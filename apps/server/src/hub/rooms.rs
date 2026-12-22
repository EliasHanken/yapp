//! Temporary rooms in the hub ([`crate::rooms`]): since when each has had nobody in
//! voice, and taking a channel that was deleted out of every connection.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::{Conn, ConnId, Hub, KillReason, REVOCATION_MEMORY, deliver, encode};

/// Since when each open room has had nobody in it; a room someone is in has when it was
/// last looked at.
#[derive(Default)]
pub(super) struct Rooms(HashMap<ChannelId, Instant>);

impl Rooms {
    /// Someone's seat in `channel` ended: if it's a room, its wait starts again.
    pub(super) fn left(&mut self, channel: ChannelId) {
        if let Some(since) = self.0.get_mut(&channel) {
            *since = Instant::now();
        }
    }
}

impl Hub {
    /// Whether anyone is in voice in `channel`.
    pub fn anyone_in_voice(&self, channel: ChannelId) -> bool {
        self.read().seats.anyone_in(channel)
    }

    /// Of the `open` rooms, those with nobody in voice for `wait`, as of `now`. A room
    /// seen here for the first time counts as empty from `now`.
    pub fn empty_rooms(&self, open: &[ChannelId], now: Instant, wait: Duration) -> Vec<ChannelId> {
        let mut inner = self.write();
        let inner = &mut *inner;
        let known: HashSet<ChannelId> = open.iter().copied().collect();
        inner.rooms.0.retain(|room, _| known.contains(room));
        let mut empty = Vec::new();
        for room in open {
            let since = inner.rooms.0.entry(*room).or_insert(now);
            if inner.seats.anyone_in(*room) {
                *since = now;
            } else if now.saturating_duration_since(*since) >= wait {
                empty.push(*room);
            }
        }
        empty
    }

    /// `channel` was deleted, which `readers` could see: whoever is in voice in it leaves,
    /// and no connection is subscribed to it any more. Those that negotiated
    /// `directory.v1` are told to refetch their channel list; others are closed to
    /// resync, as is one that read its list before this but registers after it.
    pub fn channel_gone(&self, channel: ChannelId, readers: &[UserId]) {
        let seated = self.read().seats.users_in(channel);
        for user in seated {
            self.leave_voice_in(user, channel);
        }
        let Some(frame) = encode(&ServerFrame::DirectoryChanged) else {
            return self.access_changed(readers);
        };
        let now = Instant::now();
        let mut inner = self.write();
        inner.rooms.0.remove(&channel);
        inner
            .access_changed
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        for id in inner.by_channel.remove(&channel).unwrap_or_default().keys() {
            if let Some(entry) = inner.conns.get_mut(id) {
                entry.channels.retain(|c| *c != channel);
            }
        }
        let mut told: Vec<(ConnId, Conn)> = Vec::new();
        for user in readers {
            inner.access_changed.insert(*user, now);
            for (id, conn) in inner.by_user.get(user).into_iter().flatten() {
                if conn.directory {
                    told.push((*id, conn.clone()));
                } else {
                    conn.kill.kill(KillReason::AccessChanged);
                }
            }
        }
        let (_, dead) = deliver(told.iter().map(|(id, conn)| (id, conn)), &frame);
        drop(inner);
        for id in dead {
            self.unregister(id);
        }
    }
}
