//! What waits for one line at a game's table (docs/plans/2026-12-25-networked-games.md): in the
//! server for each player, and in the app on its way there. Of `now` only the newest from each
//! waits, everything else waits in order, and only so much of it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Too much waits: what's here is let go, and whoever reads it has to come in afresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMuch;

/// What each one takes besides its text, about: many short ones aren't free.
const EACH: usize = 64;

/// What waits for one line, from people known by `K`.
#[derive(Debug)]
pub struct Waits<K> {
    most: usize,
    bytes: usize,
    /// How many ever came: each has its number, which is its place in the order.
    came: u64,
    says: VecDeque<(u64, Arc<str>)>,
    /// The newest from each.
    nows: BTreeMap<K, (u64, Arc<str>)>,
    /// The last one that said how things are.
    state: Option<u64>,
    /// Too much waited once: this line is over.
    over: bool,
}

impl<K: Ord> Waits<K> {
    /// For `most` bytes, with a little counted for each one on top of its text.
    pub fn new(most: usize) -> Waits<K> {
        Waits {
            most,
            bytes: 0,
            came: 0,
            says: VecDeque::new(),
            nows: BTreeMap::new(),
            state: None,
            over: false,
        }
    }

    /// `text` arrives, after all that came before it.
    pub fn say(&mut self, text: Arc<str>) -> Result<(), TooMuch> {
        let number = self.count(&text)?;
        self.says.push_back((number, text));
        Ok(())
    }

    /// As [`Self::say`], for how things are: with nothing in between, the one before it is
    /// news to nobody.
    pub fn state(&mut self, text: Arc<str>) -> Result<(), TooMuch> {
        let last = self.says.back().map(|(number, _)| *number);
        if last.is_some() && last == self.state && last == Some(self.came) {
            let before = self.says.pop_back();
            self.uncount(before);
        }
        self.say(text)?;
        self.state = Some(self.came);
        Ok(())
    }

    /// Where `from` stands now. An older one that still waits is let go.
    pub fn now(&mut self, from: K, text: Arc<str>) -> Result<(), TooMuch> {
        self.forget(&from);
        let number = self.count(&text)?;
        self.nows.insert(from, (number, text));
        Ok(())
    }

    /// `from` is gone: where they stood is news to nobody.
    pub fn forget(&mut self, from: &K) {
        let stood = self.nows.remove(from);
        self.uncount(stood);
    }

    /// The next ones in order, `most` bytes of them or a single one that is longer.
    pub fn take(&mut self, most: usize) -> Vec<Arc<str>> {
        let (mut taken, mut bytes) = (Vec::new(), 0);
        while let Some((is_now, size)) = self.first() {
            if !taken.is_empty() && bytes + size > most {
                break;
            }
            bytes += size;
            let next = match is_now {
                true => self.pop_now(),
                false => self.says.pop_front(),
            };
            taken.extend(next.as_ref().map(|(_, text)| text.clone()));
            self.uncount(next);
        }
        taken
    }

    /// Whether no more than `most` bytes would wait, with `bytes` of text more.
    pub fn has_room(&self, bytes: usize, most: usize) -> bool {
        self.bytes + bytes + EACH <= most
    }

    pub fn is_empty(&self) -> bool {
        self.says.is_empty() && self.nows.is_empty()
    }

    /// Whether the next one is a `now`, and how long it is.
    fn first(&self) -> Option<(bool, usize)> {
        let say = self.says.front().map(|(n, text)| (*n, false, text.len()));
        let nows = self.nows.values();
        let now = nows.map(|(n, text)| (*n, true, text.len())).min();
        let (_, is_now, size) = [say, now].into_iter().flatten().min()?;
        Some((is_now, size))
    }

    /// Out of the few there are, the one that came first.
    fn pop_now(&mut self) -> Option<(u64, Arc<str>)> {
        let mut first = None;
        let least = self.nows.values().map(|(number, _)| *number).min();
        self.nows.retain(|_, now| {
            let is_first = Some(now.0) == least;
            if is_first {
                first = Some((now.0, now.1.clone()));
            }
            !is_first
        });
        first
    }

    fn count(&mut self, text: &str) -> Result<u64, TooMuch> {
        let bytes = self.bytes + text.len() + EACH;
        if self.over || bytes > self.most {
            self.says = VecDeque::new();
            self.nows = BTreeMap::new();
            self.bytes = 0;
            self.over = true;
            return Err(TooMuch);
        }
        self.bytes = bytes;
        self.came += 1;
        Ok(self.came)
    }

