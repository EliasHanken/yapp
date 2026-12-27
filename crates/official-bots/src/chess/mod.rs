//! Chess for two (docs/plans/2026-12-26-chess.md). So far only its rules: no bot, no page,
//! nothing that people see. They know no server and no time of their own, so each test is
//! over in a moment.
//!
//! - [`position`]: one position, and what may be played in it.
//! - [`notation`]: a move as somebody types it, or why it isn't one.
//! - [`clock`]: both clocks, and what happens to them when somebody is away.
//! - [`game`]: a game from the first move to any of its ends.
//! - [`saved`]: a game written down and read again.

mod clock;
mod game;
mod notation;
mod position;
mod saved;
#[cfg(test)]
mod tests;
