//! How everybody wants their board (section 9 of the plan). The bot only keeps it, under a
//! player's number, and tells it to nobody but them: the page alone uses it, so none of it
//! changes a rule.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::desk::PlayerId;

/// People for one stored value, and how many of those there are.
const TO_A_KEY: usize = 200;
pub const KEYS: usize = 5;

pub fn settings_key(n: usize) -> String {
    format!("chess:settings:{n}")
}

/// What isn't said is as at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct Settings {
    pub premoves: bool,
    /// What a premove is was explained to them.
    pub knows_premoves: bool,
    /// A pawn becomes a queen without a question.
    pub queen: bool,
    pub ask_to_give_up: bool,
    pub ask_moves: bool,
    /// Where a piece can go.
    pub goals: bool,
    pub last: bool,
    /// Letters and numbers at the edge.
    pub names: bool,
    pub board: Board,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Board {
    #[default]
    Calm,
    Strong,
    Warm,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            premoves: true,
            knows_premoves: false,
            queen: false,
            ask_to_give_up: true,
            ask_moves: false,
            goals: true,
            last: true,
            names: true,
            board: Board::Calm,
        }
    }
}

impl Settings {
    /// What's kept: a letter for each that isn't as at first, so that many people fit.
    fn letters(self) -> String {
        let first = Settings::default();
        let all = [
            ('p', self.premoves != first.premoves),
            ('k', self.knows_premoves != first.knows_premoves),
            ('q', self.queen != first.queen),
            ('u', self.ask_to_give_up != first.ask_to_give_up),
            ('m', self.ask_moves != first.ask_moves),
            ('g', self.goals != first.goals),
            ('l', self.last != first.last),
            ('n', self.names != first.names),
            ('s', self.board == Board::Strong),
            ('w', self.board == Board::Warm),
        ];
        let differ = all.iter().filter(|(_, differs)| *differs);
        differ.map(|(letter, _)| *letter).collect()
    }

    /// Those, and the letters of a later program's.
    fn read(letters: &str) -> (Settings, String) {
        let mut settings = Settings::default();
        let mut others = String::new();
        for letter in letters.chars() {
            match letter {
                'p' => settings.premoves = false,
                'k' => settings.knows_premoves = true,
                'q' => settings.queen = true,
                'u' => settings.ask_to_give_up = false,
                'm' => settings.ask_moves = true,
                'g' => settings.goals = false,
                'l' => settings.last = false,
                'n' => settings.names = false,
                's' => settings.board = Board::Strong,
                'w' => settings.board = Board::Warm,
                other => others.push(other),
            }
        }
        (settings, others)
    }
}

type Letters = BTreeMap<PlayerId, String>;

/// Everybody's, in [`KEYS`] parts.
#[derive(Debug, Default)]
pub struct People {
    /// `None`: what's there can't be read, so it isn't written over.
    parts: Vec<Option<Letters>>,
    changed: BTreeSet<usize>,
}

impl People {
    /// What was under each key.
    pub fn read(stored: Vec<Option<Value>>) -> People {
        let part = |(n, value): (usize, Option<Value>)| match value {
            None => Some(Letters::new()),
            Some(value) => serde_json::from_value(value)
                .inspect_err(|_| tracing::error!(n, "settings of chess that can't be read"))
                .ok(),
        };
        People {
            parts: stored.into_iter().enumerate().map(part).collect(),
            changed: BTreeSet::new(),
        }
    }

    fn place(&self, player: &PlayerId) -> Option<usize> {
        let mut parts = self.parts.iter();
        parts.position(|part| part.as_ref().is_some_and(|part| part.contains_key(player)))
    }

    fn letters(&self, player: &PlayerId) -> Option<&String> {
        self.parts[self.place(player)?].as_ref()?.get(player)
    }

    pub fn of(&self, player: &PlayerId) -> Settings {
        let letters = self.letters(player);
        letters.map_or_else(Settings::default, |letters| Settings::read(letters).0)
    }

    /// From now on it's this. With no room left it lasts as long as the page.
    pub fn set(&mut self, player: &PlayerId, settings: Settings) {
        let others = self
            .letters(player)
            .map(|letters| Settings::read(letters).1);
        let letters = settings.letters() + &others.unwrap_or_default();
        if letters.is_empty() {
            return self.forget(player);
        }
        let room = |part: &Option<Letters>| part.as_ref().is_some_and(|p| p.len() < TO_A_KEY);
        let place = self.place(player);
        let Some(place) = place.or_else(|| self.parts.iter().position(room)) else {
            tracing::warn!("no room for more settings of chess");
            return;
        };
        if let Some(part) = &mut self.parts[place]
            && part.insert(player.clone(), letters.clone()) != Some(letters)
        {
            self.changed.insert(place);
        }
    }

    pub fn forget(&mut self, player: &PlayerId) {
        if let Some(place) = self.place(player)
            && let Some(part) = &mut self.parts[place]
        {
            part.remove(player);
            self.changed.insert(place);
        }
    }

    /// A part that has to be written.
    pub fn changed(&self) -> bool {
        !self.changed.is_empty()
    }

    pub fn next(&mut self) -> Option<(usize, Letters)> {
        let n = self.changed.pop_first()?;
        Some((n, self.parts[n].clone()?))
    }

    /// It couldn't be written.
    pub fn again(&mut self, n: usize) {
        self.changed.insert(n);
    }
}