    fn uncount(&mut self, gone: Option<(u64, Arc<str>)>) {
        self.bytes -= gone.map_or(0, |(_, text)| text.len() + EACH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(waits: &mut Waits<u8>) -> Vec<String> {
        let all = waits.take(usize::MAX);
        assert!(waits.is_empty());
        all.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn everything_said_comes_in_order_and_of_now_only_the_newest() {
        let mut waits = Waits::new(10_000);
        waits.now(1, "1 at a".into()).unwrap();
        waits.say("door".into()).unwrap();
        waits.now(2, "2 at x".into()).unwrap();
        waits.now(1, "1 at b".into()).unwrap();
        waits.say("card".into()).unwrap();
        waits.now(2, "2 at y".into()).unwrap();
        // Nobody hears where somebody stood before what they said meanwhile.
        assert_eq!(taken(&mut waits), ["door", "1 at b", "card", "2 at y"]);
        waits.now(1, "1 at c".into()).unwrap();
        assert_eq!(taken(&mut waits), ["1 at c"]);
    }

    #[test]
    fn where_somebody_stands_never_piles_up() {
        let mut waits = Waits::new(2 * (100 + EACH));
        for _ in 0..10_000 {
            waits.now(1, "x".repeat(100).into()).unwrap();
            waits.now(2, "y".repeat(100).into()).unwrap();
        }
        assert_eq!(taken(&mut waits).len(), 2);
    }

    #[test]
    fn only_so_much_waits() {
        let mut waits = Waits::<u8>::new(3 * (100 + EACH));
        let text: Arc<str> = "x".repeat(100).into();
        for _ in 0..3 {
            waits.say(text.clone()).unwrap();
        }
        assert_eq!(waits.say("".into()), Err(TooMuch), "just above");
        // All of it is let go at once, and nothing more is kept for a line that's over.
        assert!(waits.is_empty());
        assert_eq!(waits.say("".into()), Err(TooMuch));
        assert_eq!(waits.now(1, "".into()), Err(TooMuch));
    }

    #[test]
    fn it_says_how_much_more_fits() {
        let mut waits = Waits::<u8>::new(10_000);
        waits.say("x".repeat(100).into()).unwrap();
        let most = 100 + EACH + 50 + EACH;
        assert!(waits.has_room(50, most));
        assert!(!waits.has_room(51, most), "just above");
        waits.take(1);
        assert!(waits.has_room(51, most));
    }

    #[test]
    fn whats_taken_makes_room() {
        let mut waits = Waits::<u8>::new(2 * (100 + EACH));
        let text: Arc<str> = "x".repeat(100).into();
        for _ in 0..50 {
            waits.say(text.clone()).unwrap();
            waits.now(1, text.clone()).unwrap();
            assert_eq!(waits.take(usize::MAX).len(), 2);
        }
    }

    #[test]
    fn a_little_at_a_time_and_never_nothing() {
        let mut waits = Waits::<u8>::new(10_000);
        for text in ["aaaa", "bbbb", "cccc", "a longer one", "d"] {
            waits.say(text.into()).unwrap();
        }
        let next = |waits: &mut Waits<u8>| waits.take(8).join(" ");
        assert_eq!(next(&mut waits), "aaaa bbbb");
        assert_eq!(next(&mut waits), "cccc");
        assert_eq!(next(&mut waits), "a longer one", "alone");
        assert_eq!(next(&mut waits), "d");
        assert_eq!(next(&mut waits), "");
    }

    #[test]
    fn how_things_are_takes_the_place_of_how_they_were() {
        let mut waits = Waits::<u8>::new(10_000);
        waits.state("one here".into()).unwrap();
        waits.state("two here".into()).unwrap();
        waits.say("hello from two".into()).unwrap();
        waits.state("three here".into()).unwrap();
        waits.state("one here".into()).unwrap();
        // Not before what was said meanwhile: nobody is heard of before they're there.
        assert_eq!(
            taken(&mut waits),
            ["two here", "hello from two", "one here"]
        );
        waits.state("two here".into()).unwrap();
        waits.now(1, "at a".into()).unwrap();
        waits.state("one here".into()).unwrap();
        assert_eq!(taken(&mut waits), ["two here", "at a", "one here"]);
    }

    #[test]
    fn where_somebody_stood_goes_with_them_and_what_they_said_stays() {
        let mut waits = Waits::new(10_000);
        waits.say("bye".into()).unwrap();
        waits.now(1, "1 at a".into()).unwrap();
        waits.now(2, "2 at x".into()).unwrap();
        waits.forget(&1);
        assert_eq!(taken(&mut waits), ["bye", "2 at x"]);
    }
}
