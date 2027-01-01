//! Which of someone's shares you have open.
//!
//! Their tracks are found by who sends them and from which source, and the next share of the
//! same person has both in common with the last. So each share has an id of its own, random,
//! at the end of its tracks' names (`screen:4f…`), its picture's and its sound's alike. It
//! stays while the share shows something else, and through every reconnect. What you opened
//! is the one whose track is seen first after that, and no other is received until you open
//! it too.
//!
//! An app from before this gives its tracks no id: all its shares count as one, as they did.
//! It doesn't read the id of ours either. It goes by the source, and by a name only for the
//! sound of a program ([`Kind`]), which has none.

use std::collections::HashMap;
use std::hash::{BuildHasher as _, RandomState};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use livekit::prelude::*;
use yapp_protocol::share::ShareSlot;

use super::slot_of;
use super::sound::{Kind, is_share_sound};

/// A share's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ShareKey(String);

impl ShareKey {
    /// Another one each time. It only tells one person's shares apart: nothing is secret
    /// about it.
    pub(crate) fn random() -> Self {
        ShareKey(format!("{:016x}", RandomState::new().hash_one(())))
    }

    /// The name of this share's track that is a `kind`.
    pub(crate) fn track(&self, kind: &str) -> String {
        match self.0.is_empty() {
            true => kind.to_owned(),
            false => format!("{kind}:{}", self.0),
        }
    }

    /// Of the share whose track has that `name`.
    fn of(name: &str) -> Self {
        let id = name.split_once(':').map(|(_, id)| id);
        ShareKey(id.unwrap_or_default().to_owned())
    }
}

/// The shares you have open in one call, by who shares and where. Cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct OpenShares(Arc<Mutex<Shares>>);

/// With each the share it is, once a track of it was seen.
type Shares = HashMap<(String, ShareSlot), Option<ShareKey>>;

impl OpenShares {
    /// You open the share of `who` in `slot` that is on now.
    pub(crate) fn open(&self, who: &str, slot: ShareSlot) {
        self.lock().insert((who.to_owned(), slot), None);
    }

    /// The same, unless you have one open there.
    pub(crate) fn keep_open(&self, who: &str, slot: ShareSlot) {
        self.lock().entry((who.to_owned(), slot)).or_default();
    }

    pub(crate) fn close(&self, who: &str, slot: ShareSlot) {
        self.lock().remove(&(who.to_owned(), slot));
    }

    pub(crate) fn clear(&self) {
        self.lock().clear();
    }

    /// Whether `track` of `who` is of the share you opened, if it's of one at all: the first
    /// asked about is from then on.
    pub(crate) fn lets_in(&self, track: &RemoteTrackPublication, who: &str) -> bool {
        slot(track).is_none_or(|slot| self.is_it(who, slot, &track.name()))
    }

    fn is_it(&self, who: &str, slot: ShareSlot, name: &str) -> bool {
        let mut shares = self.lock();
        let Some(open) = shares.get_mut(&(who.to_owned(), slot)) else {
            return false;
        };
        let of = ShareKey::of(name);
        *open.get_or_insert_with(|| of.clone()) == of
    }

    /// Whether `track` of `who` is of another share than the one you opened.
    pub(crate) fn is_another(&self, track: &RemoteTrackPublication, who: &str) -> bool {
        let Some(slot) = slot(track) else {
            return false;
        };
        let shares = self.lock();
        let open = shares.get(&(who.to_owned(), slot));
        matches!(open, Some(Some(open)) if *open != ShareKey::of(&track.name()))
    }

    fn lock(&self) -> MutexGuard<'_, Shares> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the share is that `track` is the picture or the sound of, if it is either.
fn slot(track: &RemoteTrackPublication) -> Option<ShareSlot> {
    match is_share_sound(track.source()) {
        true => (Kind::of(track) == Kind::Screen).then_some(ShareSlot::First),
        false => slot_of(track.source()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: ShareSlot = ShareSlot::First;

    #[test]
    fn what_you_opened_is_the_share_seen_first_and_no_other() {
        let (opened, ours, next) = (
            OpenShares::default(),
            ShareKey::random(),
            ShareKey::random(),
        );
        let is_it = |key: &ShareKey, kind| opened.is_it("ada", ONE, &key.track(kind));
        assert!(!is_it(&ours, "screen"), "not opened");
        opened.open("ada", ONE);
        assert!(is_it(&ours, "screen"));
        assert!(is_it(&ours, "screen_audio"), "its sound");
        assert!(!is_it(&next, "screen") && !is_it(&next, "screen_audio"));
        opened.keep_open("ada", ONE);
        assert!(!is_it(&next, "screen"), "open still");
        opened.open("ada", ONE);
        assert!(is_it(&next, "screen") && !is_it(&ours, "screen"), "anew");
        opened.close("ada", ONE);
        assert!(!is_it(&next, "screen"));
    }

    #[test]
    fn two_shares_and_two_people_are_told_apart() {
        let (opened, ours) = (OpenShares::default(), ShareKey::random());
        let name = ours.track("screen");
        opened.open("ada", ONE);
        assert!(!opened.is_it("ada", ShareSlot::Second, &name));
        assert!(!opened.is_it("bo", ONE, &name));
        assert!(opened.is_it("ada", ONE, &name));
    }

    /// An app from before calls every one of its shares the same.
    #[test]
    fn names_without_an_id_are_one_share() {
        let opened = OpenShares::default();
        opened.open("ada", ONE);
        for name in ["screen", "screen_audio", "screen"] {
            assert!(opened.is_it("ada", ONE, name));
        }
        let updated = ShareKey::random().track("screen");
        assert!(!opened.is_it("ada", ONE, &updated));
        assert_eq!(ShareKey::default().track("screen"), "screen");
    }

    #[test]
    fn no_two_ids_are_the_same() {
        let all: std::collections::HashSet<_> = (0..1000).map(|_| ShareKey::random().0).collect();
        assert_eq!(all.len(), 1000);
        assert!(all.iter().all(|id| id.len() == 16));
    }
}
