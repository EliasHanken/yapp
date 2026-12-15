//! Who declined a call you're in (M2a slice 8, ADR-0013). When someone a conversation's
//! call rang declines it, the server tells the people in the call (`call.declined`), so
//! the caller's app can say "Bob declined". Held in memory per call, in the order they
//! declined, only while you're in it: it goes when you leave (someone joining later
//! isn't told either), when the call ends, and when the connection drops, since the
//! server doesn't repeat it.

use std::collections::HashMap;
use std::sync::Mutex;

use yapp_domain::{ChannelId, UserId};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

impl ClientHandle {
    /// Who declined the call you're in in `channel` (a direct or group conversation),
    /// first to decline first; not people you've blocked. Known only while you're in
    /// the call (you're told as it happens); [`ClientEvent::DeclinesChanged`] says when
    /// this changes.
    pub fn declined_in(&self, channel: ChannelId) -> Vec<UserId> {
        let sh = &self.shared;
        let mut people = sh.declines.of(channel);
        people.retain(|u| !sh.blocks.contains(*u));
        people
    }
}

/// `user` declined the call in `channel` (`call.declined`).
pub(crate) fn declined(sh: &Shared, channel: ChannelId, user: UserId) {
    if sh.declines.add(channel, user) {
        changed(sh, channel);
    }
}

/// Who is in voice changed: who declined a call you're no longer in (you left, or it
/// ended) goes.
pub(crate) fn recheck(sh: &Shared) {
    let mine = sh.voice.of(sh.user.id).map(|seat| seat.channel_id);
    for channel in sh.declines.channels() {
        if Some(channel) != mine && sh.declines.clear(channel) {
            changed(sh, channel);
        }
    }
}

/// Disconnected: declines aren't sent again, and the calls may end meanwhile.
pub(crate) fn forget(sh: &Shared) {
    for channel in sh.declines.channels() {
        if sh.declines.clear(channel) {
            changed(sh, channel);
        }
    }
}

fn changed(sh: &Shared, channel: ChannelId) {
    let _ = sh.events.send(ClientEvent::DeclinesChanged {
        channel_id: channel,
    });
}

#[derive(Default)]
pub(crate) struct Declines {
    by_channel: Mutex<HashMap<ChannelId, Vec<UserId>>>,
}

impl Declines {
    fn of(&self, channel: ChannelId) -> Vec<UserId> {
        self.lock().get(&channel).cloned().unwrap_or_default()
    }

    /// Returns whether it's news.
    fn add(&self, channel: ChannelId, user: UserId) -> bool {
        let mut held = self.lock();
        let who = held.entry(channel).or_default();
        if who.contains(&user) {
            return false;
        }
        who.push(user);
        true
    }

    fn channels(&self) -> Vec<ChannelId> {
        self.lock().keys().copied().collect()
    }

    /// Returns whether anyone had declined there.
    fn clear(&self, channel: ChannelId) -> bool {
        self.lock().remove(&channel).is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ChannelId, Vec<UserId>>> {
        self.by_channel.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declines_are_kept_in_order_once_each_per_call() {
        let (a, b) = (ChannelId::new(), ChannelId::new());
        let (bob, carol) = (
            UserId::from_uuid(uuid::Uuid::from_u128(2)),
            UserId::from_uuid(uuid::Uuid::from_u128(3)),
        );
        let declines = Declines::default();
        assert!(declines.add(a, carol));
        assert!(declines.add(a, bob));
        assert!(!declines.add(a, carol), "already known");
        assert!(declines.add(b, bob));
        assert_eq!(declines.of(a), vec![carol, bob]);
        assert!(declines.clear(a));
        assert!(!declines.clear(a));
        assert!(declines.of(a).is_empty());
        assert_eq!(declines.of(b), vec![bob], "another call keeps its own");
    }
}
