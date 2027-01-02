//! Asking people in a channel to a game (`games.card.v1`,
//! docs/plans/2026-12-30-play-from-chat.md): a message that carries one, and taking a place at
//! its table by it.
//!
//! What's stored is the game, the table Play leads to and whether a game began there: not who
//! plays, which only the hub knows, while they sit ([`crate::hub`]). So nothing here has to be
//! put right after a restart.
//!
//! A change to a card holds its channel's row, as every change in a channel does, and takes its
//! next revision. So of two who find the table gone, the second is led to the first one's.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, GameId, GameLabel, GameTableId, MessageBody, MessageId, SessionId, UserId,
};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_protocol::games::GameKind;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, RateLimitKind};
use yapp_protocol::play_cards::{
    self as wire, NewPlayCard, PlayCardChange, PlayCardDto, PlayResponse,
};

use super::http::Turn;
use super::seats;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::chat;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::hub::{Asked, GameSeatRefused, HeldGameSeat, WantedTable};
use crate::messaging::{self, Content};

/// How long one can say yes to it, in minutes.
const LASTS_MINUTES: i32 = 60;

/// The `play` column of `select_messages!`: the game on the message `m` as JSON, or NULL.
macro_rules! card_column {
    () => {
        "(SELECT json_build_object('game', p.game_id, 'name', p.game_name, 'places', p.places, \
             'table', p.table_id, 'until_ms', (extract(epoch FROM p.until) * 1000)::bigint, \
             'began', p.began) \
         FROM play_cards p WHERE p.message_id = m.id) AS play"
    };
}
pub(crate) use card_column;

/// A card as [`card_column`] reads it.
#[derive(Debug, Deserialize)]
pub(crate) struct StoredCard {
    game: Uuid,
    name: String,
    places: Option<i16>,
    table: Option<Uuid>,
    until_ms: i64,
    began: bool,
}

impl StoredCard {
    pub(crate) fn into_dto(self) -> Result<PlayCardDto, AppError> {
        let odd = |e: String| AppError::Internal(anyhow::anyhow!("stored play card: {e}"));
        let until = i128::from(self.until_ms) * 1_000_000;
        Ok(PlayCardDto {
            game: SeatGameDto {
                id: GameId::from_uuid(self.game),
                name: GameLabel::parse(&self.name).map_err(|e| odd(e.to_string()))?,
                kind: GameKind::Web,
                places: super::read_places(self.places)?,
            },
            table: self.table.map(GameTableId::from_uuid),
            until: OffsetDateTime::from_unix_timestamp_nanos(until)
                .map_err(|e| odd(e.to_string()))?,
            began: self.began,
        })
    }
}

/// A card to post: a game that's on the server's list and can be played in that channel.
#[derive(Debug, Clone)]
pub(crate) struct CheckedCard {
    pub(crate) body: MessageBody,
    game: SeatGameDto,
}

/// Store `card` for the new `message`, in the post's transaction.
pub(crate) async fn create(
    tx: &mut PgConnection,
    message: MessageId,
    card: &CheckedCard,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO play_cards (message_id, game_id, game_name, places, until) \
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))",
    )
    .bind(message.as_uuid())
    .bind(card.game.id.as_uuid())
    .bind(card.game.name.as_str())
    .bind(card.game.places.map(i16::from))
    .bind(LASTS_MINUTES)
    .execute(tx)
    .await?;
    Ok(())
}

/// The text of a message with a card is the server's: apps from before cards know the game by it.
pub(crate) async fn refuse_edit(tx: &mut PgConnection, message: MessageId) -> Result<(), AppError> {
    let shows_one: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM play_cards WHERE message_id = $1)")
            .bind(message.as_uuid())
            .fetch_one(tx)
            .await?;
    match shows_one {
        true => Err(AppError::InvalidRequest(
            "this message asks people to a game: delete it and ask again".into(),
        )),
        false => Ok(()),
    }
}

/// An app that shows cards, and can sit down at a table.
fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.games_card && features.games_together && features.games_table {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `POST /v1/channels/{id}/play-cards`: posted as a message, whose limits it has.
pub async fn send(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<NewPlayCard>, JsonRejection>,
) -> Result<(StatusCode, Json<MessageDto>), AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Messages, me)?;
    let card = {
        let mut conn = state.pool.acquire().await?;
        seats::ensure_may_sit(&mut conn, me, channel).await?;
        ensure_community(&mut conn, channel).await?;
        let game = seats::game(&mut conn, req.game_id, channel, features.games_program).await?;
        if game.places == Some(1) {
            return Err(AppError::InvalidRequest(
                "one person plays this game: nobody could join".into(),
            ));
        }
        let words = req.words.as_deref().unwrap_or_default();
        let body = MessageBody::parse(&wire::body(&game.name, words))
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        CheckedCard { body, game }
    };
    let sent = chat::post(
        &state,
        me,
        channel,
        req.client_message_id,
        Content::play(card),
    )
    .await?;
    Ok((sent.status(), Json(sent.message)))
}

