//! The conversations Catch up deals, one at a time. Plain data: what's dealt when, and
//! what's said about it.

use std::collections::HashMap;

use yapp_domain::{ChannelId, Seq};

/// A channel or conversation, as far as dealing it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Waiting {
    pub channel: ChannelId,
    pub unread: u32,
    /// A conversation, or something in it mentions you: a person waits there.
    pub yours: bool,
    pub muted: bool,
}

impl Waiting {
    /// Whether it's worth dealing: as its badge in the sidebar has it.
    fn wants_you(&self, mentions: bool) -> bool {
        self.unread > 0 && (!self.muted || mentions)
    }
}

/// How far you've read a conversation, and how much is unread there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stands {
    pub read: Seq,
    pub unread: u32,
}

/// `waiting` (with whether a message there mentions you), in the order it's dealt: where
/// a person waits first, then as the sidebar has them.
pub(super) fn order(waiting: impl IntoIterator<Item = (Waiting, bool)>) -> Vec<ChannelId> {
    let (yours, rest): (Vec<Waiting>, Vec<Waiting>) = (waiting.into_iter())
        .filter(|(w, mentions)| w.wants_you(*mentions))
        .map(|(w, _)| w)
        .partition(|w| w.yours);
    yours.into_iter().chain(rest).map(|w| w.channel).collect()
}

/// What's dealt, and how far you've come.
#[derive(Debug)]
pub(super) struct Deck {
    cards: Vec<ChannelId>,
    at: usize,
    /// Left as unread as they were.
    later: Vec<ChannelId>,
    /// How those you went on from stood just before.
    stood: HashMap<ChannelId, Stands>,
    /// Where you were when you began.
    pub began: Option<ChannelId>,
}

impl Deck {
    /// `None` with nothing to deal.
    pub fn new(cards: Vec<ChannelId>, began: Option<ChannelId>) -> Option<Deck> {
        (!cards.is_empty()).then_some(Deck {
            cards,
            at: 0,
            later: Vec::new(),
            stood: HashMap::new(),
            began,
        })
    }

    /// The one in front of you; `None` once all are dealt.
    pub fn current(&self) -> Option<ChannelId> {
        self.cards.get(self.at).copied()
    }

    pub fn finished(&self) -> bool {
        self.current().is_none()
    }

    /// Which one it is, of how many.
    pub fn place(&self) -> (usize, usize) {
        (self.at + 1, self.cards.len())
    }

    /// Keep the one in front of you for another time.
    pub fn put_by(&mut self) {
        self.later.extend(self.current());
    }

    /// On from this one, which `stood` so, to the next that's `still` unread: you may have
    /// read it on another device.
    pub fn next(&mut self, stood: Stands, still: impl Fn(ChannelId) -> bool) {
        if let Some(channel) = self.current() {
            self.stood.insert(channel, stood);
        }
        self.at += 1;
        while self.current().is_some_and(|channel| !still(channel)) {
            self.at += 1;
        }
    }

    /// Whether `channel`, which has unread messages and `stands` so now, is to be dealt
    /// too. Not one left for later, nor one you just went on from: being read or muted
    /// takes it a moment.
    pub fn is_news(&self, channel: ChannelId, stands: Stands) -> bool {
        let more = match self.stood.get(&channel) {
            None => true,
            Some(stood) => stood.unread == 0 || stands.read > stood.read,
        };
        more && stands.unread > 0 && !self.later.contains(&channel)
    }

    /// Deal `more` after the rest.
    pub fn deal_too(&mut self, more: Vec<ChannelId>) {
        self.cards.extend(more);
    }

    /// Those left for later and `still` unread, to be dealt again.
    pub fn again(self, still: impl Fn(ChannelId) -> bool) -> Option<Deck> {
        let later = self.later.into_iter().filter(|&c| still(c)).collect();
        Deck::new(later, self.began)
    }

    /// How many were left for later and are `still` unread.
    pub fn left(&self, still: impl Fn(ChannelId) -> bool) -> usize {
        self.later.iter().filter(|&&c| still(c)).count()
    }

    /// What's said when it's done. A little something, never a score.
    pub fn ending(&self) -> &'static str {
        const ENDINGS: [&str; 5] = [
            "Nothing else needs you. Suspicious, but nice.",
            "You know everything now. Use it well.",
            "The rest of the day is yours.",
            "Quiet in here now. Go and make some noise.",
            "That was all of it. Somewhere, a kettle is ready.",
        ];
        ENDINGS[self.cards.len() % ENDINGS.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(unread: u32, yours: bool, muted: bool) -> Waiting {
        Waiting {
            channel: ChannelId::new(),
            unread,
            yours,
            muted,
        }
    }

    fn stands(read: i64, unread: u32) -> Stands {
        let read = Seq::try_from(read).expect("a seq");
        Stands { read, unread }
    }

    #[test]
    fn people_come_first_and_quiet_channels_not_at_all() {
        let (music, read, dinner) = (
            waiting(7, false, false),
            waiting(0, false, false),
            waiting(1, true, false),
        );
        let (muted, muted_mention) = (waiting(9, false, true), waiting(9, true, true));
        let dealt = order([
            (music, false),
            (read, false),
            (muted, false),
            (dinner, false),
            (muted_mention, true),
        ]);
        assert_eq!(
            dealt,
            [dinner.channel, muted_mention.channel, music.channel]
        );
        assert!(Deck::new(order([(read, false)]), None).is_none());
    }

    #[test]
    fn whats_read_elsewhere_meanwhile_is_passed_by() {
        let cards: Vec<_> = (0..4).map(|_| ChannelId::new()).collect();
        let mut deck = Deck::new(cards.clone(), None).expect("some");
        assert_eq!(deck.place(), (1, 4));
        deck.next(stands(3, 1), |channel| channel != cards[1]);
        assert_eq!((deck.current(), deck.place()), (Some(cards[2]), (3, 4)));
        deck.put_by();
        deck.next(stands(3, 1), |_| true);
        deck.next(stands(3, 1), |_| true);
        assert!(deck.finished());
        assert_eq!((deck.left(|_| true), deck.left(|_| false)), (1, 0));
        let again = deck.again(|_| true).expect("one left");
        assert_eq!(again.current(), Some(cards[2]));
    }

    #[test]
    fn only_whats_new_since_is_dealt_again() {
        let [done, answered, later, other] = [(); 4].map(|_| ChannelId::new());
        let mut deck = Deck::new(vec![done, answered, later], None).expect("some");
        deck.next(stands(3, 2), |_| true);
        deck.next(stands(6, 0), |_| true);
        deck.put_by();
        deck.next(stands(3, 2), |_| true);
        assert!(!deck.is_news(done, stands(3, 2)), "not read quite yet");
        assert!(!deck.is_news(done, stands(5, 0)), "read");
        assert!(deck.is_news(done, stands(5, 1)));
        assert!(deck.is_news(answered, stands(6, 1)));
        assert!(!deck.is_news(later, stands(3, 3)));
        assert!(deck.is_news(other, stands(1, 1)));
        deck.deal_too(vec![other]);
        assert_eq!((deck.current(), deck.place()), (Some(other), (4, 4)));
    }
}
