//! Asking people in a channel to a game (`games.card.v1`,
//! docs/plans/2026-12-30-play-from-chat.md): a message that carries a game, and Play on it.
//!
//! The card alone doesn't say who plays: that's known from the seats
//! ([`crate::games::seats`]), and [`CardNow`] puts the two together. Pressing Play goes the way of
//! every seat ([`ClientHandle::begin_game_by_card`]): the place is asked for once the game is
//! open, and said again after a connection that dropped.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, GameId, MessageId, UserId};
use yapp_protocol::game_seats::GameSeatDto;
use yapp_protocol::http::MessageDto;
use yapp_protocol::play_cards::{NewPlayCard, PlayCardChange, PlayCardDto, PlayResponse};

use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// Which card: the message it's on, and who asks with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardAt {
    pub channel: ChannelId,
    pub message: MessageId,
    pub asker: UserId,
}

/// How it stands with a game people were asked to. Whoever adds one, such as how it ended, has
/// a word for it here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    /// Whoever asked waits at the board.
    Waits,
    /// They left the board, and whoever plays waits for them.
    AskerLeft,
    /// They play, and there's room for one more.
    Plays,
    /// They play, and nobody else can.
    Full,
    Over,
    /// Nobody said yes in time.
    TooLate,
    /// Not connected, so nobody knows who's there.
    Unknown,
}

impl CardState {
    /// Whether Play gives a place.
    pub fn has_a_place(self) -> bool {
        matches!(self, Self::Waits | Self::AskerLeft | Self::Plays)
    }
}

/// A card as it stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardNow {
    pub state: CardState,
    /// Two or more have sat at its table.
    pub began: bool,
    /// Who sits at its table, the first to sit down first; without people you've blocked.
    pub players: Vec<UserId>,
    /// How many more sit there.
    pub others: usize,
    /// You sit there, or wait there for whoever you asked, on any of your devices.
    pub you: bool,
}

impl CardNow {
    /// `card` at `at`, with everyone's `seats` as the server says (`None`: not connected).
    fn of(
        at: CardAt,
        card: &PlayCardDto,
        seats: Option<&[GameSeatDto]>,
        me: UserId,
        now: OffsetDateTime,
    ) -> CardNow {
        let late = !card.began && now >= card.until;
        let Some(seats) = seats else {
            return CardNow {
                state: match late {
                    true => CardState::TooLate,
                    false => CardState::Unknown,
                },
                began: card.began,
                players: Vec::new(),
                others: 0,
                you: false,
            };
        };
        let here = |s: &&GameSeatDto| s.channel_id == at.channel && s.game.id == card.game.id;
        let sits = |s: &&GameSeatDto| here(s) && card.table.is_some() && s.table == card.table;
        let mut there: Vec<&GameSeatDto> = seats.iter().filter(sits).collect();
        there.sort_by_key(|s| (s.since, s.user_id));
        let players: Vec<UserId> = there.iter().map(|s| s.user_id).collect();
        let full = (card.game.places).is_some_and(|most| players.len() >= usize::from(most));
        // At a table with room, this card's or not yet: a full one waits for nobody.
        let asker = seats.iter().filter(here).find(|s| s.user_id == at.asker);
        let waits = asker.is_some_and(|asker| {
            let beside = |s: &&GameSeatDto| here(s) && s.table.is_some() && s.table == asker.table;
            let sit = seats.iter().filter(beside).count();
            (card.game.places).is_none_or(|most| sit < usize::from(most))
        });
        let state = match card.began {
            _ if full => CardState::Full,
            true if players.is_empty() => CardState::Over,
            true => CardState::Plays,
            false if late => CardState::TooLate,
            false if waits => CardState::Waits,
            false => CardState::AskerLeft,
        };
        CardNow {
            state,
            began: card.began,
            you: players.contains(&me) || (state == CardState::Waits && me == at.asker),
            players,
            others: 0,
        }
    }

    /// Without the names `hidden` says.
    fn without(mut self, hidden: impl Fn(UserId) -> bool) -> CardNow {
        let all = self.players.len();
        self.players.retain(|user| !hidden(*user));
        self.others += all - self.players.len();
        self
    }
}

/// What this device holds of cards beside the cache.
#[derive(Default)]
pub(crate) struct PlayCards {
    /// Whether the server has them.
    server: AtomicBool,
    /// What the server answered where there was no place to have, and the revision of that:
    /// shown until the card is news. It can say more than the channel is told.
    refused: Mutex<HashMap<MessageId, (u64, PlayCardDto)>>,
}

impl PlayCards {
    fn refused(&self) -> MutexGuard<'_, HashMap<MessageId, (u64, PlayCardDto)>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connected: what was missed meanwhile may be news about any card.
    pub(crate) fn connected(&self, server: bool) {
        self.server.store(server, Ordering::Relaxed);
        self.refused().clear();
    }

