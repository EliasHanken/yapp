//! Blocks, as the hub holds them: the last word on whose presence reaches whom. The
//! watcher lists read from the database leave blocked pairs out too, but a list read
//! just before a block lands is stale; every presence frame and snapshot is checked
//! against the blocks held here, under the same lock that sends it, and a block or
//! unblock changes them under that lock too.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use time::OffsetDateTime;
use yapp_domain::{Status, UserId};
use yapp_protocol::gateway::{PresenceEntry, ServerFrame};

use super::{Hub, PublishStats, REVOCATION_MEMORY, deliver, encode, merge};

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
        let (stats, dead) = {
            let mut inner = self.write();
            let was = inner.blocks.hidden(blocker, blocked);
            inner.blocks.record(Change {
                at: Instant::now(),
                blocker,
                blocked,
                on,
            });
            let hidden = inner.blocks.hidden(blocker, blocked);
            if !share || was == hidden {
                return PublishStats::default();
            }
            let mut all = (PublishStats::default(), Vec::new());
            for (user, to) in [(blocker, blocked), (blocked, blocker)] {
                let Some(shown) = inner.shown.get(&user) else {
                    continue;
                };
                let entry = |with_text| {
                    if hidden {
                        PresenceEntry {
                            user_id: user,
                            status: Status::Offline,
                            status_text: None,
                        }
                    } else {
                        shown.entry(user, with_text, at)
                    }
                };
                let full = ServerFrame::PresenceUpdated(entry(true));
                let bare = ServerFrame::PresenceUpdated(entry(false));
                let (Some(full), Some(bare)) = (encode(&full), encode(&bare)) else {
                    continue;
                };
                let conns = || {
                    inner
                        .by_user
                        .get(&to)
                        .into_iter()
                        .flatten()
                        .filter(|(_, c)| c.presence)
                };
                let with = deliver(conns().filter(|(_, c)| c.profile_extras), &full);
                let without = deliver(conns().filter(|(_, c)| !c.profile_extras), &bare);
                all = merge(all, merge(with, without));
            }
            all
        };
        self.finish(stats, dead)
    }
}
