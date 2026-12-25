//! The list: what people need, who's on it, and how long the oldest has waited.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    Taken,
    /// Done: what it was, and who asked.
    Done(String, UserId),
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

    /// `who` pressed at request `number`: they take it, or it's done if they had it.
    pub fn press(&mut self, number: &str, who: UserId) -> Pressed {
        let found = self
            .open
            .iter()
            .position(|r| r.number.to_string() == number);
        let Some(place) = found else {
            return Pressed::Gone;
        };
        let request = &mut self.open[place];
        match request.taken {
            None => {
                request.taken = Some(who);
                Pressed::Taken
            }
            Some(taken) if taken == who => {
                let request = self.open.remove(place);
                self.done += 1;
                Pressed::Done(request.what, request.by)
            }
            Some(_) => Pressed::Theirs,
        }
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

    /// How long the oldest has waited for somebody.
    pub fn longest_wait(&self, now: OffsetDateTime) -> Option<Duration> {
        let oldest = self.waiting().map(|r| r.at).min()?;
        Some((now - oldest).max(Duration::ZERO))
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
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);

    #[test]
    fn whoever_takes_it_is_the_one_who_ends_it() {
        let (ada, ben, cleo) = (UserId::new(), UserId::new(), UserId::new());
        let mut desk = Desk::default();
        assert_eq!(desk.ask("A key", ada, NOON), Some(1));
        assert_eq!(desk.press("1", ben), Pressed::Taken);
        assert_eq!(desk.press("1", cleo), Pressed::Theirs);
        assert_eq!(desk.press("1", ben), Pressed::Done("A key".into(), ada));
        assert_eq!(desk.press("1", ben), Pressed::Gone);
        assert_eq!((desk.open.len(), desk.done), (0, 1));
        // A number is never used again.
        assert_eq!(desk.ask("Another", ada, NOON), Some(2));
    }

    #[test]
    fn only_those_nobody_took_still_wait() {
        let who = UserId::new();
        let mut desk = Desk::default();
        assert_eq!(desk.longest_wait(NOON), None);
        desk.ask("Old", who, NOON);
        desk.ask("New", who, NOON + Duration::hours(2));
        let later = NOON + Duration::hours(3);
        assert_eq!(desk.longest_wait(later), Some(Duration::hours(3)));
        desk.press("1", who);
        assert_eq!(desk.longest_wait(later), Some(Duration::hours(1)));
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
