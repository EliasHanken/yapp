//! Asking people in a channel to a game (`games.card.v1`,
//! docs/plans/2026-12-30-play-from-chat.md): a message that carries a game, whose **Play** gives
//! whoever presses it a place at its table ([`crate::game_seats`]).
//!
//! - `POST /v1/channels/{id}/play-cards` ([`NewPlayCard`]): send one, in a community's channel,
//!   for whoever may write and play there. Answers the message.
//! - `POST /v1/channels/{id}/messages/{message_id}/play`: take a place, from a device with a
//!   gateway connection. Answers [`PlayResponse`], also when there's no place to have. What it
//!   refuses is what `PUT /v1/games/seat` does.
//!
//! The card stands on the message as [`MessageDto::play`](crate::http::MessageDto::play), and
//! `play_card.changed` ([`PlayCardChange`]) comes as it changes. It doesn't say who plays: an app
//! knows from the seats who sits at its table, and nobody else is told.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, GameId, GameLabel, GameTableId, MessageId};

use crate::game_seats::{GameSeatDto, SeatGameDto};

/// `POST /v1/channels/{id}/play-cards`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPlayCard {
    /// As for any message: sent again with the same one, it's the same message.
    pub client_message_id: ClientMessageId,
    pub game_id: GameId,
    /// What the asker says with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
}

/// The game on a message. An app says what of these is true first:
///
/// 1. As many sit at `table` as the game has places: **full**.
/// 2. It `began` and somebody sits there: they **play**.
/// 3. It `began` and nobody does: it's **over**.
/// 4. It's past `until`: **too old**.
/// 5. Whoever sent it waits there, or sits at that game in the channel: they **want to play**.
/// 6. They **left the board**. Play still works, and whoever presses waits for them.
///
/// Play gives a place in 2, 5 and 6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayCardDto {
    pub game: SeatGameDto,
    /// The table Play leads to now, which may be gone: then nobody sits there. None: nobody has
    /// sat down yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<GameTableId>,
    /// Until when one can say yes to it. A game that began goes on after.
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
    /// Two or more have sat at `table`.
    pub began: bool,
}

/// What Play did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayResponse {
    /// As it is now, at the message's revision `rev`.
    pub card: PlayCardDto,
    pub rev: u64,
    /// Your seat. None: there was no place to have, and the card says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<GameSeatDto>,
}

/// What `play_card.changed` carries. Apply it only if `rev` is newer than the message you hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayCardChange {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
    pub rev: u64,
    pub card: PlayCardDto,
}

/// The text of a card's message, for apps that know no cards: the game, then what the asker
/// says. Not the asker's name, which stands beside every message and may change.
pub fn body(game: &GameLabel, words: &str) -> String {
    match words.trim() {
        "" => format!("{}.", asks(game)),
        words => format!("{}: {words}", asks(game)),
    }
}

/// What the asker says in a message with such a [`body`], if anything.
pub fn words<'a>(game: &GameLabel, body: &'a str) -> Option<&'a str> {
    let said = body.strip_prefix(&asks(game))?.strip_prefix(": ")?;
    Some(said).filter(|said| !said.is_empty())
}

fn asks(game: &GameLabel) -> String {
    format!("Wants to play {}", game.as_str())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_words_come_back_out_of_the_text() {
        let game = GameLabel::parse("Chess: Night").unwrap();
        let said = body(&game, "  @bo one before dinner?\n");
        assert_eq!(said, "Wants to play Chess: Night: @bo one before dinner?");
        assert_eq!(words(&game, &said), Some("@bo one before dinner?"));
        let bare = body(&game, " ");
        assert_eq!(bare, "Wants to play Chess: Night.");
        assert_eq!(words(&game, &bare), None);
    }
}
