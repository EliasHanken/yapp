//! `yapp`: the page's one way to say something and to hear something
//! (docs/plans/2026-12-25-networked-games.md). YAPP puts [`SCRIPT`] into every page, so no
//! game ships an old or changed copy.
//!
//! What the page says comes through a [`Door`](yapp_web_game::link::talk::Door) before it's
//! a line on the pipe. What it hears goes down the [`Road`]: an engine listens long after its
//! page is there, and a busy page takes nothing for a while, so what's meant for it waits,
//! up to a megabyte.

use std::collections::VecDeque;

use yapp_web_game::link::talk::{Heard, MAY_WAIT, Who};

/// YAPP's part of the page.
#[cfg_attr(
    not(any(target_os = "macos", windows)),
    expect(dead_code, reason = "no game opens there yet")
)]
pub const SCRIPT: &str = include_str!("yapp.js");

/// How much may be on its way to a page that hasn't taken it yet. More waits here, where it's
/// counted, and not in the web view.
pub const AT_ONCE: usize = 256 * 1024;

/// The script that hands the page one line of what it hears.
pub fn hand(line: &str) -> String {
    format!("__yapp({})", serde_json::Value::String(line.to_owned()))
}

/// One thing a page hears, as the line it gets.
#[derive(Debug)]
struct Kept {
    line: String,
    /// Who it's from, if only the newest of them counts.
    now_from: Option<Who>,
}

/// What a page hears, on its way to it.
#[derive(Debug, Default)]
pub struct Road {
    /// The page said that it listens.
    listens: bool,
    /// A page was here before this one.
    begun: bool,
    /// Bytes handed to the page that it hasn't taken yet.
    on_the_way: usize,
    waits: VecDeque<Kept>,
    waiting: usize,
    /// Something was let go: the page hears that first, and nothing else until then.
    missed: bool,
    let_go: u64,
}

impl Road {
    /// Something for the page. Returns the lines to hand it now, in order.
    pub fn hear(&mut self, heard: Heard) -> Vec<String> {
        let (line, now_from) = (heard.to_line(), heard.now_from());
        if heard == Heard::Missed {
            // The app let something go before it came here: what waits is of no use either.
            self.let_go(0);
        } else if self.missed {
            self.let_go += 1;
        } else {
            if now_from.is_some() {
                self.forget_older(now_from);
            }
            if self.waiting + line.len() > MAY_WAIT {
                self.let_go(1);
            } else {
                self.waiting += line.len();
                self.waits.push_back(Kept { line, now_from });
            }
        }
        self.hand()
    }

    /// A new page begins: nobody listens there yet. One that comes after another knows
    /// nothing of what that one heard, so it comes in afresh.
    pub fn begins(&mut self) {
        self.listens = false;
        // What was handed over and not taken is still on its way: only taking makes room.
        if std::mem::replace(&mut self.begun, true) {
            self.let_go(0);
        }
    }

    /// The page listens from now on.
    pub fn listens(&mut self) -> Vec<String> {
        self.listens = true;
        self.hand()
    }

    /// The page took `bytes` of what was handed to it.
    pub fn taken(&mut self, bytes: usize) -> Vec<String> {
        self.on_the_way = self.on_the_way.saturating_sub(bytes);
        self.hand()
    }

    /// Lets go of all that waits, and of `more` that would have: the page hears that it
    /// missed something before it hears anything else.
    fn let_go(&mut self, more: u64) {
        self.let_go += self.waits.len() as u64 + more;
        self.waits.clear();
        self.waiting = 0;
        self.missed = true;
    }

    /// Of where somebody stands, only the newest waits.
    fn forget_older(&mut self, from: Option<Who>) {
        let waiting = &mut self.waiting;
        self.waits.retain(|kept| {
            let older = kept.now_from == from;
            if older {
                *waiting -= kept.line.len();
            }
            !older
        });
    }

    /// The lines to hand a page that listens, for as long as it keeps up.
    fn hand(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        while self.listens && self.on_the_way < AT_ONCE {
            let line = if std::mem::take(&mut self.missed) {
                Heard::Missed.to_line()
            } else if let Some(kept) = self.waits.pop_front() {
                self.waiting -= kept.line.len();
                kept.line
            } else {
                break;
            };
            self.on_the_way += line.len();
            lines.push(line);
        }
        lines
    }

