#![allow(clippy::unwrap_used)]

use yapp_domain::GameTableId;

use super::testing::a_card;
use super::*;

fn at() -> CardAt {
    CardAt {
        channel: ChannelId::new(),
        message: MessageId::new(),
        asker: UserId::new(),
    }
}

/// `user` at `table` of `card`'s game in `channel`, the `n`th to sit down.
fn seat(
    user: UserId,
    channel: ChannelId,
    card: &PlayCardDto,
    table: GameTableId,
    n: i64,
) -> GameSeatDto {
    GameSeatDto {
        user_id: user,
        channel_id: channel,
        game: card.game.clone(),
        since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(n),
        table: Some(table),
        score: None,
    }
}

fn state(at: CardAt, card: &PlayCardDto, seats: &[GameSeatDto]) -> CardState {
    let now = OffsetDateTime::now_utc();
    CardNow::of(at, card, Some(seats), UserId::new(), now).state
}

#[test]
fn a_card_goes_from_waiting_to_playing_to_over() {
    let at = at();
    let (table, bo) = (GameTableId::new(), UserId::new());
    let mut card = a_card("Chess", Some(2));
    assert_eq!(state(at, &card, &[]), CardState::AskerLeft, "not there yet");
    card.table = Some(table);
    let asker = seat(at.asker, at.channel, &card, table, 1);
    let other = seat(bo, at.channel, &card, table, 2);
    let waits = [asker.clone()];
    assert_eq!(state(at, &card, &waits), CardState::Waits);
    assert_eq!(
        state(at, &card, std::slice::from_ref(&other)),
        CardState::AskerLeft
    );
    card.began = true;
    assert_eq!(state(at, &card, &[asker.clone(), other]), CardState::Full);
    assert_eq!(state(at, &card, &waits), CardState::Plays, "one got up");
    assert_eq!(state(at, &card, &[]), CardState::Over);
}

#[test]
fn a_game_that_began_goes_on_after_the_hour_and_nothing_else_does() {
    let at = at();
    let table = GameTableId::new();
    let card = PlayCardDto {
        table: Some(table),
        until: OffsetDateTime::now_utc() - time::Duration::seconds(1),
        ..a_card("Chess", Some(2))
    };
    let waits = [seat(at.asker, at.channel, &card, table, 1)];
    assert_eq!(state(at, &card, &waits), CardState::TooLate);
    let began = PlayCardDto {
        began: true,
        ..card
    };
    assert_eq!(state(at, &began, &waits), CardState::Plays);
}

#[test]
fn whoever_asked_waits_also_before_the_card_leads_to_their_table() {
    let at = at();
    let card = a_card("Chess", Some(2));
    let elsewhere = seat(at.asker, ChannelId::new(), &card, GameTableId::new(), 1);
    assert_eq!(state(at, &card, &[elsewhere]), CardState::AskerLeft);
    let here = seat(at.asker, at.channel, &card, GameTableId::new(), 1);
    assert_eq!(state(at, &card, &[here]), CardState::Waits);
}

/// You asked twice, or play with somebody already.
#[test]
fn whoever_asked_waits_only_where_theres_room_and_is_there_themselves() {
    let at = at();
    let card = a_card("Chess", Some(2));
    let table = GameTableId::new();
    let asker = seat(at.asker, at.channel, &card, table, 1);
    let of = |seats: &[GameSeatDto], me| {
        CardNow::of(at, &card, Some(seats), me, OffsetDateTime::now_utc())
    };
    let alone = of(std::slice::from_ref(&asker), at.asker);
    assert_eq!((alone.state, alone.you), (CardState::Waits, true));
    assert!(!of(std::slice::from_ref(&asker), UserId::new()).you);
    let other = seat(UserId::new(), at.channel, &card, table, 2);
    let plays = of(&[asker, other], at.asker);
    assert_eq!((plays.state, plays.you), (CardState::AskerLeft, false));
}

#[test]
fn a_game_with_a_board_each_is_never_full() {
    let at = at();
    let table = GameTableId::new();
    let card = PlayCardDto {
        table: Some(table),
        began: true,
        ..a_card("2048", None)
    };
    let many: Vec<_> = (0..12)
        .map(|n| seat(UserId::new(), at.channel, &card, table, n))
        .collect();
    assert_eq!(state(at, &card, &many), CardState::Plays);
}

#[test]
fn whoever_plays_is_named_in_order_and_blocked_ones_are_only_counted() {
    let at = at();
    let (table, me, blocked) = (GameTableId::new(), UserId::new(), UserId::new());
    let card = PlayCardDto {
        table: Some(table),
        began: true,
        ..a_card("Lantern", Some(4))
    };
    let seats = [
        seat(me, at.channel, &card, table, 3),
        seat(blocked, at.channel, &card, table, 2),
        seat(at.asker, at.channel, &card, table, 1),
        seat(UserId::new(), at.channel, &card, GameTableId::new(), 0),
    ];
    let now = OffsetDateTime::now_utc();
    let shown = CardNow::of(at, &card, Some(&seats), me, now).without(|u| u == blocked);
    assert_eq!(shown.players, [at.asker, me]);
    assert_eq!((shown.others, shown.you), (1, true));
}

/// Nobody is said to have left while it's only that nobody is known.
#[test]
fn without_a_connection_a_card_claims_nothing() {
    let at = at();
    let mut card = a_card("Chess", Some(2));
    let now = OffsetDateTime::now_utc();
    let of = |card: &PlayCardDto| CardNow::of(at, card, None, at.asker, now).state;
    assert_eq!(of(&card), CardState::Unknown);
    card.until = now;
    assert_eq!(of(&card), CardState::TooLate);
    card.began = true;
    assert_eq!(of(&card), CardState::Unknown);
    assert!(!CardState::Unknown.has_a_place());
}

#[test]
fn what_play_was_refused_with_shows_until_the_card_is_news() {
    let held = PlayCards::default();
    let message = MessageId::new();
    held.refused()
        .insert(message, (7, a_card("Chess", Some(2))));
    assert!(!held.heard(message, 7), "what it was refused at");
    assert!(held.refused().contains_key(&message));
    assert!(held.heard(message, 8));
    assert!(!held.heard(message, 9), "once");
    held.refused()
        .insert(message, (9, a_card("Chess", Some(2))));
    held.connected(true);
    assert!(held.refused().is_empty());
}
