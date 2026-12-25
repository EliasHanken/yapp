//! The app's end of what a game's page says and hears through `yapp`
//! (docs/plans/2026-12-25-networked-games.md): the table.
//!
//! A page says something, the game's window reads it and writes it on the pipe, and
//! [`super::window`] reads it once more, with a door of its own, before a [`Table`] gets it.
//! What a table says a page hears goes back the same way, through [`Ears`]. The table on the
//! server comes with the next slice and is put in with [`Tables`]. Until then a game talks to
//! nobody: [`Nobody`] is at the table.

use yapp_domain::GameId;
pub use yapp_web_game::link::talk::{Heard, Message, Said, To, Who};

use super::window::Asks;

/// The table one game talks at, for as long as its window is open.
pub trait Table: Send {
    /// The page said this. It's one of the words a page has, and no longer and no more often
    /// than a page may. It's called between two lines of the pipe, so it never waits: one
    /// that has to send something on hands it to a task of its own.
    fn said(&mut self, said: Said);
}

/// Where tables come from: one for each game, as its window opens.
pub trait Tables: Send + Sync {
    /// The table for `game`. What its page should hear goes to `ears`.
    fn open(&self, game: GameId, ears: Ears) -> Box<dyn Table>;
}

/// What a table says to a game's page.
#[derive(Clone)]
pub struct Ears(Asks);

impl Ears {
    pub(super) fn of(asks: Asks) -> Ears {
        Ears(asks)
    }

    /// The page hears this. Of what doesn't fit a page's ears, and of what a window that
    /// doesn't read leaves waiting past a megabyte, nothing arrives: the page hears that it
    /// missed something and comes in afresh ([`Said::Afresh`]).
    pub fn hear(&self, heard: Heard) {
        self.0.hear(heard);
    }
}

/// No table yet: what a page says is counted at the door and goes nowhere.
pub(super) struct Nobody;

impl Tables for Nobody {
    fn open(&self, _game: GameId, _ears: Ears) -> Box<dyn Table> {
        Box::new(Nobody)
    }
}

impl Table for Nobody {
    fn said(&mut self, _said: Said) {}
}

/// A table that says back whatever a page says, as if it came from `seat`: a stand-in for
/// tests, until there's a table on the server.
#[cfg(any(test, feature = "testing"))]
pub struct Echo {
    pub seat: u8,
}

#[cfg(any(test, feature = "testing"))]
impl Tables for Echo {
    fn open(&self, _game: GameId, ears: Ears) -> Box<dyn Table> {
        let from = Who::Seat(self.seat);
        Box::new(Echoes { from, ears })
    }
}

#[cfg(any(test, feature = "testing"))]
struct Echoes {
    from: Who,
    ears: Ears,
}

#[cfg(any(test, feature = "testing"))]
impl Table for Echoes {
    fn said(&mut self, said: Said) {
        let from = self.from;
        self.ears.hear(match said {
            Said::Say { m, .. } => Heard::Say { from, m },
            Said::Now { m } => Heard::Now { from, m },
            // Somebody who comes in afresh is told what there is, which is nothing here.
            Said::Afresh => return,
        });
    }
}
