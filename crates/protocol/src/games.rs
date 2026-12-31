//! Games (`games.v1`, docs/plans/2026-12-24-web-games.md): those whoever runs the server
//! approved, for everyone signed in. There is no way to offer one from an app.
//!
//! - `GET /v1/games` ([`GameListResponse`]), by name.
//! - `GET /v1/games/{id}/packages/{digest}`: the game's one file. `not_found` once the server
//!   has another version: read the list again. If the request's `Accept-Encoding` names `gzip`,
//!   it may come packed, with `Content-Encoding: gzip`. `size` and the digest are those of what
//!   comes out.
//!
//! An app plays a package only if its SHA-256 is the digest on the list, and only in a window
//! of its own that has no internet and no session (ADR-0021).

use serde::{Deserialize, Serialize};
use yapp_domain::{AppId, GameDigest, GameId, GameLabel, WorkspaceId};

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
    /// How many can play at one table, if its maker says. More may sit there and look on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<u8>,
    /// Of the package, in bytes.
    pub size: u64,
    pub digest: GameDigest,
    /// The app whose program serves the game's tables ([`crate::game_program`]). What the game
    /// keeps on a player's computer is then kept apart for each community, and nothing of a
    /// guest's: the program would know them again by it. An app that doesn't name
    /// `games.program.v1` isn't told of such a game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<AppId>,
    /// Your communities that have the game, for one that comes with the server and is played
    /// only where its bot was added. Left out for a game that's everywhere. Older apps don't
    /// know it, and offer the game everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_in: Option<Vec<WorkspaceId>>,
    /// The page is the one built into this server's program, byte for byte, and its program is
    /// YAPP's own bot: the server compares the package's digest, and nothing a game says of
    /// itself counts. Left out if not, and by servers from before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comes_with_server: bool,
}

impl GameDto {
    /// Whether it can be played in `community`; `None` is a conversation, or nowhere yet.
    pub fn is_in(&self, community: Option<WorkspaceId>) -> bool {
        match &self.only_in {
            None => true,
            Some(those) => community.is_some_and(|here| those.contains(&here)),
        }
    }
}

/// `GET /v1/games`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameListResponse {
    pub games: Vec<GameDto>,
}
