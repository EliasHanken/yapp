//! Who stands where on the stage of your call: as the call lists them when you come to it
//! (shares, terminals, people, whoever is being called), and from then on whoever comes
//! stands last, so nobody else moves. When someone goes, the gap closes.

use yapp_domain::{ChannelId, UserId};

/// What has a tile, known wherever it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Stands {
    Share(UserId),
    Terminal(UserId),
    /// Someone in the call, or being called: they keep their place when they pick up.
    Person(UserId),
}

/// The order of your call's tiles, kept while you're in it.
#[derive(Debug, Default)]
pub(crate) struct Order {
    call: Option<ChannelId>,
    tiles: Vec<Stands>,
}

impl Order {
    /// The stage of `call` has `now`, in the order the call lists them. Returns them as
    /// they stand: those who were there keep their order, the others come after them.
    pub(crate) fn follow(&mut self, call: ChannelId, now: &[Stands]) -> &[Stands] {
        if self.call != Some(call) {
            self.call = Some(call);
            self.tiles.clear();
        }
        self.tiles.retain(|tile| now.contains(tile));
        for tile in now {
            if !self.tiles.contains(tile) {
                self.tiles.push(*tile);
            }
        }
        &self.tiles
    }

    /// You're in `call` now, or in none: another call's order is forgotten.
    pub(crate) fn keep_for(&mut self, call: Option<ChannelId>) {
        if self.call != call {
            self.call = None;
            self.tiles.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_comes_stands_last_and_a_gap_closes() {
        let (call, ada, bo, mira) = (
            ChannelId::new(),
            UserId::new(),
            UserId::new(),
            UserId::new(),
        );
        let mut order = Order::default();
        let start = [Stands::Person(ada), Stands::Person(bo)];
        assert_eq!(order.follow(call, &start), start, "as the call lists them");
        // Bo shares: the call lists shares first, but nobody moves for it.
        let sharing = [Stands::Share(bo), Stands::Person(ada), Stands::Person(bo)];
        let stood = [Stands::Person(ada), Stands::Person(bo), Stands::Share(bo)];
        assert_eq!(order.follow(call, &sharing), stood);
        // Mira comes, and Ada goes.
        let with_mira = [Stands::Share(bo), Stands::Person(bo), Stands::Person(mira)];
        let closed = [Stands::Person(bo), Stands::Share(bo), Stands::Person(mira)];
        assert_eq!(order.follow(call, &with_mira), closed);
        // Someone who comes back is new.
        let back = [
            Stands::Person(ada),
            Stands::Person(bo),
            Stands::Person(mira),
        ];
        let last = [
            Stands::Person(bo),
            Stands::Person(mira),
            Stands::Person(ada),
        ];
        assert_eq!(order.follow(call, &back), last);
    }

    #[test]
    fn another_call_starts_as_it_lists_them() {
        let (first, second, ada, bo) = (
            ChannelId::new(),
            ChannelId::new(),
            UserId::new(),
            UserId::new(),
        );
        let mut order = Order::default();
        order.follow(first, &[Stands::Person(bo)]);
        order.follow(first, &[Stands::Person(bo), Stands::Person(ada)]);
        let listed = [Stands::Person(ada), Stands::Person(bo)];
        assert_eq!(order.follow(second, &listed), listed);
        // Leaving forgets it: the same call, joined again, starts over.
        order.follow(first, &[Stands::Person(bo)]);
        order.follow(first, &[Stands::Person(bo), Stands::Person(ada)]);
        order.keep_for(None);
        assert_eq!(order.follow(first, &listed), listed);
        order.keep_for(Some(first));
        assert_eq!(order.follow(first, &listed), listed, "still yours");
    }
}
