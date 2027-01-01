//! Typing indicators (`typing.v1`): tell the server while you type, at most once per
//! [`SEND_EVERY`] per channel, and keep who else is typing where. Someone shows for
//! [`SHOWN_FOR`] after the last word from the server, or until their message arrives.
//! Nothing here outlives the connection.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};

use crate::client::{ClientEvent, ClientHandle};
use crate::error::Result;

/// How often typing in one channel is sent at most (the server passes on no more).
pub const SEND_EVERY: Duration = Duration::from_secs(3);
/// How long someone shows as typing after the server last said so: two missed repeats.
pub const SHOWN_FOR: Duration = Duration::from_secs(7);

#[derive(Default)]
struct Inner {
    /// Who is typing where, and when the server last said so.
    shown: HashMap<ChannelId, HashMap<UserId, Instant>>,
    /// When you last told the server you were typing, per channel.
    sent: HashMap<ChannelId, Instant>,
}

#[derive(Default)]
pub(crate) struct Typists(Mutex<Inner>);

impl Typists {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server says `user` is typing in `channel`.
    pub(crate) fn started(&self, channel: ChannelId, user: UserId, now: Instant) {
        self.lock()
            .shown
            .entry(channel)
            .or_default()
            .insert(user, now);
    }

    /// `user`'s message arrived in `channel`. Returns whether they were shown typing.
    pub(crate) fn stopped(&self, channel: ChannelId, user: UserId) -> bool {
        let mut inner = self.lock();
        let Some(here) = inner.shown.get_mut(&channel) else {
            return false;
        };
        let was = here.remove(&user).is_some();
        if here.is_empty() {
            inner.shown.remove(&channel);
        }
        was
    }

    /// Who is typing in `channel` at `now`, in the order they started.
    fn in_channel(&self, channel: ChannelId, now: Instant) -> Vec<UserId> {
        let inner = self.lock();
        let Some(here) = inner.shown.get(&channel) else {
            return Vec::new();
        };
        let mut live: Vec<(UserId, Instant)> = here
            .iter()
            .filter(|(_, at)| now.duration_since(**at) < SHOWN_FOR)
            .map(|(u, at)| (*u, *at))
            .collect();
        live.sort_by_key(|(u, at)| (*at, *u));
        live.into_iter().map(|(u, _)| u).collect()
    }

    /// Whether typing in `channel` at `now` should be sent (and if so, note it).
    fn should_send(&self, channel: ChannelId, now: Instant) -> bool {
        let mut inner = self.lock();
        if inner
            .sent
            .get(&channel)
            .is_some_and(|at| now.duration_since(*at) < SEND_EVERY)
        {
            return false;
        }
        inner.sent.insert(channel, now);
        true
    }

    /// Sending typing in `channel` noted at `at` failed: forget it, so the next keystroke
    /// tries again (unless a later send has been noted since).
    fn unsend(&self, channel: ChannelId, at: Instant) {
        let mut inner = self.lock();
        if inner.sent.get(&channel) == Some(&at) {
            inner.sent.remove(&channel);
        }
    }

    /// Off the gateway: nobody is known to be typing. Returns the channels that had
    /// someone.
    pub(crate) fn forget(&self) -> Vec<ChannelId> {
        let mut inner = self.lock();
        inner.sent.clear();
        inner.shown.drain().map(|(ch, _)| ch).collect()
    }
}

impl ClientHandle {
    /// You're typing in `channel`: call on every change to the composer. Sent at most
    /// once every few seconds; not sent while offline.
    pub async fn typing(&self, channel: ChannelId) -> Result<()> {
        let sh = &self.shared;
        let now = Instant::now();
        if sh.offline || !sh.typists.should_send(channel, now) {
            return Ok(());
        }
        sh.api.typing(channel).await.map_err(|e| {
            sh.typists.unsend(channel, now);
            e.into()
        })
    }

    /// Who else is typing in `channel` now, first to start first; not people you've
    /// blocked. Ask again after [`ClientEvent::TypingChanged`], and after [`SHOWN_FOR`]
    /// for someone to drop off.
    pub fn typing_in(&self, channel: ChannelId) -> Vec<UserId> {
        let sh = &self.shared;
        let mut people = sh.typists.in_channel(channel, Instant::now());
        people.retain(|u| *u != sh.user.id && !sh.blocks.contains(*u));
        people
    }

    /// The server says that `user` is typing in `channel`, or has stopped.
    #[cfg(feature = "testing")]
    pub fn pretend_typing(&self, channel: ChannelId, user: UserId, types: bool) {
        match types {
            true => self.shared.typists.started(channel, user, Instant::now()),
            false => _ = self.shared.typists.stopped(channel, user),
        }
    }
}

/// Tell the app who is typing in `channel` may have changed.
pub(crate) fn changed(events: &tokio::sync::broadcast::Sender<ClientEvent>, channel: ChannelId) {
    let _ = events.send(ClientEvent::TypingChanged {
        channel_id: channel,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_until_stale_or_their_message() {
        let t = Typists::default();
        let (ch, alice, bob) = (ChannelId::new(), UserId::new(), UserId::new());
        let now = Instant::now();
        t.started(ch, alice, now);
        t.started(ch, bob, now + Duration::from_secs(1));
        assert_eq!(t.in_channel(ch, now + Duration::from_secs(2)), [alice, bob]);
        assert_eq!(t.in_channel(ch, now + SHOWN_FOR), [bob], "alice went quiet");
        assert!(t.stopped(ch, bob));
        assert!(!t.stopped(ch, bob));
        assert_eq!(t.in_channel(ch, now + Duration::from_secs(2)), [alice]);
        assert!(t.in_channel(ChannelId::new(), now).is_empty());
    }

    #[test]
    fn a_failed_send_is_retried_on_the_next_keystroke() {
        let t = Typists::default();
        let ch = ChannelId::new();
        let t0 = Instant::now();
        assert!(t.should_send(ch, t0));
        t.unsend(ch, t0);
        assert!(
            t.should_send(ch, t0 + Duration::from_secs(1)),
            "tries again"
        );
        t.unsend(ch, t0);
        assert!(
            !t.should_send(ch, t0 + Duration::from_secs(2)),
            "an older failure doesn't undo a later send"
        );
    }

    #[test]
    fn sent_once_every_few_seconds_per_channel() {
        let t = Typists::default();
        let (ch, other) = (ChannelId::new(), ChannelId::new());
        let now = Instant::now();
        assert!(t.should_send(ch, now));
        assert!(!t.should_send(ch, now + Duration::from_secs(1)));
        assert!(t.should_send(other, now));
        assert!(t.should_send(ch, now + SEND_EVERY));
        t.forget();
        assert!(
            t.should_send(ch, now + SEND_EVERY),
            "a new connection starts fresh"
        );
    }
}
