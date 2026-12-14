//! Calls ringing you (M2a slice 8, ADR-0013). Someone joining a direct or group
//! conversation's voice room with no call going on starts its call, which rings everyone
//! else in it on every device. Held in memory only, like voice: unknown while
//! disconnected; a reconnect brings the server's list afresh.
//!
//! Answering is joining the call ([`ClientHandle::join_voice`] with the conversation),
//! which moves you out of any other voice room. Who is in a call is
//! [`ClientHandle::voice_in`], and the call itself is the usual one
//! ([`ClientHandle::voice_here`], [`ClientHandle::call_state`]).

use std::collections::HashMap;
use std::sync::Mutex;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::{RingDto, RingEnd};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

/// A call ringing you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IncomingCall {
    /// The conversation it's in.
    pub channel: ChannelId,
    /// Who started it.
    pub from: UserId,
    pub since: OffsetDateTime,
}

impl From<RingDto> for IncomingCall {
    fn from(r: RingDto) -> Self {
        IncomingCall {
            channel: r.channel_id,
            from: r.from,
            since: r.since,
        }
    }
}

impl ClientHandle {
    /// The calls ringing you now, oldest first. [`ClientEvent::RingChanged`] says when
    /// this changes.
    pub fn incoming_calls(&self) -> Vec<IncomingCall> {
        self.shared.rings.all()
    }

    /// Stop the call in `channel` ringing you, on all your devices. It stops here at
    /// once; the others hear from the server.
    pub async fn decline_call(&self, channel: ChannelId) -> Result<(), ClientError> {
        if self.shared.rings.remove(channel) {
            ended(&self.shared, channel, RingEnd::Declined);
        }
        self.shared.api.decline_call(channel).await?;
        Ok(())
    }
}

/// Tell the app `channel` rings you now.
fn rung(sh: &Shared, channel: ChannelId) {
    let _ = sh.events.send(ClientEvent::RingChanged {
        channel_id: channel,
        ended: None,
    });
}

/// Tell the app `channel` stopped ringing you, and why.
fn ended(sh: &Shared, channel: ChannelId, reason: RingEnd) {
    let _ = sh.events.send(ClientEvent::RingChanged {
        channel_id: channel,
        ended: Some(reason),
    });
}

/// The server's list of rings (`call.rings`) replaces ours.
pub(crate) fn replace(sh: &Shared, rings: Vec<RingDto>) {
    let (added, gone) = sh.rings.replace(rings.into_iter().map(Into::into));
    for channel in added {
        rung(sh, channel);
    }
    for channel in gone {
        ended(sh, channel, RingEnd::Unknown);
    }
}

/// A call started ringing you (`call.ringing`).
pub(crate) fn ringing(sh: &Shared, ring: RingDto) {
    sh.rings.insert(ring.into());
    rung(sh, ring.channel_id);
}

/// A call stopped ringing you (`call.ring_ended`).
pub(crate) fn stopped(sh: &Shared, channel: ChannelId, reason: RingEnd) {
    if sh.rings.remove(channel) {
        ended(sh, channel, reason);
    }
}

/// Disconnected: whether anything rings is unknown until the next list.
pub(crate) fn forget(sh: &Shared) {
    for channel in sh.rings.clear() {
        ended(sh, channel, RingEnd::Unknown);
    }
}

#[derive(Default)]
pub(crate) struct Rings {
    by_channel: Mutex<HashMap<ChannelId, IncomingCall>>,
}

impl Rings {
    fn all(&self) -> Vec<IncomingCall> {
        let mut all: Vec<IncomingCall> = self.lock().values().copied().collect();
        all.sort_by_key(|r| (r.since, r.channel));
        all
    }

    fn insert(&self, ring: IncomingCall) {
        self.lock().insert(ring.channel, ring);
    }

    /// Returns whether it was ringing.
    fn remove(&self, channel: ChannelId) -> bool {
        self.lock().remove(&channel).is_some()
    }

    /// Returns the channels that started ringing, and those that stopped.
    fn replace(
        &self,
        rings: impl Iterator<Item = IncomingCall>,
    ) -> (Vec<ChannelId>, Vec<ChannelId>) {
        let new: HashMap<ChannelId, IncomingCall> = rings.map(|r| (r.channel, r)).collect();
        let mut held = self.lock();
        let added = new.keys().filter(|c| !held.contains_key(c)).copied();
        let added: Vec<ChannelId> = added.collect();
        let gone: Vec<ChannelId> = held
            .keys()
            .filter(|c| !new.contains_key(c))
            .copied()
            .collect();
        *held = new;
        (added, gone)
    }

    /// Returns the channels that were ringing.
    fn clear(&self) -> Vec<ChannelId> {
        self.lock().drain().map(|(c, _)| c).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ChannelId, IncomingCall>> {
        self.by_channel.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(channel: ChannelId, secs: i64) -> IncomingCall {
        IncomingCall {
            channel,
            from: UserId::new(),
            since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(secs),
        }
    }

    #[test]
    fn a_fresh_list_says_what_started_and_what_stopped() {
        let (a, b, c) = (ChannelId::new(), ChannelId::new(), ChannelId::new());
        let rings = Rings::default();
        rings.insert(ring(a, 2));
        rings.insert(ring(b, 1));
        assert_eq!(
            rings.all().iter().map(|r| r.channel).collect::<Vec<_>>(),
            vec![b, a],
            "oldest first"
        );
        let (added, gone) = rings.replace([ring(b, 1), ring(c, 3)].into_iter());
        assert_eq!((added, gone), (vec![c], vec![a]));
        assert!(rings.remove(b));
        assert!(!rings.remove(b), "already gone");
        assert_eq!(rings.clear(), vec![c]);
    }
}
