//! Which conversations the sidebar of your place lists, and in what order: new messages, then
//! those you pinned, then who talked last. So it's as long with five hundred as with ten.

use yapp_domain::ChannelId;

/// How many it lists, more only when that many are new or pinned.
pub(super) const LISTED: usize = 7;
/// How many with new messages. The others are under All messages, which says so.
pub(super) const NEW: usize = 10;

/// Your conversations, as the sidebar has them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Few {
    pub listed: Vec<ChannelId>,
    /// The others, under All messages: who talked last first.
    pub others: Vec<ChannelId>,
}

/// `lately`: every conversation, who talked last first. `new`: whether one stands with those
/// that have new messages. The `open` one is always listed, so you see where you are.
pub(super) fn few(
    lately: &[ChannelId],
    pinned: &[ChannelId],
    new: impl Fn(ChannelId) -> bool,
    open: Option<ChannelId>,
) -> Few {
    let there = |one: &ChannelId| lately.contains(one);
    let mut listed: Vec<ChannelId> = (lately.iter().copied())
        .filter(|one| new(*one))
        .take(NEW)
        .collect();
    let pinned = pinned.iter().copied().filter(there);
    for one in pinned {
        if !listed.contains(&one) {
            listed.push(one);
        }
    }
    let room = LISTED.saturating_sub(listed.len());
    let rest = |one: &ChannelId| !new(*one) && !listed.contains(one);
    let latest: Vec<_> = lately.iter().copied().filter(rest).take(room).collect();
    listed.extend(latest);
    listed.extend(open.filter(there).filter(|open| !listed.contains(open)));
    let others = lately.iter().copied();
    Few {
        others: others.filter(|one| !listed.contains(one)).collect(),
        listed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(n: usize) -> Vec<ChannelId> {
        (0..n).map(|_| ChannelId::new()).collect()
    }

    #[test]
    fn new_ones_come_first_then_pinned_then_who_talked_last() {
        let all = people(12);
        let new = [all[4], all[9]];
        let few = few(&all, &[all[11], all[4]], |c| new.contains(&c), None);
        assert_eq!(
            few.listed,
            [all[4], all[9], all[11], all[0], all[1], all[2], all[3]]
        );
        assert_eq!(few.others, [all[5], all[6], all[7], all[8], all[10]]);
    }

    #[test]
    fn five_hundred_make_it_no_longer() {
        let all = people(500);
        assert_eq!(few(&all, &[], |_| false, None).listed.len(), LISTED);
        let all_new = few(&all, &[], |_| true, None);
        assert_eq!(all_new.listed, all[..NEW]);
        assert_eq!(all_new.others, all[NEW..]);
    }

    #[test]
    fn the_open_one_is_listed_and_one_that_went_isnt() {
        let all = people(20);
        let gone = ChannelId::new();
        let few = few(&all, &[gone], |_| false, Some(all[15]));
        assert_eq!(few.listed[..LISTED], all[..LISTED]);
        assert_eq!(few.listed[LISTED..], [all[15]]);
        assert!(!few.others.contains(&all[15]));
        assert_eq!(few.others.len(), 12);
    }
}
