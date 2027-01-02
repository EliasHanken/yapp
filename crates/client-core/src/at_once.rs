//! What you do shows at once (#840): on the click, before the server answers, and as it was
//! if the server says no.
//!
//! What you changed is kept in memory beside the cache, never in it: what the cache holds
//! is always the server's word, and what's shown is that with your changes over it. So a
//! refusal goes back by forgetting the change, whatever others did meanwhile stays, and a
//! restart leaves nothing half done. What waits for a connection (`waiting`, #1249) is the one
//! kind that's on the disk: it's only here until it's kept there. The answer, or the live
//! news of your own change, is stored before the change is forgotten, so nothing flickers in
//! between.
//!
//! Only for what can be taken back: never deleting, permissions, or removing people.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::ReactionDto;

use crate::cache::{Mute, Waiting, Wanted};
use crate::error::Result;

/// Your changes to the server's things of one kind that it hasn't answered: to `K`, for it
/// to be `V`.
pub(crate) struct AtOnce<K, V>(Arc<Mutex<Asked<K, V>>>);

struct Asked<K, V> {
    made: u64,
    /// In the order they were first changed.
    of: Vec<Asking<K, V>>,
}

/// One thing with changes on their way.
struct Asking<K, V> {
    what: K,
    /// What it shows meanwhile; `None`: as the server last said.
    shows: Option<V>,
    /// Which change to it was made last: only that one counts.
    newest: u64,
    /// How many changes to it aren't over.
    changes: usize,
    /// Held by the change the server is being asked for. One at a time, so that what it
    /// hears last is what you did last.
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl<K, V> Default for AtOnce<K, V> {
    fn default() -> Self {
        AtOnce(Arc::new(Mutex::new(Asked {
            made: 0,
            of: Vec::new(),
        })))
    }
}

impl<K: PartialEq, V> AtOnce<K, V> {
    fn lock(&self) -> MutexGuard<'_, Asked<K, V>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `what` shows as `shows` from now on, until the change returned is over (or
    /// dropped); `None` leaves it as the server last said. `changed` tells the app to look
    /// again, now and then.
    pub(crate) fn change<F: Fn()>(&self, what: K, shows: Option<V>, changed: F) -> Change<K, V, F>
    where
        K: Clone,
    {
        let mut asked = self.lock();
        asked.made += 1;
        let number = asked.made;
        let at = asked.of.iter().position(|a| a.what == what);
        let at = at.unwrap_or_else(|| {
            asked.of.push(Asking {
                what: what.clone(),
                shows: None,
                newest: number,
                changes: 0,
                turn: Arc::default(),
            });
            asked.of.len() - 1
        });
        let asking = &mut asked.of[at];
        asking.shows = shows;
        asking.newest = number;
        asking.changes += 1;
        let turn = asking.turn.clone();
        drop(asked);
        changed();
        Change {
            all: AtOnce(self.0.clone()),
            what,
            number,
            turn,
            changed,
        }
    }

    /// Everything that shows as you changed it now, the first changed first.
    pub(crate) fn now(&self) -> Vec<(K, V)>
    where
        K: Clone,
        V: Clone,
    {
        let asked = self.lock();
        let shown = |a: &Asking<K, V>| Some((a.what.clone(), a.shows.clone()?));
        asked.of.iter().filter_map(shown).collect()
    }

    /// What `what` shows as while a change of yours to it is on its way.
    pub(crate) fn shown(&self, what: &K) -> Option<V>
    where
        V: Clone,
    {
        let asked = self.lock();
        let asking = asked.of.iter().find(|a| a.what == *what)?;
        asking.shows.clone()
    }
}

/// A change of yours, shown until this is over: [`Self::settle`] it.
pub(crate) struct Change<K: PartialEq, V, F: Fn()> {
    all: AtOnce<K, V>,
    what: K,
    number: u64,
    turn: Arc<tokio::sync::Mutex<()>>,
    changed: F,
}

impl<K: PartialEq, V, F: Fn()> Change<K, V, F> {
    fn is_newest(&self) -> bool {
        let asked = self.all.lock();
        let asking = asked.of.iter().find(|a| a.what == self.what);
        asking.is_some_and(|a| a.newest == self.number)
    }

    /// `ask` the server for it, and store what it answers, once the changes before it to the
    /// same thing are answered. If you've changed it again by then, it isn't asked for; nor
    /// is a refusal told then, as the newer change says what you want, and whether that
    /// worked.
    pub(crate) async fn settle(self, ask: impl Future<Output = Result<()>>) -> Result<()> {
        let _turn = self.turn.lock().await;
        if !self.is_newest() {
            return Ok(());
        }
        match ask.await {
            Err(e) if !self.is_newest() => {
                tracing::debug!(error = %e, "a change made again meanwhile failed");
                Ok(())
            }
            answer => answer,
        }
    }

