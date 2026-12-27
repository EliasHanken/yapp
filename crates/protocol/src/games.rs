//! Games (`games.v1`, docs/plans/2026-12-24-web-games.md): those whoever runs the server
//! approved, for everyone signed in. There is no way to offer one from an app.
//!
//! - `GET /v1/games` ([`GameListResponse`]), by name.
//! - `GET /v1/games/{id}/packages/{digest}`: the game's one file. `not_found` once the server
//!   has another version: read the list again.
//!
//! An app plays a package only if its SHA-256 is the digest on the list, and only in a window
//! of its own that has no internet and no session (ADR-0021).

use serde::{Deserialize, Serialize};
use yapp_domain::{AppId, GameDigest, GameId, GameLabel};

/// How a game is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameKind {
    /// Web pages, in the game window.
    Web,
    /// A kind a newer server knows: the app leaves the game out.
    #[serde(other)]
    Unknown,
}

/// A game to play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDto {
    /// Stays the same from one version to the next, and with it what the game kept.
    pub id: GameId,
    pub kind: GameKind,
    pub name: GameLabel,
    /// Who made it.
    pub maker: GameLabel,
    pub version: GameLabel,
    pub licence: GameLabel,
    /// Whoever approved it played it with the keyboard alone.
    #[serde(default)]
    pub by_keyboard: bool,
    /// Of the package, in bytes.
    pub size: u64,
    pub digest: GameDigest,
    /// The app whose program serves the game's tables ([`crate::game_program`]). What the game
    /// keeps on a player's computer is then kept apart for each community, and nothing of a
    /// guest's: the program would know them again by it. An app that doesn't name
    /// `games.program.v1` isn't told of such a game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<AppId>,
}

/// `GET /v1/games`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameListResponse {
    pub games: Vec<GameDto>,
}
