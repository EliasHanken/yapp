//! What became of the people the call you're in rings, where the server says so: who declined
//! (`call.declined`, M2a slice 8, ADR-0013) and whom someone rang again (`call.rung`,
//! [`crate::ring_again`]), so that the app can say "Bob declined", or that it rings him.
//! Of each the last word counts. Held in memory per call, in the order it was said, only
//! while you're in it: it goes when you leave (someone joining later isn't told either),
//! when the call ends, when that person comes in, and when the connection drops, since the
//! server doesn't repeat it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

impl ClientHandle {
    /// Who declined the call you're in in `channel` (a direct or group conversation),
    /// first to decline first; not people you've blocked, nor who was rung again since.
    /// Known only while you're in the call (you're told as it happens);
    /// [`ClientEvent::DeclinesChanged`] says when this changes.
    pub fn declined_in(&self, channel: ChannelId) -> Vec<UserId> {
        let declined = self.last_words(channel).into_iter();
        let declined = declined.filter(|said| said.word == Word::Declined);
        declined.map(|said| said.user).collect()
    }

    /// The last word on each person of the call you're in in `channel`, but for those you've
    /// blocked.
    pub(crate) fn last_words(&self, channel: ChannelId) -> Vec<Said> {
        let sh = &self.shared;
        let mut said = sh.declines.of(channel);
        said.retain(|said| !sh.blocks.contains(said.user));
        said
    }
}

/// `user` declined the call in `channel` (`call.declined`).
pub(crate) fn declined(sh: &Shared, channel: ChannelId, user: UserId) {
    if sh
        .declines
        .say(channel, user, Word::Declined, Instant::now())
    {
        changed(sh, channel);
    }
}

/// Someone in the call in `channel` rang `user` again (`call.rung`), and leaves them in peace for
/// `rest` after it.
pub(crate) fn rung_again(
    sh: &Shared,
    channel: ChannelId,
    user: UserId,
    at: Instant,
    rest: Duration,
) {
    if sh.declines.say(channel, user, Word::RungAgain { rest }, at) {
        changed(sh, channel);
    }
}

/// Who is in voice changed: what was said of a call you're no longer in (you left, or it
/// ended) goes, and what was said of someone who is in yours now.
pub(crate) fn recheck(sh: &Shared) {
    let mine = sh.voice.of(sh.user.id).map(|seat| seat.channel_id);
    for channel in sh.declines.channels() {
        let there = |user| sh.voice.of(user).is_some_and(|s| s.channel_id == channel);
        let gone = match Some(channel) == mine {
            true => sh.declines.forget(channel, there),
            false => sh.declines.clear(channel),
        };
        if gone {
            changed(sh, channel);
        }
    }
}

/// Disconnected: none of it is sent again, and the calls may end meanwhile.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Word {
    Declined,
    RungAgain { rest: Duration },
}

/// What was said of someone last, and when it came.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Said {
    pub(crate) user: UserId,
    pub(crate) word: Word,
    pub(crate) at: Instant,
}

#[derive(Default)]
pub(crate) struct Declines {
    by_channel: Mutex<HashMap<ChannelId, Vec<Said>>>,
}

impl Declines {
    fn of(&self, channel: ChannelId) -> Vec<Said> {
        self.lock().get(&channel).cloned().unwrap_or_default()
    }

    /// Returns whether it's news: who declined stays so until they're rung again, and each
    /// ring is one.
    fn say(&self, channel: ChannelId, user: UserId, word: Word, at: Instant) -> bool {
        let mut held = self.lock();
        let said = held.entry(channel).or_default();
        let before = said.iter().position(|s| s.user == user);
        if word == Word::Declined && before.is_some_and(|nth| said[nth].word == word) {
            return false;
        }
        if let Some(nth) = before {
            said.remove(nth);
        }
        said.push(Said { user, word, at });
        true
    }

    fn channels(&self) -> Vec<ChannelId> {
        self.lock().keys().copied().collect()
    }

    /// Forget those `of` picks. Returns whether there was any.
    fn forget(&self, channel: ChannelId, of: impl Fn(UserId) -> bool) -> bool {
        let mut held = self.lock();
        let Some(said) = held.get_mut(&channel) else {
            return false;
        };
        let before = said.len();
        said.retain(|s| !of(s.user));
        said.len() < before
    }

    /// Returns whether anything had been said there.
    fn clear(&self, channel: ChannelId) -> bool {
        let said = self.lock().remove(&channel);
        said.is_some_and(|said| !said.is_empty())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ChannelId, Vec<Said>>> {
        self.by_channel.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGAIN: Word = Word::RungAgain {
        rest: Duration::from_secs(60),
    };

    fn people() -> (UserId, UserId) {
        let person = |n| UserId::from_uuid(uuid::Uuid::from_u128(n));
        (person(2), person(3))
    }

    fn words(declines: &Declines, channel: ChannelId) -> Vec<(UserId, Word)> {
        let said = declines.of(channel).into_iter();
        said.map(|s| (s.user, s.word)).collect()
    }

    #[test]
    fn declines_are_kept_in_order_once_each_per_call() {
        let (a, b) = (ChannelId::new(), ChannelId::new());
        let (bob, carol) = people();
        let declines = Declines::default();
        let say = |call, who| declines.say(call, who, Word::Declined, Instant::now());
        assert!(say(a, carol));
        assert!(say(a, bob));
        assert!(!say(a, carol), "already known");
        assert!(say(b, bob));
        let both = [(carol, Word::Declined), (bob, Word::Declined)];
        assert_eq!(words(&declines, a), both);
        assert!(declines.clear(a));
        assert!(!declines.clear(a));
        assert!(words(&declines, a).is_empty());
        let kept = [(bob, Word::Declined)];
        assert_eq!(words(&declines, b), kept, "another call keeps its own");
    }

    #[test]
    fn of_each_person_the_last_word_counts_until_they_come_in() {
        let call = ChannelId::new();
        let (bob, carol) = people();
        let declines = Declines::default();
        let say = |who, word| declines.say(call, who, word, Instant::now());
        assert!(say(bob, Word::Declined));
        assert!(say(bob, AGAIN));
        assert_eq!(words(&declines, call), [(bob, AGAIN)]);
        assert!(say(bob, AGAIN), "it rings anew");
        assert!(say(bob, Word::Declined), "and so he does");
        assert!(say(carol, AGAIN));

        assert!(declines.forget(call, |who| who == bob));
        assert!(!declines.forget(call, |who| who == bob));
        assert_eq!(words(&declines, call), [(carol, AGAIN)]);
    }
}
