//! The rules, tried without a server and without waiting. The long counts and the 100,000
//! games are ignored; from the repository's root, in a few minutes:
//!
//! ```sh
//! cargo test -p yapp-official-bots --lib \
//!   --config 'profile.dev.package.yapp-official-bots.opt-level=3' \
//!   --config 'profile.dev.package.cozy-chess.opt-level=3' -- --ignored chess
//! ```
#![allow(clippy::unwrap_used)]

mod away;
mod board;
mod clocks;
#[cfg(unix)]
mod computers;
mod desk;
mod ends;
#[cfg(unix)]
mod engine;
mod known;
mod line;
mod openings;
mod random;
mod run;
mod typed;
mod written;

use std::time::Duration;

use time::OffsetDateTime;
use time::macros::datetime;

use super::clock::{BEAT, Limit};
use super::game::{End, Game, Refused, Why};
use super::position::{Position, Side};

const START: OffsetDateTime = datetime!(2026-12-27 12:00 UTC);
const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);

/// A game, and what time it is there.
struct Table {
    game: Game,
    now: OffsetDateTime,
}

impl Table {
    fn new() -> Table {
        Table::of(Game::new(Limit::Five, START))
    }

    /// Both have moved.
    fn begun() -> Table {
        let mut table = Table::new();
        table.all("e4 e5");
        table
    }

    fn at(fen: &str) -> Table {
        Table::of(Game::at(fen, Limit::Five, START))
    }

    fn of(game: Game) -> Table {
        Table { game, now: START }
    }

    /// Whoever's turn it is plays `typed`, at once.
    fn play(&mut self, typed: &str) -> Result<String, Refused> {
        let (side, ply) = (self.game.turn(), self.game.ply());
        let played = self.game.play(side, ply, typed, self.now)?;
        Ok(played.said.clone())
    }

    fn all(&mut self, moves: &str) {
        for typed in moves.split_whitespace() {
            if let Err(why) = self.play(typed) {
                panic!("{typed} at half move {}: {why:?}", self.game.ply());
            }
        }
    }

    /// Time passes as it does for a bot that runs.
    fn wait(&mut self, long: Duration) {
        let until = self.now + long;
        while self.now < until {
            self.now = until.min(self.now + BEAT);
            self.game.tick(self.now);
        }
    }

    /// How it ended: why, whose doing, and who won.
    fn ended(&self) -> Option<(Why, Option<Side>, Option<Side>)> {
        let End { why, loser, winner } = self.game.ended()?;
        Some((why, loser, winner))
    }
}

fn may(position: &Position, mv: &str) -> bool {
    position.moves().iter().any(|m| m.to_string() == mv)
}