    /// The card of `message` at `rev` is known. Whether another one was shown until now.
    fn heard(&self, message: MessageId, rev: u64) -> bool {
        let mut refused = self.refused();
        let old = refused.get(&message).is_some_and(|(held, _)| *held < rev);
        old && refused.remove(&message).is_some()
    }
}

/// A card changed.
pub(crate) async fn changed(sh: &Shared, change: PlayCardChange) -> Result<()> {
    let (message, rev) = (change.message_id, change.rev);
    let shown = sh.play_cards.heard(message, rev);
    if sh.cache.apply_play_card(message, rev, change.card).await? || shown {
        sh.messages_changed(change.channel_id);
    }
    Ok(())
}

/// Press Play on `message` in `channel`. The answer is shown with [`answered`].
pub(crate) async fn press(
    sh: &Shared,
    channel: ChannelId,
    message: MessageId,
) -> std::result::Result<PlayResponse, crate::api::ApiError> {
    let path = format!("/v1/channels/{channel}/messages/{message}/play");
    let nothing = serde_json::Map::new();
    sh.api.ask_json(Method::POST, &path, &nothing).await
}

/// Show what Play on `message` was answered.
pub(crate) async fn answered(
    sh: &Shared,
    channel: ChannelId,
    message: MessageId,
    answer: PlayResponse,
) {
    let PlayResponse { card, rev, seat } = answer;
    let news = match seat {
        Some(_) => {
            let shown = sh.play_cards.refused().remove(&message).is_some();
            let taken = sh.cache.apply_play_card(message, rev, card).await;
            // The frame says the same, and is asked for again if that isn't kept either.
            let taken = taken.inspect_err(|e| tracing::warn!(error = %e, "keeping a card failed"));
            taken.unwrap_or_default() || shown
        }
        None => {
            sh.play_cards.refused().insert(message, (rev, card));
            true
        }
    };
    if news {
        sh.messages_changed(channel);
    }
}

impl ClientHandle {
    /// Whether people can be asked to a game with a message (`games.card.v1`): offer it only
    /// then.
    pub fn server_has_play_cards(&self) -> bool {
        self.shared.play_cards.server.load(Ordering::Relaxed)
    }

    /// Ask the people in `channel` to play `game`, saying `words` with it: the message, once the
    /// server has it. It needs a connection (it isn't queued). Asked again with the same `key`,
    /// as after an answer that got lost, it's sent once.
    pub async fn ask_to_play(
        &self,
        channel: ChannelId,
        key: ClientMessageId,
        game: GameId,
        words: &str,
    ) -> Result<MessageId> {
        if !self.server_has_play_cards() {
            return Err(ClientError::ServerOutdated);
        }
        let words = words.trim();
        let body = NewPlayCard {
            client_message_id: key,
            game_id: game,
            words: (!words.is_empty()).then(|| words.to_owned()),
        };
        let path = format!("/v1/channels/{channel}/play-cards");
        let sent: MessageDto = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        let id = sent.id;
        let delta = self.shared.cache.apply_messages(vec![sent]).await?;
        self.shared.applied(&delta);
        Ok(id)
    }

    /// The card at `at`, `held` as the cache has it, as it stands now: with who sits there, and
    /// what the server said to you alone. [`crate::ClientEvent::MessagesChanged`] and
    /// [`crate::ClientEvent::GameSeatsChanged`] say when that changes, and its `until` does.
    pub fn play_card_now(&self, at: CardAt, held: &PlayCardDto) -> CardNow {
        let refused = self.shared.play_cards.refused().get(&at.message).cloned();
        let card = refused.map(|(_, card)| card);
        let card = card.as_ref().unwrap_or(held);
        let seats = self.seats_in(at.channel);
        let now = OffsetDateTime::now_utc();
        CardNow::of(at, card, seats.as_deref(), self.shared.user.id, now)
            .without(|user| self.shared.blocks.contains(user))
    }

    /// Pretend the server said to you alone that the card on `message` is this one, for an
    /// app's tests and pictures.
    #[cfg(feature = "testing")]
    pub fn pretend_play_card(&self, message: MessageId, card: PlayCardDto) {
        self.shared.play_cards.refused().insert(message, (0, card));
    }

    /// Pretend the server has cards, or not, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_play_cards(&self, has: bool) {
        self.shared.play_cards.connected(has);
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    #![allow(clippy::unwrap_used)]

    use yapp_domain::GameLabel;
    use yapp_protocol::game_seats::SeatGameDto;
    use yapp_protocol::games::GameKind;

    use super::*;

    /// A card for a game of `name`, open for another hour, where nobody sat down yet.
    pub fn a_card(name: &str, places: Option<u8>) -> PlayCardDto {
        PlayCardDto {
            game: SeatGameDto {
                id: GameId::new(),
                name: GameLabel::parse(name).unwrap(),
                kind: GameKind::Web,
                places,
            },
            table: None,
            until: OffsetDateTime::now_utc() + time::Duration::hours(1),
            began: false,
        }
    }
}

#[cfg(test)]
mod tests;
