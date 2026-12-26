//! Who stands where on the stage of your call: as the call lists them when you come to it
//! (shares, terminals, people, whoever is being called), and from then on whoever comes
//! stands last, so nobody else moves. When someone goes, the gap closes.
//!
//! Once you've arranged the tiles, that's yours: whoever isn't there keeps their number in
//! the order and takes no room, and stands there again when they're back.

use std::collections::HashSet;

use yapp_domain::ChannelId;

use super::kinds::TileId;

/// How you arranged the tiles: their order, and which are bigger. Never where they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Arrangement {
    pub tiles: Vec<TileId>,
    pub bigger: HashSet<TileId>,
}

/// The order of your call's tiles, kept while you're in it.
#[derive(Debug, Default)]
pub(crate) struct Order {
    call: Option<ChannelId>,
    now: Arrangement,
    /// You moved one of them.
    moved: bool,
}

impl Order {
    /// The stage of `call` has `now`, in the order the call lists them. Returns them as
    /// they stand: those who were there keep their order, the others come after them.
    pub(crate) fn follow(&mut self, call: ChannelId, now: &[TileId]) -> Vec<TileId> {
        if self.call != Some(call) {
            self.begin(call, None);
        }
        let yours = self.yours().is_some();
        let tiles = &mut self.now.tiles;
        if !yours {
            tiles.retain(|tile| now.contains(tile));
        }
        for tile in now {
            if !tiles.contains(tile) {
                tiles.push(*tile);
            }
        }
        let there = tiles.iter().filter(|tile| now.contains(tile));
        there.copied().collect()
    }

    /// `call`'s stage is drawn for the first time, with what you `kept` of how you arranged
    /// it before.
    pub(crate) fn begin(&mut self, call: ChannelId, kept: Option<Arrangement>) {
        self.call = Some(call);
        self.moved = kept.is_some();
        self.now = kept.unwrap_or_default();
    }

    /// The call it's of.
    pub(crate) fn call(&self) -> Option<ChannelId> {
        self.call
    }

    /// You're in `call` now, or in none: another call's order is forgotten.
    pub(crate) fn keep_for(&mut self, call: Option<ChannelId>) {
        if self.call != call {
            *self = Order::default();
        }
    }

    /// How you arranged them, if you did.
    pub(crate) fn yours(&self) -> Option<&Arrangement> {
        (self.moved || !self.now.bigger.is_empty()).then_some(&self.now)
    }

    pub(crate) fn is_bigger(&self, tile: TileId) -> bool {
        self.now.bigger.contains(&tile)
    }

    /// These two change places, and nobody else moves.
    pub(crate) fn swap(&mut self, one: TileId, other: TileId) {
        let at = |id| self.now.tiles.iter().position(|tile| *tile == id);
        if let (Some(one), Some(other)) = (at(one), at(other))
            && one != other
        {
            self.now.tiles.swap(one, other);
            self.moved = true;
        }
    }

    pub(crate) fn make_bigger(&mut self, tile: TileId, bigger: bool) {
        match bigger {
            true => self.now.bigger.insert(tile),
            false => self.now.bigger.remove(&tile),
        };
    }

    /// As the call lists them again, all of one size. Returns how you had them.
    pub(crate) fn tidy(&mut self) -> Option<Arrangement> {
        let had = self.yours().cloned()?;
        self.now = Arrangement::default();
        self.moved = false;
        Some(had)
    }

