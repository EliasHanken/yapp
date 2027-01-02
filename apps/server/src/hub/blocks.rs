//! Blocks, as the hub holds them: the last word on whose presence reaches whom. The
//! watcher lists read from the database leave blocked pairs out too, but a list read
//! just before a block lands is stale; every presence frame and snapshot is checked
//! against the blocks held here, under the same lock that sends it, and a block or
//! unblock changes them under that lock too.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use time::OffsetDateTime;
use yapp_domain::UserId;

use super::{Hub, PublishStats, REVOCATION_MEMORY, merge};

/// The blocks one person is party to, either way: as read when their first device
/// connects ([`super::Registration`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    /// The people they blocked.
    pub made: HashSet<UserId>,
    /// The people who blocked them.
    pub against: HashSet<UserId>,
}

impl Blocks {
    fn hides(&self, other: UserId) -> bool {
        self.made.contains(&other) || self.against.contains(&other)
    }

    /// `change`, as it concerns `me`.
    fn apply(&mut self, me: UserId, change: &Change) {
        let (set, other) = if change.blocker == me {
            (&mut self.made, change.blocked)
        } else {
            (&mut self.against, change.blocker)
        };
        if change.on {
            set.insert(other);
        } else {
            set.remove(&other);
        }
    }
}

/// A block (`on`) or unblock, as stored.
struct Change {
    at: Instant,
    blocker: UserId,
    blocked: UserId,
    on: bool,
}

/// The blocks of everyone connected, and the changes of the last minute: a device that
/// read its blocks before a change but registers after it gets the change too.
#[derive(Default)]
pub(super) struct Held {
    by_user: HashMap<UserId, Blocks>,
    recent: VecDeque<Change>,
}

impl Held {
    /// Is there a block between `a` and `b`? Known whenever either is connected.
    pub(super) fn hidden(&self, a: UserId, b: UserId) -> bool {
        self.by_user.get(&a).is_some_and(|x| x.hides(b))
            || self.by_user.get(&b).is_some_and(|x| x.hides(a))
    }

    /// Of `users`, those with a block between them and another one of them, each with all of
    /// those, sorted: what [`Self::hidden`] says of every two, without asking it for every two.
    pub(super) fn between(&self, users: &HashSet<UserId>) -> HashMap<UserId, Vec<UserId>> {
        let mut found: HashMap<UserId, Vec<UserId>> = HashMap::new();
        for user in users {
            let Some(blocks) = self.by_user.get(user) else {
                continue;
            };
            for held in [&blocks.made, &blocks.against] {
                // Goes through the smaller of the two.
                for other in held.intersection(users) {
                    found.entry(*user).or_default().push(*other);
                    found.entry(*other).or_default().push(*user);
                }
            }
        }
        for others in found.values_mut() {
            others.sort();
            others.dedup();
        }
        found
    }

    /// `user`'s first device registered with `blocks`, read at `as_of` or later.
    pub(super) fn connected(&mut self, user: UserId, mut blocks: Blocks, as_of: Instant) {
        self.forget_old();
        let since = self.recent.iter().filter(|c| c.at >= as_of);
        for change in since.filter(|c| c.blocker == user || c.blocked == user) {
            blocks.apply(user, change);
        }
        self.by_user.insert(user, blocks);
    }

    /// `user`'s last device went.
    pub(super) fn disconnected(&mut self, user: UserId) {
        self.by_user.remove(&user);
    }

    fn record(&mut self, change: Change) {
        self.forget_old();
        for user in [change.blocker, change.blocked] {
            if let Some(blocks) = self.by_user.get_mut(&user) {
                blocks.apply(user, &change);
            }
        }
        self.recent.push_back(change);
    }

    fn forget_old(&mut self) {
        let now = Instant::now();
        while self
            .recent
            .front()
            .is_some_and(|c| now.duration_since(c.at) >= REVOCATION_MEMORY)
        {
            self.recent.pop_front();
        }
    }
}

impl Hub {
    /// `blocker` blocked (`on`) or unblocked `blocked`, as just stored; `share` is
    /// whether the two share something. If that hides them from each other, each one's
    /// devices are told the other went offline; if it shows them again (no block left
    /// either way), how the other shows now. Nothing is said of someone shown offline,
    /// so blocking or unblocking while invisible tells nothing.
    pub fn block_changed(
        &self,
        blocker: UserId,
        blocked: UserId,
        on: bool,
        share: bool,
    ) -> PublishStats {
        let at = OffsetDateTime::now_utc();
        let mut out = super::voice::Outbox::default();
        let mut docs = super::docs::DocsOut::default();
        let mut lost = Vec::new();
        let shown = {
            let mut inner = self.write();
            let was = inner.blocks.hidden(blocker, blocked);
            inner.blocks.record(Change {
                at: Instant::now(),
                blocker,
                blocked,
                on,
            });
            let hidden = inner.blocks.hidden(blocker, blocked);
            // In a call together, neither watches the other's terminal or talks aside to
            // them any more.
            inner.hold_company(&mut out);
            // Nor does either see that the other has a doc open.
            inner.docs_shown_changed(&[blocker, blocked], &mut docs);
            // Nor what the other does. A lifted block doesn't bring it back: it ended their
            // friendship.
            if hidden {
                inner.doing_shown_between(blocker, blocked, false, &mut lost);
            }
            (share && was != hidden).then(|| {
                merge(
                    inner.show_to(blocker, blocked, hidden, at),
                    inner.show_to(blocked, blocker, hidden, at),
                )
            })
        };
        self.finish_voice(out);
        self.finish_docs(docs);
        self.finish(PublishStats::default(), lost);
        let (stats, dead) = shown.unwrap_or_default();
        self.finish(stats, dead)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_a_crowd_only_those_with_a_block_between_them_are_found() {
        let [a, b, c, gone, elsewhere] = std::array::from_fn(|_| UserId::new());
        let crowd: HashSet<UserId> = (0..1_000)
            .map(|_| UserId::new())
            .chain([a, b, c, gone])
            .collect();
        let mut held = Held::default();
        let now = Instant::now();
        for user in &crowd {
            let mut blocks = Blocks::default();
            if *user == a {
                blocks.made.extend([b, gone, elsewhere]);
            } else if *user == b {
                blocks.against.insert(a);
            }
            // Whoever has no connection has blocks that only the other side knows of.
            if *user != gone {
                held.connected(*user, blocks, now);
            }
        }
        let sorted = |mut users: Vec<UserId>| {
            users.sort();
            users
        };
        let found = held.between(&crowd);
        let expected = HashMap::from([(a, sorted(vec![b, gone])), (b, vec![a]), (gone, vec![a])]);
        assert_eq!(found, expected, "nobody else, and each once");
        // And the same with more blocks than people.
        let few = HashSet::from([a, c, gone]);
        let found = held.between(&few);
        assert_eq!(found, HashMap::from([(a, vec![gone]), (gone, vec![a])]));
    }
}