    /// The same for one that adds to those before it instead of replacing them, such as a
    /// second pick in a poll: each is asked for, and told of if it's refused.
    pub(crate) async fn settle_each<T>(self, ask: impl Future<Output = Result<T>>) -> Result<T> {
        let _turn = self.turn.lock().await;
        ask.await
    }
}

impl<K: PartialEq, V, F: Fn()> Drop for Change<K, V, F> {
    fn drop(&mut self) {
        let mut asked = self.all.lock();
        let Some(at) = asked.of.iter().position(|a| a.what == self.what) else {
            return;
        };
        let asking = &mut asked.of[at];
        let was_shown = asking.newest == self.number;
        if was_shown {
            asking.shows = None;
        }
        asking.changes -= 1;
        if asking.changes == 0 {
            asked.of.remove(at);
        }
        drop(asked);
        if was_shown {
            (self.changed)();
        }
    }
}

/// Your changes to what the cache holds, laid over it as it's read.
#[derive(Default)]
pub(crate) struct OverTheCache {
    pub(crate) reactions: AtOnce<(MessageId, ReactionEmoji), bool>,
    pub(crate) mutes: AtOnce<ChannelId, Mute>,
}

/// Those there are now. Taken before the cache is read, never after: a change that's over
/// in between is in what's read, and counts once all the same; taken after, neither would
/// have it, and what you did would flicker.
pub(crate) struct Over {
    /// What waits for the server on the disk.
    waiting: Vec<Waiting>,
    reactions: Vec<((MessageId, ReactionEmoji), bool)>,
    mutes: Vec<(ChannelId, Mute)>,
}

impl OverTheCache {
    pub(crate) fn now(&self) -> Over {
        Over {
            waiting: Vec::new(),
            reactions: self.reactions.now(),
            mutes: self.mutes.now(),
        }
    }
}

impl Over {
    /// With what's `waiting`, which is read before what it's laid over, as these are.
    pub(crate) fn and_waiting(self, waiting: Vec<Waiting>) -> Self {
        Over { waiting, ..self }
    }

    /// Your reactions on `message` that wait, and since when.
    pub(crate) fn wait_on(&self, message: MessageId) -> Vec<(ReactionEmoji, i64)> {
        let here = |w: &Waiting| match &w.wanted {
            Wanted::Reaction { message: on, .. } if *on != message => None,
            Wanted::Reaction { emoji, .. } => Some((emoji.clone(), w.since_ms)),
        };
        self.waiting.iter().filter_map(here).collect()
    }

    /// `message`'s reactions, `held` as the server last said.
    pub(crate) fn reactions_on(
        &self,
        message: MessageId,
        mut held: Vec<ReactionDto>,
    ) -> Vec<ReactionDto> {
        let waiting = self.waiting.iter().map(|w| match &w.wanted {
            Wanted::Reaction { message, emoji, on } => (message, emoji, on),
        });
        // What you did last comes last, and isn't on the disk yet.
        let newer = self.reactions.iter().map(|((m, emoji), on)| (m, emoji, on));
        for (on, emoji, yours) in waiting.chain(newer) {
            if *on == message {
                with_yours(&mut held, emoji, *yours);
            }
        }
        held
    }

