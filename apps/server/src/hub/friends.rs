//! Friendships, as the hub hears of them: the moment one begins or ends, to show or
//! hide the two to each other at once, and the changes of the last minute, to correct a
//! watcher list read before one of them. Who sees whom otherwise comes from the watcher
//! lists, which count friends as sharing something ([`crate::presence::watchers`]).

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use time::OffsetDateTime;
use yapp_domain::{Status, UserId};

use super::{Hub, PublishStats, REVOCATION_MEMORY, Watchers, merge};

/// A friendship begun or ended, as stored, and whether the two still see each other
/// after it: friends, or sharing something else. What someone does is for friends alone, so
/// that's told apart.
struct Change {
    at: Instant,
    a: UserId,
    b: UserId,
    friends: bool,
    visible: bool,
}

impl Change {
    fn other(&self, user: UserId) -> Option<UserId> {
        if self.a == user {
            Some(self.b)
        } else if self.b == user {
            Some(self.a)
        } else {
            None
        }
    }
}

/// The friendship changes of the last minute.
#[derive(Default)]
pub(super) struct Recent {
    changes: VecDeque<Change>,
}

impl Recent {
    fn record(&mut self, change: Change) {
        let now = Instant::now();
        while self
            .changes
            .front()
            .is_some_and(|c| now.duration_since(c.at) >= REVOCATION_MEMORY)
        {
            self.changes.pop_front();
        }
        self.changes.push_back(change);
    }

    /// `watchers` of `user`, as they are now: less anyone whose friendship with `user`
    /// ended since the list was read (unless they share something else), plus anyone
    /// it began with. Blocks are not checked here.
    pub(super) fn correct<'a>(&self, user: UserId, watchers: &'a Watchers) -> Cow<'a, [UserId]> {
        self.correct_by(user, watchers, |change| change.visible)
    }

    /// `friends` of `user`, as they are now: as [`Self::correct`], but whoever isn't a friend
    /// any more is out, whatever else the two share.
    pub(super) fn correct_friends<'a>(
        &self,
        user: UserId,
        friends: &'a Watchers,
    ) -> Cow<'a, [UserId]> {
        self.correct_by(user, friends, |change| change.friends)
    }

    fn correct_by<'a>(
        &self,
        user: UserId,
        watchers: &'a Watchers,
        belongs: impl Fn(&Change) -> bool,
    ) -> Cow<'a, [UserId]> {
        let mut since = HashMap::new();
        let later = self.changes.iter().filter(|c| c.at >= watchers.read_at);
        for change in later {
            if let Some(other) = change.other(user) {
                since.insert(other, belongs(change));
            }
        }
        if since.is_empty() {
            return Cow::Borrowed(&watchers.users);
        }
        let mut users: Vec<UserId> = watchers
            .users
            .iter()
            .copied()
            .filter(|w| since.remove(w) != Some(false))
            .collect();
        users.extend(since.into_iter().filter(|(_, v)| *v).map(|(w, _)| w));
        Cow::Owned(users)
    }
}

impl Hub {
    /// `a` and `b` became friends (`on`) or stopped being friends, as just stored;
    /// `share` is whether they share something else (a workspace, or a conversation
    /// both are in), which shows them to each other already. Otherwise becoming friends
    /// shows each to the other as they show now, since nothing else would until one of
    /// them changes; ending it shows each to the other as offline, since nothing else
    /// would ever say so. Nothing passes between a blocked pair (the block already hid
    /// them), and nothing is said of someone shown offline. What each does (`doing.v1`) is
    /// shown or hidden with the friendship itself, whatever else they share.
    ///
    /// The change is remembered for a minute: a watcher list read before it is
    /// corrected as it is used ([`Recent::correct`]).
    pub fn friendship_changed(&self, a: UserId, b: UserId, on: bool, share: bool) -> PublishStats {
        let at = OffsetDateTime::now_utc();
        let mut lost = Vec::new();
        let shown = {
            let mut inner = self.write();
            inner.friends.record(Change {
                at: Instant::now(),
                a,
                b,
                friends: on,
                visible: on || share,
            });
            let hidden = inner.blocks.hidden(a, b);
            // What each does is for friends, whatever else the two share.
            inner.doing_shown_between(a, b, on && !hidden, &mut lost);
            (!share && !hidden)
                .then(|| merge(inner.show_to(a, b, !on, at), inner.show_to(b, a, !on, at)))
        };
        self.finish(PublishStats::default(), lost);
        let (stats, dead) = shown.unwrap_or_default();
        self.finish(stats, dead)
    }

    /// Whether a wave reaches `user`: they're here, as others see it, and don't ask to be
    /// left alone.
    pub fn takes_waves(&self, user: UserId) -> bool {
        matches!(self.read().status_of(user), Status::Online | Status::Idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(users: Vec<UserId>) -> Watchers {
        Watchers {
            users,
            read_at: Instant::now(),
        }
    }

    fn change(a: UserId, b: UserId, visible: bool) -> Change {
        Change {
            at: Instant::now(),
            a,
            b,
            friends: visible,
            visible,
        }
    }

    #[test]
    fn a_list_read_before_a_friendship_changed_is_corrected() {
        let (me, ex, new, colleague) = (UserId::new(), UserId::new(), UserId::new(), UserId::new());
        let mut recent = Recent::default();
        let stale = read(vec![ex, colleague]);
        recent.record(change(ex, me, false));
        recent.record(change(me, new, true));
        let mut got = recent.correct(me, &stale).into_owned();
        got.sort();
        let mut want = vec![colleague, new];
        want.sort();
        assert_eq!(got, want, "the ex-friend is out and the new friend in");

        let fresh = read(vec![colleague, new]);
        assert!(
            matches!(recent.correct(me, &fresh), Cow::Borrowed(_)),
            "a list read after the changes is used as it is"
        );
    }

    #[test]
    fn the_last_change_wins_and_sharing_keeps_someone_in() {
        let (me, a, b) = (UserId::new(), UserId::new(), UserId::new());
        let mut recent = Recent::default();
        let stale = read(vec![a, b]);
        recent.record(change(me, a, false));
        recent.record(change(me, a, true));
        // Unfriended, but they share a workspace still.
        recent.record(change(me, b, true));
        let mut got = recent.correct(me, &stale).into_owned();
        got.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn a_former_friend_is_out_of_the_friends_whatever_they_share() {
        let (me, ex, new) = (UserId::new(), UserId::new(), UserId::new());
        let mut recent = Recent::default();
        let stale = read(vec![ex]);
        recent.record(Change {
            friends: false,
            ..change(me, ex, true)
        });
        recent.record(change(new, me, true));
        assert_eq!(recent.correct_friends(me, &stale).into_owned(), [new]);
        assert!(recent.correct(me, &stale).contains(&ex), "still seen");
    }
}
