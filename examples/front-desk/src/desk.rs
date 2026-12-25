//! The list: what people need, who's on it, and how long the oldest has waited.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::UserId;

/// The most that can be open at once: more wouldn't fit on a page.
pub const MOST: usize = 40;
/// Up to so many characters: what a row's title takes.
pub const LONGEST: usize = 80;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Desk {
    /// The oldest first.
    pub open: Vec<Request>,
    pub done: u32,
    last_number: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub number: u32,
    pub what: String,
    pub by: UserId,
    #[serde(with = "time::serde::timestamp")]
    pub at: OffsetDateTime,
    /// Who's on it.
    #[serde(default)]
    pub taken: Option<UserId>,
}

/// What a press came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// As they wanted it.
    Fine,
    /// Another has it.
    Theirs,
    /// It isn't on the list any more.
    Gone,
}

impl Desk {
    /// Write down that `by` needs `what`. Answers its number, or `None` if the list is full.
    pub fn ask(&mut self, what: &str, by: UserId, at: OffsetDateTime) -> Option<u32> {
        if self.open.len() >= MOST {
            return None;
        }
        self.last_number += 1;
        self.open.push(Request {
            number: self.last_number,
            what: short(what),
            by,
            at,
            taken: None,
        });
        Some(self.last_number)
    }

    /// `who` takes request `number`. Theirs already is fine too: people press twice.
    pub fn take(&mut self, number: &str, who: UserId) -> Pressed {
        let Some(place) = self.place(number) else {
            return Pressed::Gone;
        };
        match *self.open[place].taken.get_or_insert(who) == who {
            true => Pressed::Fine,
            false => Pressed::Theirs,
        }
    }

    /// `who` is done with request `number`, which they took.
    pub fn finish(&mut self, number: &str, who: UserId) -> Pressed {
        let Some(place) = self.place(number) else {
            return Pressed::Gone;
        };
        if self.open[place].taken != Some(who) {
            return Pressed::Theirs;
        }
        self.open.remove(place);
        self.done += 1;
        Pressed::Fine
    }

    fn place(&self, number: &str) -> Option<usize> {
        let mut open = self.open.iter();
        open.position(|r| r.number.to_string() == number)
    }

    /// Those nobody took yet.
    pub fn waiting(&self) -> impl Iterator<Item = &Request> {
        self.open.iter().filter(|r| r.taken.is_none())
    }

    /// Those somebody is on, with who.
    pub fn taken(&self) -> impl Iterator<Item = (&Request, UserId)> {
        let taken = self.open.iter();
        taken.filter_map(|r| r.taken.map(|who| (r, who)))
    }

    /// Since when the oldest has waited for somebody.
    pub fn oldest(&self) -> Option<OffsetDateTime> {
        self.waiting().map(|r| r.at).min()
    }
}

/// On one line, and cut where it wouldn't fit.
fn short(what: &str) -> String {
    let line = what.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LONGEST {
        return line;
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);

    #[test]
    fn whoever_takes_it_is_the_one_who_ends_it() {
        let (ada, ben, cleo) = (UserId::new(), UserId::new(), UserId::new());
        let mut desk = Desk::default();
        assert_eq!(desk.ask("A key", ada, NOON), Some(1));
        assert_eq!(desk.take("1", ben), Pressed::Fine);
        assert_eq!(desk.take("1", cleo), Pressed::Theirs);
        assert_eq!(desk.finish("1", cleo), Pressed::Theirs);
        // Pressed twice it's still theirs, and not done.
        assert_eq!(desk.take("1", ben), Pressed::Fine);
        assert_eq!((desk.open.len(), desk.done), (1, 0));
        assert_eq!(desk.finish("1", ben), Pressed::Fine);
        assert_eq!(desk.finish("1", ben), Pressed::Gone);
        assert_eq!((desk.open.len(), desk.done), (0, 1));
        // A number is never used again.
        assert_eq!(desk.ask("Another", ada, NOON), Some(2));
    }

    #[test]
    fn only_those_nobody_took_still_wait() {
        let who = UserId::new();
        let mut desk = Desk::default();
        assert_eq!(desk.oldest(), None);
        desk.ask("Old", who, NOON);
        desk.ask("New", who, NOON + Duration::hours(2));
        assert_eq!(desk.oldest(), Some(NOON));
        desk.take("1", who);
        assert_eq!(desk.oldest(), Some(NOON + Duration::hours(2)));
    }

    #[test]
    fn a_long_one_is_cut_and_a_full_list_says_so() {
        let mut desk = Desk::default();
        let who = UserId::new();
        desk.ask(&"é ".repeat(200), who, NOON);
        assert!(desk.open[0].what.chars().count() <= LONGEST);
        while desk.ask("More", who, NOON).is_some() {}
        assert_eq!(desk.open.len(), MOST);
    }
}