    /// Whether you muted `channel`, `held` as the server last said.
    pub(crate) fn mute_of(&self, channel: ChannelId, held: Mute) -> Mute {
        let yours = self.mutes.iter().find(|(muted, _)| *muted == channel);
        yours.map_or(held, |(_, mute)| *mute)
    }
}

/// `reactions` with yours of `emoji` there, or not. As they are if the server has said so
/// already: yours counts once.
fn with_yours(reactions: &mut Vec<ReactionDto>, emoji: &ReactionEmoji, yours: bool) {
    let Some(at) = reactions.iter().position(|r| r.emoji == *emoji) else {
        if yours {
            reactions.push(ReactionDto {
                emoji: emoji.clone(),
                count: 1,
                me: true,
            });
        }
        return;
    };
    let there = &mut reactions[at];
    if there.me == yours {
        return;
    }
    there.me = yours;
    there.count = match yours {
        true => there.count.saturating_add(1),
        false => there.count.saturating_sub(1),
    };
    if there.count == 0 {
        reactions.remove(at);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::error::ClientError;

    fn emoji(text: &str) -> ReactionEmoji {
        ReactionEmoji::parse(text).unwrap()
    }

    /// Each as its emoji, how many, and whether you're one of them.
    fn reactions(of: &[(&str, u32, bool)]) -> Vec<ReactionDto> {
        let one = |&(text, count, me): &(&str, u32, bool)| ReactionDto {
            emoji: emoji(text),
            count,
            me,
        };
        of.iter().map(one).collect()
    }

    #[test]
    fn your_reaction_counts_once_whether_the_server_has_said_so_or_not() {
        let with = |held: &[(&str, u32, bool)], text, yours| {
            let mut held = reactions(held);
            with_yours(&mut held, &emoji(text), yours);
            held
        };
        let (theirs, both, mine) = (("👍", 1, false), ("👍", 2, true), ("🍕", 1, true));
        assert_eq!(
            with(&[theirs], "🍕", true),
            reactions(&[theirs, mine]),
            "a new one comes last"
        );
        assert_eq!(with(&[theirs], "👍", true), reactions(&[both]));
        assert_eq!(with(&[both], "👍", true), reactions(&[both]), "said");
        assert_eq!(with(&[both], "👍", false), reactions(&[theirs]));
        assert_eq!(with(&[theirs], "👍", false), reactions(&[theirs]), "said");
        assert_eq!(with(&[mine], "🍕", false), [], "nobody's any more");
        assert_eq!(with(&[], "🍕", false), []);
    }

    /// Off again, on: the first is asked for, the second never, the last once the first is
    /// answered. It shows as the last click all along.
    #[tokio::test]
    async fn changes_to_one_thing_go_one_at_a_time_and_the_last_one_counts() {
        let all = AtOnce::<u8, bool>::default();
        let looked = Cell::new(0);
        let look = || looked.set(looked.get() + 1);
        let asked = RefCell::new(Vec::new());
        let ask = |what: &'static str| {
            let (asked, all) = (&asked, &all);
            async move {
                asked.borrow_mut().push(what);
                assert_eq!(all.shown(&1), Some(true), "as the last click");
                tokio::task::yield_now().await;
                Ok(())
            }
        };
        let on = all.change(1, Some(true), look);
        let first = on.settle(ask("on"));
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        let off = all.change(1, Some(false), look);
        assert_eq!((all.shown(&1), all.shown(&2)), (Some(false), None));
        let again = all.change(1, Some(true), look);
        assert_eq!(looked.get(), 3, "told on each click");
        let rest = (off.settle(ask("off")), again.settle(ask("on again")));
        let (a, b, c) = tokio::join!(first, rest.0, rest.1);
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        assert_eq!(*asked.borrow(), ["on", "on again"]);
        assert_eq!(all.shown(&1), None, "the server's word again");
        assert_eq!(looked.get(), 4, "and told so once");
        assert!(all.lock().of.is_empty());
    }

    #[tokio::test]
    async fn a_refusal_is_told_once_and_only_of_what_you_still_want() {
        let all = AtOnce::<u8, bool>::default();
        let no = async || Err(ClientError::NotFound);
        let first = all.change(1, Some(true), || {}).settle(async {
            tokio::task::yield_now().await;
            no().await
        });
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        let last = all.change(1, Some(false), || {}).settle(no());
        let (first, last) = tokio::join!(first, last);
        assert!(first.is_ok(), "you want something else by now");
        assert!(last.is_err());
        assert_eq!(all.shown(&1), None);
    }

    #[tokio::test]
    async fn changes_that_add_up_are_each_asked_for_in_order() {
        let all = AtOnce::<u8, Vec<u8>>::default();
        let asked = RefCell::new(Vec::new());
        let ask = async |n: u8| {
            asked.borrow_mut().push(n);
            tokio::task::yield_now().await;
            match n {
                1 => Err(ClientError::NotFound),
                _ => Ok(()),
            }
        };
        let one = all.change(1, Some(vec![1]), || {}).settle_each(ask(1));
        let two = all.change(1, Some(vec![1, 2]), || {}).settle_each(ask(2));
        let (one, two) = tokio::join!(one, two);
        assert!(one.is_err() && two.is_ok());
        assert_eq!(*asked.borrow(), [1, 2]);
    }

    /// As when the app closes in the middle of it.
    #[test]
    fn a_change_that_is_dropped_isnt_shown_any_more() {
        let all = AtOnce::<u8, bool>::default();
        let first = all.change(1, Some(true), || {});
        let second = all.change(1, Some(false), || {});
        drop(first);
        assert_eq!(all.shown(&1), Some(false), "the newer one still is");
        drop(second);
        assert_eq!(all.shown(&1), None);
        assert!(all.lock().of.is_empty());
    }
}
