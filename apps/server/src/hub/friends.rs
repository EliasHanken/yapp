//! Friendships, as the hub hears of them: only the moment one begins or ends, to show
//! or hide the two to each other at once. Who sees whom otherwise comes from the watcher
//! lists, which count friends as sharing something ([`crate::presence::watchers`]).

use time::OffsetDateTime;
use yapp_domain::UserId;

use super::{Hub, PublishStats, merge};

impl Hub {
    /// `a` and `b` became friends (`on`) or stopped being friends, as just stored;
    /// `share` is whether they share something else (a workspace, or a conversation
    /// both are in), which shows them to each other already. Otherwise becoming friends
    /// shows each to the other as they show now, since nothing else would until one of
    /// them changes; ending it shows each to the other as offline, since nothing else
    /// would ever say so. Nothing passes between a blocked pair (the block already hid
    /// them), and nothing is said of someone shown offline.
    pub fn friendship_changed(&self, a: UserId, b: UserId, on: bool, share: bool) -> PublishStats {
        if share {
            return PublishStats::default();
        }
        let at = OffsetDateTime::now_utc();
        let (stats, dead) = {
            let inner = self.read();
            if inner.blocks.hidden(a, b) {
                return PublishStats::default();
            }
            merge(inner.show_to(a, b, !on, at), inner.show_to(b, a, !on, at))
        };
        self.finish(stats, dead)
    }
}