    /// Bytes that wait here, bytes on their way, and how many messages were let go.
    pub fn counts(&self) -> (usize, usize, u64) {
        (self.waiting, self.on_the_way, self.let_go)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use yapp_web_game::link::talk::{LONGEST_HEARD, Message};

    use super::*;

    fn message(text: &str) -> Message {
        Message::new(&serde_json::Value::String(text.to_owned()).to_string()).unwrap()
    }

    fn say(from: u8, text: &str) -> Heard {
        let (from, m) = (Who::Seat(from), message(text));
        Heard::Say { from, m }
    }

    fn now(from: Who, text: &str) -> Heard {
        let m = message(text);
        Heard::Now { from, m }
    }

    fn lines(heard: &[Heard]) -> Vec<String> {
        heard.iter().map(Heard::to_line).collect()
    }

    /// As much as the page can hear at once.
    fn large(from: u8) -> Heard {
        say(from, &"x".repeat(LONGEST_HEARD - 2))
    }

    #[test]
    fn a_game_that_listens_late_misses_nothing() {
        let mut road = Road::default();
        road.begins();
        let early = [say(1, "who is here"), say(2, "a block"), say(1, "another")];
        for heard in early.clone() {
            assert_eq!(road.hear(heard), [""; 0], "nobody listens yet");
        }
        assert_eq!(road.listens(), lines(&early));
        // From then on it hears at once.
        assert_eq!(road.hear(say(3, "now")), lines(&[say(3, "now")]));
        assert_eq!(road.listens(), [""; 0]);
    }

    #[test]
    fn of_where_somebody_stands_only_the_newest_waits() {
        let mut road = Road::default();
        road.begins();
        let ada = Who::Seat(1);
        let said = [
            now(ada, "at 1"),
            say(2, "a block"),
            now(Who::Program, "noon"),
            now(ada, "at 2"),
            now(ada, "at 3"),
            say(2, "another"),
        ];
        said.into_iter().for_each(|heard| drop(road.hear(heard)));
        let left = [
            say(2, "a block"),
            now(Who::Program, "noon"),
            now(ada, "at 3"),
            say(2, "another"),
        ];
        assert_eq!(road.listens(), lines(&left));
        assert_eq!(road.counts().0, 0);
    }

    #[test]
    fn more_than_may_wait_is_let_go_and_the_page_is_told_so_first() {
        let mut road = Road::default();
        road.begins();
        let fit = MAY_WAIT / large(1).to_line().len();
        (0..fit).for_each(|_| drop(road.hear(large(1))));
        assert!(road.counts().0 <= MAY_WAIT && road.counts().2 == 0);
        // One more: all of it goes, and whatever comes until the page has heard of that.
        drop(road.hear(large(1)));
        drop(road.hear(say(2, "after")));
        assert_eq!(road.counts(), (0, 0, fit as u64 + 2));
        assert_eq!(road.listens(), lines(&[Heard::Missed]));
        assert_eq!(road.hear(say(2, "afresh")), lines(&[say(2, "afresh")]));
    }

    #[test]
    fn a_page_that_doesnt_keep_up_gets_no_more_until_it_takes_some() {
        let mut road = Road::default();
        road.begins();
        assert_eq!(road.listens(), [""; 0]);
        let size = large(1).to_line().len();
        let at_once = AT_ONCE.div_ceil(size);
        let handed: usize = (0..at_once + 3).map(|_| road.hear(large(1)).len()).sum();
        assert_eq!(handed, at_once);
        assert_eq!(road.counts(), (3 * size, at_once * size, 0));
        // It takes one: one more goes, and so on to the last.
        assert_eq!(road.taken(size).len(), 1);
        assert_eq!(road.taken(2 * size).len(), 2);
        assert_eq!(road.taken(size), [""; 0]);
        assert_eq!(road.counts().0, 0);
        // One that takes nothing for good: what waits is let go as before a first `hear`.
        let fit = MAY_WAIT / size + 1;
        (0..at_once + fit).for_each(|_| drop(road.hear(large(1))));
        assert_eq!(road.counts().0, 0);
        assert!(road.counts().2 > 0);
        assert_eq!(road.taken(usize::MAX), lines(&[Heard::Missed]));
    }

    #[test]
    fn saying_that_it_begins_gives_a_page_no_more_at_once() {
        let mut road = Road::default();
        road.begins();
        drop(road.listens());
        let size = large(1).to_line().len();
        let at_once = AT_ONCE.div_ceil(size);
        let handed: usize = (0..at_once + 2).map(|_| road.hear(large(1)).len()).sum();
        assert_eq!(handed, at_once);
        // A page can say these as often as it likes: what it hasn't taken is still on its way.
        for _ in 0..3 {
            road.begins();
            assert_eq!(road.listens(), [""; 0]);
            assert_eq!(road.hear(large(1)), [""; 0]);
            assert_eq!(road.counts().1, at_once * size);
        }
        // Only what it takes makes room, and then it hears that it missed something.
        assert_eq!(road.taken(at_once * size), lines(&[Heard::Missed]));
    }

    #[test]
    fn a_new_page_doesnt_listen_yet_and_comes_in_afresh() {
        let mut road = Road::default();
        road.begins();
        drop(road.listens());
        assert_eq!(road.hear(say(1, "one")).len(), 1);
        // The page loads itself again. What the old one heard is gone with it.
        road.begins();
        assert_eq!(road.hear(say(1, "two")), [""; 0]);
        assert_eq!(road.listens(), lines(&[Heard::Missed]));
        assert_eq!(road.hear(say(1, "three")).len(), 1);
    }

    #[test]
    fn a_line_is_handed_over_as_text_whatever_is_in_it() {
        let line = say(1, "'); alert(1); (' \u{2028} \\ </script>").to_line();
        let script = hand(&line);
        let text = script
            .strip_prefix("__yapp(")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        assert_eq!(serde_json::from_str::<String>(text).unwrap(), line);
        assert!(!script.contains('\n'));
    }
}