    /// `call`'s tiles as you `had` them.
    pub(crate) fn put_back(&mut self, call: ChannelId, had: Arrangement) {
        if self.call == Some(call) {
            self.begin(call, Some(had));
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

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
        let start = [TileId::Person(ada), TileId::Person(bo)];
        assert_eq!(order.follow(call, &start), start, "as the call lists them");
        // Bo shares: the call lists shares first, but nobody moves for it.
        let sharing = [TileId::Share(bo), TileId::Person(ada), TileId::Person(bo)];
        let stood = [TileId::Person(ada), TileId::Person(bo), TileId::Share(bo)];
        assert_eq!(order.follow(call, &sharing), stood);
        // Mira comes, and Ada goes.
        let with_mira = [TileId::Share(bo), TileId::Person(bo), TileId::Person(mira)];
        let closed = [TileId::Person(bo), TileId::Share(bo), TileId::Person(mira)];
        assert_eq!(order.follow(call, &with_mira), closed);
        // Someone who comes back is new.
        let back = [
            TileId::Person(ada),
            TileId::Person(bo),
            TileId::Person(mira),
        ];
        let last = [
            TileId::Person(bo),
            TileId::Person(mira),
            TileId::Person(ada),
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
        order.follow(first, &[TileId::Person(bo)]);
        order.follow(first, &[TileId::Person(bo), TileId::Person(ada)]);
        let listed = [TileId::Person(ada), TileId::Person(bo)];
        assert_eq!(order.follow(second, &listed), listed);
        // Leaving forgets it: the same call, joined again, starts over.
        order.follow(first, &[TileId::Person(bo)]);
        order.follow(first, &[TileId::Person(bo), TileId::Person(ada)]);
        order.keep_for(None);
        assert_eq!(order.follow(first, &listed), listed);
        order.keep_for(Some(first));
        assert_eq!(order.follow(first, &listed), listed, "still yours");
    }

    fn people(count: usize) -> Vec<TileId> {
        (0..count).map(|_| TileId::Person(UserId::new())).collect()
    }

    #[test]
    fn two_change_places_and_nobody_else_moves() {
        let (call, all) = (ChannelId::new(), people(4));
        let [a, b, c, d] = all[..] else { panic!() };
        let mut order = Order::default();
        order.follow(call, &all);
        assert_eq!(order.yours(), None);
        order.swap(a, c);
        assert_eq!(order.follow(call, &all), [c, b, a, d]);
        assert!(order.yours().is_some());
        // Someone new stands last, however the call lists them.
        let new = people(1)[0];
        assert_eq!(order.follow(call, &[new, a, b, c, d]), [c, b, a, d, new]);
    }

    #[test]
    fn once_arranged_whoever_is_away_keeps_their_number() {
        let (call, all) = (ChannelId::new(), people(4));
        let [a, b, c, d] = all[..] else { panic!() };
        let mut order = Order::default();
        order.follow(call, &all);
        order.make_bigger(b, true);
        assert_eq!(order.follow(call, &[a, c, d]), [a, c, d], "no hole");
        order.swap(a, d);
        assert_eq!(order.follow(call, &all), [d, b, c, a]);
        assert!(order.is_bigger(b), "and their size");
    }

    #[test]
    fn a_room_arranged_before_begins_so() {
        let (call, all) = (ChannelId::new(), people(3));
        let [a, b, c] = all[..] else { panic!() };
        let kept = Arrangement {
            tiles: vec![c, a],
            bigger: HashSet::from([a]),
        };
        let mut order = Order::default();
        order.begin(call, Some(kept.clone()));
        assert_eq!(order.follow(call, &all), [c, a, b]);
        assert!(order.is_bigger(a) && !order.is_bigger(c));
        order.keep_for(None);
        assert_eq!(order.yours(), None);
    }

    #[test]
    fn tidy_is_as_at_the_start_and_can_be_undone() {
        let (call, all) = (ChannelId::new(), people(3));
        let [a, b, c] = all[..] else { panic!() };
        let mut order = Order::default();
        order.follow(call, &all);
        assert_eq!(order.tidy(), None, "nothing to tidy");
        order.swap(a, b);
        order.make_bigger(c, true);
        let had = order.tidy().expect("arranged");
        assert_eq!(order.follow(call, &all), all);
        assert!(!order.is_bigger(c));
        assert_eq!(order.yours(), None);
        order.put_back(call, had.clone());
        assert_eq!(order.follow(call, &all), [b, a, c]);
        assert!(order.is_bigger(c));
        // In another call by then: it isn't that one's.
        order.follow(ChannelId::new(), &all);
        order.put_back(call, had);
        assert_eq!(order.yours(), None);
    }

    #[test]
    fn put_back_by_hand_its_still_the_usual_order() {
        let (call, all) = (ChannelId::new(), people(2));
        let mut order = Order::default();
        order.follow(call, &all);
        order.make_bigger(all[0], true);
        order.make_bigger(all[0], false);
        order.swap(all[0], all[0]);
        assert_eq!(order.yours(), None, "nothing to tidy");
    }
}
