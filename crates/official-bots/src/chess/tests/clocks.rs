//! Both clocks, with nobody away.

use std::time::Duration;

use super::super::clock::{BEAT, LULL, Limit};
use super::super::game::{Game, Refused, Why};
use super::super::position::Side;
use super::Side::{Black, White};
use super::{MINUTE, SECOND, START, Table};

#[test]
fn five_ten_and_thirty_minutes() {
    for (limit, minutes) in Limit::ALL.into_iter().zip([5, 10, 30]) {
        let game = Game::new(limit, START);
        for side in Side::BOTH {
            assert_eq!(game.left(side), minutes * MINUTE);
        }
        assert_eq!(Limit::of_minutes(limit.minutes()), Some(limit));
    }
    assert_eq!(Limit::of_minutes(3), None);
}

#[test]
fn a_clock_starts_after_the_players_own_first_move() {
    let mut table = Table::new();
    table.wait(100 * SECOND);
    table.all("e4");
    // The two minutes are each player's own.
    assert_eq!(table.game.first_move(), Some(2 * MINUTE));
    table.wait(100 * SECOND);
    table.all("e5");
    assert_eq!(table.game.first_move(), None);
    assert_eq!(
        Side::BOTH.map(|side| table.game.left(side)),
        [5 * MINUTE; 2]
    );
    table.wait(7 * SECOND);
    table.all("Nf3");
    table.wait(11 * SECOND);
    assert_eq!(table.game.left(White), 293 * SECOND);
    assert_eq!(table.game.left(Black), 289 * SECOND);
}

#[test]
fn without_a_first_move_in_two_minutes_the_game_is_called_off() {
    for moves in ["", "e4"] {
        let mut table = Table::new();
        table.all(moves);
        table.wait(119 * SECOND);
        assert_eq!(table.ended(), None);
        table.wait(SECOND);
        assert_eq!(table.ended(), Some((Why::CalledOff, None, None)));
    }
}

#[test]
fn time_is_up_at_zero_and_a_move_on_the_dot_is_too_late() {
    let mut table = Table::begun();
    table.wait(5 * MINUTE - Duration::from_millis(1));
    assert_eq!(table.ended(), None);
    let mut late = Table {
        game: table.game.clone(),
        now: table.now,
    };
    table.all("Nf3");
    assert_eq!(table.game.left(White), Duration::from_millis(1));

    late.now += Duration::from_millis(1);
    assert_eq!(late.play("Nf3"), Err(Refused::Over));
    assert_eq!(late.ended(), Some((Why::Time, Some(White), Some(Black))));
    assert_eq!(late.game.left(White), Duration::ZERO);
    assert!(!late.game.runs());
}

#[test]
fn a_slow_line_costs_its_owner_what_it_takes() {
    // The move left the page at once and took 300 ms.
    let mut table = Table::begun();
    table.now += Duration::from_millis(300);
    table.all("Nf3");
    assert_eq!(
        table.game.left(White),
        5 * MINUTE - Duration::from_millis(300)
    );
}

#[test]
fn it_says_when_to_look_again() {
    let mut table = Table::begun();
    assert_eq!(table.game.next(table.now), Some(table.now + BEAT));
    table.wait(5 * MINUTE - SECOND);
    let next = table.game.next(table.now).unwrap();
    assert_eq!(next, table.now + SECOND);
    table.game.tick(next);
    assert_eq!(table.ended(), Some((Why::Time, Some(White), Some(Black))));
    assert_eq!(table.game.next(next), None);
}

#[test]
fn parts_of_a_millisecond_are_not_lost() {
    let mut table = Table::begun();
    for _ in 0..10_000 {
        table.now += Duration::from_micros(100);
        table.game.tick(table.now);
    }
    assert_eq!(table.game.left(White), 299 * SECOND);
}

#[test]
fn a_computers_clock_set_anew_costs_nobody_time() {
    let hour = 60 * MINUTE;
    for back in [false, true] {
        let mut table = Table::begun();
        table.wait(10 * SECOND);
        match back {
            true => table.now -= hour,
            false => table.now += hour,
        }
        table.game.tick(table.now);
        assert_eq!(table.game.left(White), 290 * SECOND, "back: {back}");
        // And it goes on from there at once.
        table.wait(10 * SECOND);
        assert_eq!(table.game.left(White), 280 * SECOND, "back: {back}");
    }
}

#[test]
fn times_out_of_order_count_once() {
    let mut table = Table::begun();
    for second in [3, 1, 2, 4, 3, 5] {
        table.game.tick(START + second * SECOND);
    }
    assert_eq!(table.game.left(White), 295 * SECOND);
}

/// Whatever happens and whatever times come in: no clock goes up, below zero, or down by
/// more than has passed, and only that of the player to move goes at all.
#[test]
fn no_times_at_all_make_a_clock_jump() {
    for seed in 0..200 {
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut table = Table::begun();
        while table.game.ended().is_none() && table.game.ply() < 60 {
            let before = Side::BOTH.map(|side| table.game.left(side));
            let turn = table.game.turn();
            let millis = match rng.u8(..10) {
                0 => rng.i64(-100_000_000..100_000_000),
                1..=3 => rng.i64(-5_000..5_000),
                _ => rng.i64(0..9_000),
            };
            table.now += time::Duration::milliseconds(millis);
            let (game, now, side) = (&mut table.game, table.now, rng.choice(Side::BOTH).unwrap());
            match rng.u8(..12) {
                0 => game.stand_still(now),
                1..=3 => game.go_on(now),
                4 => game.gone(side, now),
                5 | 6 => game.here(side, now),
                7 | 8 => {
                    let mv = rng.choice(game.moves());
                    let mv = mv.map(|mv| mv.to_string()).unwrap_or_default();
                    let _ = game.play(game.turn(), game.ply(), &mv, now);
                }
                _ => game.tick(now),
            }
            let after = Side::BOTH.map(|side| table.game.left(side));
            let gone = before[turn as usize].checked_sub(after[turn as usize]);
            assert!(gone.unwrap() <= LULL, "seed {seed}");
            let other = turn.other() as usize;
            assert_eq!(before[other], after[other], "seed {seed}");
        }
    }
}