/// Conversations come later: there, whom it asks isn't "whoever reads this".
async fn ensure_community(conn: &mut PgConnection, channel: ChannelId) -> Result<(), AppError> {
    let there: Option<bool> =
        sqlx::query_scalar("SELECT workspace_id IS NOT NULL FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_optional(conn)
            .await?;
    match there.ok_or(AppError::NotFound)? {
        true => Ok(()),
        false => Err(AppError::InvalidRequest(
            "people are asked to a game in a community's channel".into(),
        )),
    }
}

/// `POST /v1/channels/{id}/messages/{message_id}/play`: take a place at its table.
pub async fn play(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<PlayResponse>, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let presses = Presses {
        user: session.user.id,
        session: session.session_id,
        turn,
        programs: features.games_program,
    };
    state.limit(RateLimitKind::Games, presses.user)?;
    let playing = async move { press(&state, presses, channel, message).await };
    Ok(Json(to_the_end(playing).await?))
}

/// Who presses Play, from where, and in which turn ([`crate::hub::Hub::game_turn`]).
#[derive(Debug, Clone, Copy)]
struct Presses {
    user: UserId,
    session: SessionId,
    turn: u64,
    /// Their app knows games that have a program.
    programs: bool,
}

/// To be done to its end, as sitting down is ([`seats::sit`]).
async fn press(
    state: &AppState,
    who: Presses,
    channel: ChannelId,
    message: MessageId,
) -> Result<PlayResponse, AppError> {
    let mut tx = state.pool.begin().await?;
    // Before the channel's row is held, so that nobody from outside holds it up.
    seats::ensure_may_sit(&mut tx, who.user, channel).await?;
    let next_rev = messaging::next_rev(&mut tx, channel).await?;
    let mut held = read(&mut tx, channel, message).await?;
    if !held.too_old() && block_between(&mut tx, who.user, held.by).await? {
        // As if its game were over, for them alone: that a block is why isn't said. A game that's
        // over had a table, so this one gets a number too, which leads nowhere.
        held.card.table = Some(GameTableId::new());
        held.card.began = true;
    }
    let id = held.card.game.id;
    let game = seats::game(&mut tx, id, channel, who.programs).await?;
    let asked = Asked {
        by: held.by,
        table: held.card.table,
        places: held.card.game.places.map_or(MOST_AT_A_TABLE, usize::from),
        anew: !held.card.began,
    };
    let hub = &state.hub;
    let seat = match held.too_old() {
        true => None,
        false => {
            let wanted = WantedTable::Asked(asked);
            match hub.sit_at_table(who.user, who.session, channel, game, who.turn, wanted) {
                Ok(seat) => Some(seat),
                // Somebody was quicker, or it's over. The card says so.
                Err(GameSeatRefused::TableFull | GameSeatRefused::NoSuchTable) => None,
                Err(why) => return Err(seats::refused(why)),
            }
        }
    };
    let done = settle(
        state,
        tx,
        channel,
        message,
        held,
        (seat.as_ref(), asked),
        next_rev,
    )
    .await;
    // As in `seats::sit`: what they may do can have changed since it was read, or the game been
    // paused, and nobody may sit at a table that no card leads to. If it can't be read, they
    // may not.
    let may = match &done {
        Ok(_) => still_may(state, who.user, channel, id).await,
        Err(_) => Ok(()),
    };
    if let (Some(seat), true) = (&seat, done.is_err() || may.is_err()) {
        state.hub.end_held_games(&[HeldGameSeat {
            user: who.user,
            channel,
            game: seat.game.id,
            turn: who.turn,
        }]);
    }
    let (card, rev) = done?;
    may?;
    // Another message can lead to that table, and somebody can have come since it was counted.
    sat_down(state, channel, seat.as_ref().and_then(|seat| seat.table)).await;
    Ok(PlayResponse { card, rev, seat })
}

async fn still_may(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
    game: GameId,
) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    seats::ensure_may_sit(&mut conn, user, channel).await?;
    seats::ensure_goes_on(&mut conn, game, channel).await
}

/// Whether one of the two blocked the other.
async fn block_between(tx: &mut PgConnection, a: UserId, b: UserId) -> Result<bool, AppError> {
    let blocked = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_blocks \
         WHERE (blocker_id, blocked_id) IN (($1, $2), ($2, $1)))",
    );
    Ok(blocked
        .bind(a.as_uuid())
        .bind(b.as_uuid())
        .fetch_one(tx)
        .await?)
}

