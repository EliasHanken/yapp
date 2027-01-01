//! Temporary rooms in the hub ([`crate::rooms`]): since when each has had nobody in
//! voice, and taking a channel out of every connection when it was deleted, or out of one
//! person's when they're kept out of it ([`crate::channel_bans`]).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::PlaceEnded;
use yapp_protocol::gateway::ServerFrame;

use super::{
    Conn, ConnId, EncodedFrame, Hub, Inner, KillReason, REVOCATION_MEMORY, deliver, encode,
};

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

    /// `user` can't read `channel` any more, though it's still there: they leave its call
    /// and a game there, a bot stops playing,
    /// and none of their connections is subscribed to it any more. Told as in
    /// [`Self::channel_gone`]; a grant from before this doesn't bring it back
    /// ([`Self::access_grew`]).
    pub fn channel_lost(&self, user: UserId, channel: ChannelId) {
        self.channels_lost(&[user], &[channel]);
    }

    /// [`Self::channel_lost`] for all of `users` and each of `channels`, told once.
    pub fn channels_lost(&self, users: &[UserId], channels: &[ChannelId]) {
        for user in users {
            for channel in channels {
                self.leave_voice_in(*user, *channel);
            }
        }
        self.leave_games_in(users, channels);
        self.end_places(|who| {
            let lost = users.contains(&who.bot) && channels.contains(&who.room);
            lost.then_some(PlaceEnded::NotAllowed)
        });
        let Some(frame) = encode(&ServerFrame::DirectoryChanged) else {
            return self.access_changed(users);
        };
        self.access_moved(users, Some(channels));
        let now = Instant::now();
        let mut guard = self.write();
        let inner = &mut *guard;
        (inner.access_lost).retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        // While they're still subscribed, so that they hear of it too.
        let mut unreached = Vec::new();
        inner.agent_doings_lost(users, channels, &mut unreached);
        for user in users {
            inner.access_lost.insert(*user, now);
            for id in inner.by_user.get(user).into_iter().flat_map(|c| c.keys()) {
                for channel in channels {
                    if let Some(subscribed) = inner.by_channel.get_mut(channel) {
                        subscribed.remove(id);
                    }
                }
                if let Some(entry) = inner.conns.get_mut(id) {
                    entry.channels.retain(|c| !channels.contains(c));
                }
            }
        }
        let dead = resync(inner, users, now, &frame);
        drop(guard);
        self.forget(unreached);
        self.forget(dead);
    }

    /// `channel` was deleted, which `readers` could see: whoever is in voice or at a game in it leaves,
    /// a bot stops playing there, and no connection is subscribed to it any more. Those that negotiated
    /// `directory.v1` are told to refetch their channel list; others are closed to
    /// resync, as is one that read its list before this but registers after it.
    pub fn channel_gone(&self, channel: ChannelId, readers: &[UserId]) {
        let seated = self.read().seats.users_in(channel);
        for user in seated {
            self.leave_voice_in(user, channel);
        }
        self.end_games_in(channel);
        self.end_places(|who| (who.room == channel).then_some(PlaceEnded::NotAllowed));
        let Some(frame) = encode(&ServerFrame::DirectoryChanged) else {
            return self.access_changed(readers);
        };
        let now = Instant::now();
        let mut guard = self.write();
        let inner = &mut *guard;
        inner.rooms.0.remove(&channel);
        let mut unreached = Vec::new();
        inner.agent_doings_gone_with(channel, &mut unreached);
        for id in inner.by_channel.remove(&channel).unwrap_or_default().keys() {
            if let Some(entry) = inner.conns.get_mut(id) {
                entry.channels.retain(|c| *c != channel);
            }
        }
        let dead = resync(inner, readers, now, &frame);
        drop(guard);
        self.forget(unreached);
        self.forget(dead);
    }

    fn forget(&self, dead: Vec<ConnId>) {
        for id in dead {
            self.unregister(id);
        }
    }
}

/// `users`' lists of channels got shorter: their connections that negotiated
/// `directory.v1` are told to refetch, others are closed to resync, as is one that read
/// its list before `now` but registers after it. Returns the connections that are gone.
fn resync(inner: &mut Inner, users: &[UserId], now: Instant, frame: &EncodedFrame) -> Vec<ConnId> {
    (inner.access_changed).retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
    let mut told: Vec<(ConnId, Conn)> = Vec::new();
    for user in users {
        inner.access_changed.insert(*user, now);
        for (id, conn) in inner.by_user.get(user).into_iter().flatten() {
            if conn.directory {
                told.push((*id, conn.clone()));
            } else {
                conn.kill.kill(KillReason::AccessChanged);
            }
        }
    }
    deliver(told.iter().map(|(id, conn)| (id, conn)), frame).1
}
