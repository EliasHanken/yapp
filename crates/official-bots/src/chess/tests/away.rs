//! Somebody is gone: a player, the bot, or the server.

use super::super::clock::Limit;
use super::super::game::{Game, Refused, Why};
use super::Side::{Black, White};
use super::{MINUTE, SECOND, START, Table};

#[test]
fn a_player_who_is_gone_loses_time_and_after_a_minute_the_game_if_claimed() {
    let mut table = Table::begun();
    table.game.gone(White, table.now);
    table.wait(59 * SECOND);
    assert_eq!(table.game.left(White), 241 * SECOND);
    assert!(!table.game.may_claim(Black));
    assert_eq!(table.game.claim(Black, table.now), Err(Refused::TooSoon));
    table.wait(SECOND);
    assert!(table.game.may_claim(Black));
    assert!(!table.game.may_claim(White), "only the one who is there");
    // Nobody has to: waiting goes on until the clock is out.
    table.wait(MINUTE);
    assert_eq!(table.ended(), None);
    table.game.claim(Black, table.now).unwrap();
    assert_eq!(
        table.ended(),
        Some((Why::Claimed, Some(White), Some(Black)))
    );
}

#[test]
fn whoever_comes_back_plays_on_and_the_minute_starts_anew() {
    let mut table = Table::begun();
    table.game.gone(White, table.now);
    table.wait(50 * SECOND);
    table.game.here(White, table.now);
    table.wait(20 * SECOND);
    assert_eq!(table.game.claim(Black, table.now), Err(Refused::TooSoon));
    table.game.gone(White, table.now);
    table.wait(50 * SECOND);
    assert_eq!(table.game.claim(Black, table.now), Err(Refused::TooSoon));
    // A move is a sign of life too.
    table.all("Nf3");
    table.wait(MINUTE);
    assert_eq!(table.game.claim(Black, table.now), Err(Refused::TooSoon));
}

#[test]
fn one_can_be_gone_on_the_others_turn_which_costs_no_time() {
    let mut table = Table::begun();
    table.game.gone(Black, table.now);
    table.wait(MINUTE);
    assert_eq!(table.game.left(Black), 5 * MINUTE);
    table.game.claim(White, table.now).unwrap();
    assert_eq!(
        table.ended(),
        Some((Why::Claimed, Some(Black), Some(White)))
    );
}

#[test]
fn the_button_knows_when_a_claim_is_only_a_draw() {
    let table = Table::at("7k/2q5/8/8/8/8/2N5/7K w - - 0 1");
    assert!(!table.game.could_win(White));
    assert!(table.game.could_win(Black));
}

#[test]
fn the_clocks_stand_still_while_we_are_away_and_nobody_moves() {
    let mut table = Table::begun();
    table.wait(10 * SECOND);
    table.game.gone(Black, table.now);
    table.game.stand_still(table.now);
    table.wait(20 * MINUTE);
    assert_eq!(table.ended(), None);
    assert!(!table.game.runs());
    assert_eq!(table.game.left(White), 290 * SECOND);
    assert_eq!(table.play("Nf3"), Err(Refused::Still));
    assert_eq!(table.game.claim(White, table.now), Err(Refused::Still));
    assert!(!table.game.may_claim(White));
}

#[test]
fn afterwards_the_clock_waits_for_the_player_to_move() {
    let mut table = Table::begun();
    table.game.stand_still(table.now);
    table.wait(30 * SECOND);
    table.game.go_on(table.now);
    table.wait(20 * SECOND);
    assert!(!table.game.runs());
    // The other one being there doesn't start it.
    table.game.here(Black, table.now);
    table.wait(20 * SECOND);
    assert_eq!(table.game.left(White), 5 * MINUTE);
    table.game.here(White, table.now);
    assert!(table.game.runs());
    table.wait(20 * SECOND);
    assert_eq!(table.game.left(White), 280 * SECOND);
}

#[test]
fn but_for_a_minute_at_most_and_then_it_is_as_if_their_line_had_dropped() {
    let mut table = Table::begun();
    table.game.stand_still(table.now);
    table.game.go_on(table.now);
    // Being told twice gives no second minute.
    table.wait(30 * SECOND);
    table.game.go_on(table.now);
    table.game.here(Black, table.now);
    table.wait(90 * SECOND - SECOND);
    assert_eq!(table.game.left(White), 241 * SECOND);
    assert_eq!(table.game.claim(Black, table.now), Err(Refused::TooSoon));
    table.wait(SECOND);
    table.game.claim(Black, table.now).unwrap();
    assert_eq!(
        table.ended(),
        Some((Why::Claimed, Some(White), Some(Black)))
    );
}

#[test]
fn a_step_over_the_end_of_that_minute_counts_only_what_is_after_it() {
    let mut table = Table::begun();
    table.game.stand_still(table.now);
    table.game.go_on(table.now);
    table.wait(59 * SECOND);
    table.now += 4 * SECOND;
    table.game.tick(table.now);
    assert_eq!(table.game.left(White), 297 * SECOND);
    // And they have been gone for those three seconds.
    table.wait(56 * SECOND);
    assert!(!table.game.may_claim(Black));
    table.wait(SECOND);
    assert!(table.game.may_claim(Black));
}

#[test]
fn a_move_after_we_were_away_is_enough_to_be_back() {
    let mut table = Table::begun();
    table.game.stand_still(table.now);
    table.game.go_on(table.now);
    table.wait(10 * SECOND);
    table.all("Nf3");
    assert_eq!(table.game.left(White), 5 * MINUTE);
    // Now it waits for the other, for what's left of the same minute.
    table.wait(50 * SECOND);
    assert_eq!(table.game.left(Black), 5 * MINUTE);
    table.wait(10 * SECOND);
    assert_eq!(table.game.left(Black), 290 * SECOND);
}

#[test]
fn the_two_minutes_for_a_first_move_stand_still_too() {
    let mut table = Table::of(Game::new(Limit::Ten, START));
    table.wait(MINUTE);
    table.game.stand_still(table.now);
    table.wait(10 * MINUTE);
    table.game.go_on(table.now);
    table.wait(MINUTE);
    assert_eq!(table.game.first_move(), Some(MINUTE));
    table.wait(MINUTE);
    assert_eq!(table.ended(), Some((Why::CalledOff, None, None)));
}
