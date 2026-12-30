//! How everybody wants their board (section 9 of the plan). The bot only keeps it, under a
//! player's number, and tells it to nobody but them: the page alone uses it, so none of it
//! changes a rule.
//!
//! One text for each person: a letter for each switch that isn't as at first, `=` with the
//! board if that isn't, and `@` with the day they were last seen, about: `pk=w@20814`. What a
//! later program wrote there stays as it is.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use time::OffsetDateTime;

use super::desk::PlayerId;

/// How many values they're kept in, and people in each.
pub const KEYS: usize = 5;
const TO_A_KEY: usize = 200;
/// How large such a value may get: a little under what storage takes.
const LARGEST: usize = 15 * 1024;
/// With no room left, whoever wasn't seen for so many days gives way.
const LONG_AWAY: i64 = 180;
/// The day somebody was seen is written anew only after so many.
const ABOUT: i64 = 30;

pub fn settings_key(n: usize) -> String {
    format!("chess:settings:{n}")
}

/// Names and values, as a page says them and hears them.
pub type Names = Map<String, Value>;

/// Each switch by its name, its letter, and how it is at first.
const SWITCHES: [(&str, char, bool); 8] = [
    ("premoves", 'p', true),
    // What a premove is was explained to them.
    ("knows_premoves", 'k', false),
    // A pawn becomes a queen without a question.
    ("queen", 'q', false),
    ("ask_to_give_up", 'u', true),
    ("ask_moves", 'm', false),
    // Where a piece can go.
    ("goals", 'g', true),
    ("last", 'l', true),
    // Letters and numbers at the edge.
    ("names", 'n', true),
];

/// The boards beside the first one, [`CALM`].
const BOARDS: [(&str, &str); 2] = [("strong", "s"), ("warm", "w")];
const CALM: &str = "calm";

/// One person's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct One {
    differ: String,
    board: Option<String>,
    day: i64,
}

impl One {
    fn read(value: &Value) -> Option<One> {
        let (rest, day) = value.as_str()?.split_once('@')?;
        let (differ, board) = match rest.split_once('=') {
            Some((differ, board)) => (differ, Some(board.to_owned())),
            None => (rest, None),
        };
        let day = day.parse().ok()?;
        Some(One {
            differ: differ.to_owned(),
            board,
            day,
        })
    }

    fn write(&self) -> Value {
        let board = self.board.iter().map(|board| format!("={board}"));
        let board: String = board.collect();
        format!("{}{board}@{}", self.differ, self.day).into()
    }

    fn names(&self) -> Names {
        let is = |(name, letter, first): &(&str, char, bool)| {
            let is = *first != self.differ.contains(*letter);
            ((*name).to_owned(), is.into())
        };
        let mut all: Names = SWITCHES.iter().map(is).collect();
        let mut boards = BOARDS.iter();
        let board = boards.find(|(_, short)| Some(*short) == self.board.as_deref());
        let board = board.map_or(CALM, |(name, _)| *name);
        all.insert("board".to_owned(), board.into());
        all
    }

    /// What's known of `chosen`. All else stays.
    fn choose(&mut self, chosen: &Names) {
        for (name, letter, first) in SWITCHES {
            let Some(is) = chosen.get(name).and_then(Value::as_bool) else {
                continue;
            };
            let differs = self.differ.contains(letter);
            if (is != first) && !differs {
                self.differ.push(letter);
            } else if is == first {
                self.differ.retain(|had| had != letter);
            }
        }
        let Some(name) = chosen.get("board").and_then(Value::as_str) else {
            return;
        };
        if name == CALM {
            self.board = None;
        } else if let Some((_, short)) = BOARDS.iter().find(|(board, _)| *board == name) {
            self.board = Some((*short).to_owned());
        }
    }

    fn is_as_at_first(&self) -> bool {
        self.differ.is_empty() && self.board.is_none()
    }

    /// Nothing was chosen, only a premove explained.
    fn only_knows(&self) -> bool {
        self.differ == "k" && self.board.is_none()
    }
}

/// What's under one key, by the players' numbers. Read one by one: what can't be read, or
/// will be by a later program, stays as it is.
pub type Part = BTreeMap<String, Value>;

/// Everybody's, in [`KEYS`] parts.
#[derive(Debug, Default)]
pub struct People {
    /// `None`: what's there isn't even that, so it isn't written over.
    parts: Vec<Option<Part>>,
    changed: BTreeSet<usize>,
    /// What guests chose, while they sit there. It's never written: nobody could come back
    /// to it.
    guests: BTreeMap<PlayerId, One>,
}

fn day(now: OffsetDateTime) -> i64 {
    now.unix_timestamp().div_euclid(24 * 60 * 60)
}

impl People {
    /// What was under each key.
    pub fn read(stored: Vec<Option<Value>>) -> People {
        let part = |(n, value): (usize, Option<Value>)| match value {
            None | Some(Value::Null) => Some(Part::new()),
            Some(Value::Object(all)) => Some(all.into_iter().collect()),
            Some(_) => {
                tracing::error!(n, "settings of chess that can't be read");
                None
            }
        };
        People {
            parts: stored.into_iter().enumerate().map(part).collect(),
            changed: BTreeSet::new(),
            guests: BTreeMap::new(),
        }
    }

