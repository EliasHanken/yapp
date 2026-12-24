//! Play box games (ADR-0019), what the app and the box (`apps/play`) share:
//!
//! - [`pieces`]: what a game is made of. As one file it's a [`package`], like other games.
//! - [`link`]: how the app starts the box, and what they say to each other.
//! - [`picture`]: what a game draws, and the limits on it.
//!
//! `wit/play.wit` is what a game is given and gives. Nothing here runs a game or draws one.

pub mod link;
pub mod picture;
pub mod pieces;

pub use yapp_game_package as package;
