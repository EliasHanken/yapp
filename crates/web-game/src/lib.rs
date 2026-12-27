//! Web games (ADR-0021), what the server, the app and the game's window share:
//!
//! - [`page`]: what a web game is made of. As one file it's a [`package`], like other games.
//! - [`link`]: how the app starts the window, and the few words they say to each other.
//! - [`waits`]: what waits for one player's line at a game's table.
//! - [`held`]: in which web views the walls round a game have held.
//!
//! Nothing here shows a page.

pub mod held;
pub mod link;
pub mod page;
pub mod waits;

pub use yapp_game_package as package;