    fn place(&self, player: &PlayerId) -> Option<usize> {
        let has = |part: &Option<Part>| {
            let part = part.as_ref();
            part.is_some_and(|part| part.contains_key(player.as_str()))
        };
        self.parts.iter().position(has)
    }

    fn one(&self, player: &PlayerId) -> Option<One> {
        let part = self.parts[self.place(player)?].as_ref()?;
        One::read(part.get(player.as_str())?)
    }

    fn put(&mut self, n: usize, player: &PlayerId, one: &One) {
        if let Some(part) = &mut self.parts[n] {
            part.insert(player.as_str().to_owned(), one.write());
            self.changed.insert(n);
        }
    }

    /// `None`: nothing is kept of them, or there was no room. Whoever comes was seen today.
    pub fn of(&mut self, player: &PlayerId, now: OffsetDateTime) -> Option<Names> {
        if player.is_guest() {
            return self.guests.get(player).map(One::names);
        }
        let mut one = self.one(player)?;
        if day(now).saturating_sub(one.day) >= ABOUT
            && let Some(n) = self.place(player)
        {
            one.day = day(now);
            self.put(n, player, &one);
        }
        Some(one.names())
    }

    /// They chose these, and no others. What a later program wrote of them, in a way of its
    /// own, stays: the page keeps what it has.
    pub fn choose(&mut self, player: &PlayerId, chosen: &Names, now: OffsetDateTime) {
        if player.is_guest() {
            if self.guests.len() < TO_A_KEY || self.guests.contains_key(player) {
                self.guests
                    .entry(player.clone())
                    .or_default()
                    .choose(chosen);
            }
            return;
        }
        let before = self.one(player);
        if before.is_none() && self.place(player).is_some() {
            return;
        }
        let mut one = before.clone().unwrap_or_default();
        one.choose(chosen);
        one.day = before.as_ref().map_or(0, |before| before.day);
        if before.as_ref() == Some(&one) || (before.is_none() && one.is_as_at_first()) {
            return;
        }
        if one.is_as_at_first() {
            return self.remove(player);
        }
        one.day = day(now);
        match self.place(player).or_else(|| self.room(&one, day(now))) {
            Some(n) => self.put(n, player, &one),
            None => tracing::warn!("no room for more settings of chess"),
        }
    }

    /// Where one more fits, if need be in the place of somebody who gives way: first of those
    /// who chose nothing, then of those who weren't seen for long.
    fn room(&mut self, new: &One, today: i64) -> Option<usize> {
        let has_room = |part: &Option<Part>| {
            part.as_ref().is_some_and(|part| {
                let size = |(id, value): (&String, &Value)| id.len() + value.to_string().len() + 4;
                part.len() < TO_A_KEY && part.iter().map(size).sum::<usize>() < LARGEST
            })
        };
        if let Some(n) = self.parts.iter().position(has_room) {
            return Some(n);
        }
        if new.only_knows() {
            return None;
        }
        let parts = self.parts.iter().enumerate();
        let all = parts.flat_map(|(n, part)| part.iter().flatten().map(move |one| (n, one)));
        let may_go = all.filter_map(|(n, (id, value))| {
            let one = One::read(value)?;
            let may = one.only_knows() || today.saturating_sub(one.day) >= LONG_AWAY;
            may.then(|| (!one.only_knows(), one.day, n, id.clone()))
        });
        let (_, _, n, id) = may_go.min()?;
        self.parts[n].as_mut()?.remove(&id);
        self.changed.insert(n);
        Some(n)
    }

    /// Those who don't sit anywhere any more, after a restart of the server.
    pub fn guests_are(&mut self, there: impl Fn(&PlayerId) -> bool) {
        self.guests.retain(|guest, _| there(guest));
    }

    pub fn guest_left(&mut self, player: &PlayerId) {
        self.guests.remove(player);
    }

    pub fn remove(&mut self, player: &PlayerId) {
        for (n, part) in self.parts.iter_mut().enumerate() {
            let part = part.as_mut();
            if part.is_some_and(|part| part.remove(player.as_str()).is_some()) {
                self.changed.insert(n);
            }
        }
    }

    /// A part that has to be written.
    pub fn changed(&self) -> bool {
        !self.changed.is_empty()
    }

    pub fn next(&mut self) -> Option<(usize, Part)> {
        let n = self.changed.pop_first()?;
        Some((n, self.parts[n].clone()?))
    }

    /// It couldn't be written.
    pub fn again(&mut self, n: usize) {
        self.changed.insert(n);
    }
}

/// `value` without `player`, if they're in it. What can't be taken apart goes as a whole.
pub fn without(value: &Value, player: &PlayerId) -> Option<Value> {
    if let Value::Object(all) = value
        && all.contains_key(player.as_str())
    {
        let mut all = all.clone();
        all.remove(player.as_str());
        let all = Value::Object(all);
        return Some(without(&all, player).unwrap_or(all));
    }
    names(value, player).then_some(Value::Null)
}

/// Whether their number is anywhere in it, and not only the beginning of a longer one. In a
/// text that was to be JSON it stands in quotes.
pub fn names(value: &Value, player: &PlayerId) -> bool {
    let id = player.as_str();
    match value {
        Value::String(text) => text == id || text.contains(&format!("\"{id}\"")),
        Value::Array(all) => all.iter().any(|one| names(one, player)),
        Value::Object(all) => all.iter().any(|(key, one)| key == id || names(one, player)),
        _ => false,
    }
}
