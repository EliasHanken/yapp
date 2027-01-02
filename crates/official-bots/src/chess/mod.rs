//! Chess for two (docs/plans/2026-12-26-chess.md). The bot has the board, the clocks and
//! the rules; its page (games/chess) draws and asks. `examples/chess_table.rs` plays it
//! without a server.
//!
//! All but [`run`] and [`line`] know no server and no time of their own, so each test is over in a moment.
//!
//! - [`position`]: one position, and what may be played in it.
//! - [`notation`]: a move as somebody types it, or why it isn't one.
//! - [`clock`]: both clocks, and what happens to them when somebody is away.
//! - [`game`]: a game from the first move to any of its ends.
//! - [`saved`]: a game written down and read again.
//! - [`desk`]: who plays whom at which table, and what each of them hears.
//! - [`words`]: what a page says and hears.
//! - [`live`]: how the games are kept, so that they outlive a stop of the bot.
//! - [`settings`]: how everybody wants their board.
//! - [`run`]: the desk with a clock and somewhere to keep things.
//! - [`line`]: the bot, at YAPP's tables.
//! - [`engine`]: five computers to play, by an engine beside the bot.
//! - [`openings`]: how each of the five likes to begin.
//! - [`page`]: its page, as the server offers it.

mod clock;
mod desk;
mod engine;
mod game;
mod line;
mod live;
mod notation;
mod openings;
mod page;
mod position;
mod run;
mod saved;
mod settings;
#[cfg(test)]
mod tests;
mod words;

pub use desk::{Event, PlayerId, Someone, Word};
pub use engine::{Computer, Engines, Nobody, Opponent, Silent};
pub use line::CHESS;
pub use position::Move;
pub use run::{Keeps, play};
