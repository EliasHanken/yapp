//! Frames for some of those subscribed to a channel: certain people, or devices. Being
//! subscribed is asked as it's sent, so whoever lost the channel hears nothing more of it.

use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::{Audience, Conn, ConnId, Hub, Inner, PublishStats, deliver, encode};

impl Hub {
    /// [`Hub::publish_to`], to the connections of these `people` alone.
    pub fn publish_to_people(
        &self,
        channel: ChannelId,
        people: &[UserId],
        frame: &ServerFrame,
        audience: Audience,
    ) -> PublishStats {
        self.publish_to_some(frame, |inner| {
            let of = |user: &UserId| subscribed(inner, channel, *user, audience);
            people.iter().flat_map(of).collect()
        })
    }

    /// [`Hub::publish_to`], to the connections of these `devices` alone.
    pub fn publish_to_devices(
        &self,
        channel: ChannelId,
        devices: &[(UserId, SessionId)],
        frame: &ServerFrame,
        audience: Audience,
    ) -> PublishStats {
        self.publish_to_some(frame, |inner| on_devices(inner, channel, devices, audience))
    }

    /// [`Hub::publish_to`], where connections that negotiated `link_cards.youtube.v1` get
    /// `frame` and the others `older`, the same without cards for videos.
    pub fn publish_cards(
        &self,
        channel: ChannelId,
        frame: &ServerFrame,
        older: &ServerFrame,
        audience: Audience,
    ) {
        for (frame, knows_videos) in [(frame, true), (older, false)] {
            self.publish_to_some(frame, |inner| {
                let there = inner.by_channel.get(&channel).into_iter().flatten();
                let gets = |c: &Conn| audience.admits(c) && c.youtube_cards == knows_videos;
                there.filter(|(_, conn)| gets(conn)).collect()
            });
        }
    }

    /// [`Hub::publish_to_devices`], but only to those with room for it: a quarter of each
    /// connection's queue stays free for everything else, as a full one ends the connection.
    /// For a flow of frames that a device can do without, and ask for again.
    pub fn publish_if_room(
        &self,
        channel: ChannelId,
        devices: &[(UserId, SessionId)],
        frame: &ServerFrame,
        audience: Audience,
    ) {
        let Some(text) = encode(frame) else {
            return;
        };
        let keeps_free = self.queue_capacity / 4;
        for (_, conn) in on_devices(&self.read(), channel, devices, audience) {
            if conn.tx.capacity() >= keeps_free {
                // Full by now, or gone: whoever sends it something it needs finds out.
                let _ = conn.tx.try_send(text.clone());
            }
        }
    }

    fn publish_to_some(
        &self,
        frame: &ServerFrame,
        pick: impl FnOnce(&Inner) -> Vec<(&ConnId, &Conn)>,
    ) -> PublishStats {
        let Some(text) = encode(frame) else {
            return PublishStats::default();
        };
        let (stats, dead) = {
            let inner = self.read();
            deliver(pick(&inner).into_iter(), &text)
        };
        self.finish(stats, dead)
    }
}

/// Those of `devices`' connections that are subscribed to `channel` and that `audience` admits.
fn on_devices<'a>(
    inner: &'a Inner,
    channel: ChannelId,
    devices: &[(UserId, SessionId)],
    audience: Audience,
) -> Vec<(&'a ConnId, &'a Conn)> {
    let of = |(user, session): &(UserId, SessionId)| {
        let session = *session;
        subscribed(inner, channel, *user, audience)
            .filter(move |(id, _)| inner.conns.get(id).is_some_and(|e| e.session == session))
    };
    devices.iter().flat_map(of).collect()
}

/// `user`'s connections that are subscribed to `channel` and that `audience` admits.
fn subscribed(
    inner: &Inner,
    channel: ChannelId,
    user: UserId,
    audience: Audience,
) -> impl Iterator<Item = (&ConnId, &Conn)> {
    let there = inner.by_channel.get(&channel);
    let conns = inner.by_user.get(&user).into_iter().flatten();
    conns.filter(move |(id, conn)| {
        audience.admits(conn) && there.is_some_and(|there| there.contains_key(id))
    })
}