/// A card, under its channel's lock.
struct Held {
    /// Whose message it is.
    by: UserId,
    rev: i64,
    card: PlayCardDto,
    /// By the database's clock.
    late: bool,
}

impl Held {
    /// A game that began goes on: a place that gets free there is free.
    fn too_old(&self) -> bool {
        self.late && !self.card.began
    }
}

/// The card on `message` in `channel`. The caller holds the channel's row.
async fn read(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<Held, AppError> {
    type Row = (Uuid, i64, sqlx::types::Json<StoredCard>, bool);
    let found: Option<Row> = sqlx::query_as(concat!(
        "SELECT m.author_id, m.rev, ",
        card_column!(),
        ", c.until <= clock_timestamp() FROM messages m JOIN play_cards c ON c.message_id = m.id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL"
    ))
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(tx)
    .await?;
    let (by, rev, card, late) = found.ok_or(AppError::NotFound)?;
    Ok(Held {
        by: UserId::from_uuid(by),
        rev,
        card: card.0.into_dto()?,
        late,
    })
}

/// Lead the card to where whoever pressed sits, or to where there was no place for them, and
/// tell the channel if that's news.
async fn settle(
    state: &AppState,
    mut tx: sqlx::PgTransaction<'static>,
    channel: ChannelId,
    message: MessageId,
    held: Held,
    (seat, asked): (Option<&GameSeatDto>, Asked),
    next_rev: i64,
) -> Result<(PlayCardDto, u64), AppError> {
    let was = (held.card.table, held.card.began);
    let now = match (seat, held.too_old()) {
        (Some(seat), _) => (seat.table).map(|table| (table, state.hub.sit_at(table))),
        (None, true) => None,
        (None, false) => state.hub.asked_table(channel, held.card.game.id, asked),
    };
    let mut card = held.card;
    if let Some((table, sit)) = now {
        card.table = Some(table);
        card.began |= sit > 1;
    }
    if (card.table, card.began) == was {
        return Ok((card, held.rev.max(0) as u64));
    }
    sqlx::query("UPDATE play_cards SET table_id = $2, began = $3 WHERE message_id = $1")
        .bind(message.as_uuid())
        .bind(card.table.map(|table| table.as_uuid()))
        .bind(card.began)
        .execute(&mut *tx)
        .await?;
    messaging::take_rev(&mut tx, channel, message, next_rev).await?;
    tx.commit().await?;
    let rev = next_rev.max(0) as u64;
    tell(state, channel, message, rev, card.clone());
    Ok((card, rev))
}

fn tell(state: &AppState, channel: ChannelId, message: MessageId, rev: u64, card: PlayCardDto) {
    let change = PlayCardChange {
        channel_id: channel,
        message_id: message,
        rev,
        card,
    };
    let frame = ServerFrame::PlayCardChanged(Box::new(change));
    state.hub.publish(channel, &frame);
}

/// Somebody sat down at `table` in `channel`: if they aren't alone, the game of every card that
/// leads there began. A failure is logged, as they sit: the card then goes on asking.
pub(super) async fn sat_down(state: &AppState, channel: ChannelId, table: Option<GameTableId>) {
    let Some(table) = table.filter(|table| state.hub.sit_at(*table) > 1) else {
        return;
    };
    if let Err(e) = began(state, channel, table).await {
        tracing::warn!(error = %e, "a message that asks to a game wasn't told that it began");
    }
}

async fn began(state: &AppState, channel: ChannelId, table: GameTableId) -> Result<(), AppError> {
    const WAITING: &str = "SELECT message_id FROM play_cards WHERE table_id = $1 AND NOT began";
    let waits = async |conn: &mut PgConnection| -> sqlx::Result<Vec<Uuid>> {
        let waiting = sqlx::query_scalar(WAITING).bind(table.as_uuid());
        waiting.fetch_all(conn).await
    };
    // Most tables have no card.
    if waits(&mut *state.pool.acquire().await?).await?.is_empty() {
        return Ok(());
    }
    let mut tx = state.pool.begin().await?;
    let mut rev = messaging::next_rev(&mut tx, channel).await?;
    let mut told = Vec::new();
    for message in waits(&mut tx).await?.into_iter().map(MessageId::from_uuid) {
        sqlx::query("UPDATE play_cards SET began = true WHERE message_id = $1")
            .bind(message.as_uuid())
            .execute(&mut *tx)
            .await?;
        messaging::take_rev(&mut tx, channel, message, rev).await?;
        told.push((message, rev, read(&mut tx, channel, message).await?.card));
        rev += 1;
    }
    tx.commit().await?;
    for (message, rev, card) in told {
        tell(state, channel, message, rev.max(0) as u64, card);
    }
    Ok(())
}
