//! Playing together in a channel (`games.together.v1`,
//! docs/plans/2026-12-25-play-together.md): a person sits at one of the server's games
//! ([`crate::games`]) in a channel, and everyone who reads it sees that they play. The game
//! itself runs on their own computer. Of how it goes only what it says in a few words comes
//! through here (**How it goes**, below).
//!
//! - `PUT /v1/games/seat` ([`TakeGameSeatRequest`]): sit down, for whoever may write in the
//!   channel, from a device with a gateway connection. A person has one seat, so this leaves
//!   the one they had; the same seat again changes nothing. Answers [`GameSeatResponse`].
//!   `not_found`: no such channel for you, or no such game. `forbidden`: you may not write
//!   there, its community turned games off, or the game is paused there (its program's app is
//!   disabled in that community, which also ends every seat at it): `message` says which.
//!   `invalid_request`: a forum, no connection, or overtaken: since asking, this device got up
//!   or you sat down again. `conflict`: the channel is full.
//! - `DELETE /v1/games/seat`: get up. `204`, also without a seat; a seat another device of
//!   yours holds stays. It counts for every `PUT` this device sent before it, also one that
//!   is still on its way.
//! - `PUT /v1/games/seat/score` ([`SetGameScoreRequest`]): how it goes for whoever sits there.
//!   `204`. `not_found`: this device has no seat at that game and table. `filtered`: the community's word
//!   filter stops it, and then nothing stands there.
//! - `PUT /v1/workspaces/{id}/games` ([`SetGamesRequest`]): whoever manages the workspace.
//!   What holds now is in [`WorkspaceDto::games_off`](crate::http::WorkspaceDto::games_off).
//!
//! `game.snapshot` comes on connecting, and again when you gain a channel: each replaces
//! everything held. `game.joined` and `game.left` come as it changes.
//! **Tables** (`games.table.v1`, [`crate::game_tables`]): those at the same table can say
//! something to each other. An app that names the feature sits down at one, and `table` in its
//! seat says which. A channel can have several of one game ([`TableWish`]).
//!
//! **How it goes** (`games.score.v1`): a game can say one short thing, "4 of 6 tries", which
//! stands on the person's seat until it says another one or they get up. `game.joined` then
//! comes with the whole seat again. It's the game's word, passed on by the player's own app, and
//! nobody has checked it: an app never shows it as more than that.
//!
//! Nobody's seat is stored: a server that starts again has none. An app isn't told which
//! device holds your seat. It knows what it shows itself, so after each snapshot it says so
//! again: `PUT` or `DELETE`.

use serde::{Deserialize, Deserializer, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, GameId, GameLabel, GameScore, GameTableId, UserId};

use crate::games::GameKind;

/// Someone at a game in a channel. An app shows those at the same game there as one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSeatDto {
    pub user_id: UserId,
    pub channel_id: ChannelId,
    pub game: SeatGameDto,
    /// When they sat down: the order their names stand in.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    /// The table they sit at (`games.table.v1`). None: their app knows no tables. Knowing it
    /// lets nobody in: that takes a seat there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<GameTableId>,
    /// How it goes for them, as the game says it (`games.score.v1`). One this app can't read,
    /// as from a server whose scores may be longer, is none: the seat counts all the same.
    #[serde(
        default,
        deserialize_with = "score_or_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub score: Option<GameScore>,
}

fn score_or_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<GameScore>, D::Error> {
    let said = serde_json::Value::deserialize(d)?;
    Ok(said.as_str().and_then(|text| GameScore::parse(text).ok()))
}

/// The game somebody sits at, with all that's needed to name it: not every app can play
/// games, and the server's list may have changed meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatGameDto {
    pub id: GameId,
    /// From the server's own list, never from the app that sat down.
    pub name: GameLabel,
    pub kind: GameKind,
    /// As [`GameDto::places`](crate::games::GameDto::places).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<u8>,
}

/// `PUT /v1/games/seat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeGameSeatRequest {
    pub channel_id: ChannelId,
    pub game_id: GameId,
    /// At which table, from an app that names `games.table.v1`: an older server refuses the
    /// field. Left out: the one they're at, else the first of that game there with room, else
    /// a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableWish>,
}

/// Which table somebody wants to sit at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableWish {
    /// One of their own, for others to join. Whoever is alone at one already keeps it.
    New,
    /// This one, of the same game in the same channel. `not_found`: there's none.
    /// `conflict`: it's full.
    This(GameTableId),
}

/// The answer to `PUT /v1/games/seat`: the seat as everyone sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSeatResponse {
    pub seat: GameSeatDto,
}

/// `PUT /v1/games/seat/score`, from the device that holds the seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetGameScoreRequest {
    /// The game they sit at: one said of a game they just left changes nothing.
    pub game_id: GameId,
    /// The table in their seat, if it has one: what was said at another, as in the channel they
    /// just left, changes nothing either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<GameTableId>,
    /// `null`: nothing stands there any more.
    pub score: Option<GameScore>,
}

/// `PUT /v1/workspaces/{id}/games`: whether people play together in its channels. Turning
/// it off ends every seat there; everyone still plays on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetGamesRequest {
    pub enabled: bool,
}
