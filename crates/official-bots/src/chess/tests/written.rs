//! A game written down and read again.

use serde_json::{Value, json};
use yapp_protocol::bot_storage::MAX_STORAGE_VALUE_BYTES;

use super::super::clock::Limit;
use super::super::game::{Game, LONGEST, Refused, Why};
use super::super::saved::{Unread, Written};
use super::Side::{Black, White};
use super::{MINUTE, SECOND, START, Table};

fn written(value: Value) -> Written {
    serde_json::from_value(value).unwrap()
}

fn json(written: &Written) -> String {
    serde_json::to_string(written).unwrap()
}

/// `table`'s game as a bot that starts anew has it, a day later.
fn again(table: &Table) -> Table {
    let kept: Written = serde_json::from_str(&json(&table.game.write(0))).unwrap();
    let now = START + 24 * 60 * MINUTE;
    let game = Game::read(&kept, "", now).unwrap();
    Table { game, now }
}

#[test]
fn a_game_goes_on_where_it_was_and_the_day_between_costs_nobody_time() {
    let mut table = Table::begun();
    table.wait(10 * SECOND);
    table.all("Nf3");
    table.wait(20 * SECOND);
    table.game.offer(White, table.now).unwrap();
    let mut back = again(&table);
    assert_eq!(back.game.played(), table.game.played());
    assert_eq!(back.game.position(), table.game.position());
    assert_eq!(back.game.limit(), Limit::Five);
    assert_eq!(back.game.offered(), Some(White));
    assert_eq!(
        back.game.offer(White, back.now),
        Err(Refused::OfferedAlready)
    );
    assert_eq!(back.play("Nc6"), Err(Refused::Still));
    back.wait(MINUTE);
    back.game.go_on(back.now);
    back.wait(30 * SECOND);
    assert_eq!(back.game.left(White), 290 * SECOND);
    assert_eq!(back.game.left(Black), 280 * SECOND);
    back.all("Nc6");
    assert_eq!(back.game.left(Black), 280 * SECOND);
}

#[test]
fn a_first_move_still_has_what_was_left_for_it() {
    let mut table = Table::new();
    table.all("e4");
    table.wait(90 * SECOND);
    assert_eq!(again(&table).game.first_move(), Some(30 * SECOND));
}

type Way = fn(&mut Table);

#[test]
fn every_end_is_kept() {
    let ends: [(&str, Way); 10] = [
        ("f3 e5 g4 Qh4#", |_| {}),
        ("e4 e5", |t| t.game.give_up(White, START).unwrap()),
        ("e4 e5", |t| t.game.leave(Black, START).unwrap()),
        ("e4 e5", |t| t.wait(5 * MINUTE)),
        ("e4 e5", |t| {
            t.game.gone(White, START);
            t.wait(MINUTE);
            t.game.claim(Black, t.now).unwrap();
        }),
        ("e4 e5", |t| {
            t.game.offer(White, START).unwrap();
            t.game.accept(Black, START).unwrap();
        }),
        ("Nf3 Nf6 Ng1 Ng8 Nf3 Nf6 Ng1 Ng8", |_| {}),
        ("e4 e5", |t| t.game.call_off(START).unwrap()),
        ("e4", |t| t.game.give_up(Black, START).unwrap()),
        ("", |t| t.wait(2 * MINUTE)),
    ];
    for (moves, end) in ends {
        let mut table = Table::new();
        table.all(moves);
        end(&mut table);
        assert!(table.ended().is_some());
        assert_eq!(again(&table).ended(), table.ended());
    }
}

#[test]
fn a_repetition_reaches_back_over_a_restart() {
    let mut table = Table::new();
    table.all("Nf3 Nf6 Ng1 Ng8 Nf3 Nf6 Ng1");
    let mut back = again(&table);
    back.game.go_on(back.now);
    back.all("Ng8");
    assert_eq!(back.ended(), Some((Why::ThreeTimes, None, None)));
}

#[test]
fn a_pawns_new_piece_is_kept_for_both_sides() {
    for becomes in ["Q", "R", "B", "N"] {
        let mut table = Table::new();
        table.all("a4 h5 a5 h4 a6 h3 axb7 hxg2");
        table.all(&format!("bxa8={becomes} gxh1={becomes}"));
        assert_eq!(again(&table).game.played(), table.game.played());
    }
}

/// A long game that goes on, of `plies` half moves; another one for each `from`.
fn long(plies: usize, from: u64) -> Table {
    for seed in from.. {
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut table = Table::of(Game::new(Limit::Thirty, START));
        while table.game.ended().is_none() && table.game.ply() < plies {
            let mv = rng.choice(table.game.moves()).unwrap();
            table.play(&mv.to_string()).unwrap();
        }
        if table.game.ended().is_none() {
            table.wait(SECOND);
            return table;
        }
    }
    unreachable!()
}

#[test]
fn it_is_as_small_as_the_plan_counts_on() {
    let mut table = long(240, 0);
    table.game.offer(White, table.now).unwrap();
    // Among the games going on, with the last forty half moves.
    let live = json(&table.game.write(200));
    assert!(live.len() <= 300, "{} bytes: {live}", live.len());
    assert_eq!(table.game.older(200).len(), 400);
    // And whole, the longest there is.
    let longest = 2 * LONGEST + live.len();
    assert!(longest < MAX_STORAGE_VALUE_BYTES, "{longest} bytes");
}

#[test]
fn older_moves_may_lie_elsewhere_and_there_may_be_more_of_them() {
    let table = long(90, 0);
    let live = table.game.write(40);
    for there in [40, 80, 90] {
        let game = Game::read(&live, &table.game.older(there), START).unwrap();
        assert_eq!(game.played(), table.game.played());
    }
    // Too few, none, or another game's: refused, not guessed.
    let other = long(90, 1_000).game.older(40);
    for wrong in [&table.game.older(39), "", other.as_str(), &"é".repeat(60)] {
        assert_ne!(wrong, table.game.older(40));
        assert_eq!(Game::read(&live, wrong, START), Err(Unread::Damaged));
    }
}

#[test]
fn whatever_breaks_in_it_is_found() {
    let mut table = Table::begun();
    table.game.offer(White, table.now).unwrap();
    table.all("Nf3 Nc6 Bb5 a6");
    table.wait(3 * SECOND);
    for game in [&table.game, &long(50, 0).game] {
        let whole = json(&game.write(0));
        assert!(whole.is_ascii());
        let mut readable = 0;
        for at in 0..whole.len() {
            for new in ['0', '7', 'A', 'z', '"', ' '] {
                let mut broken = whole.clone();
                broken.replace_range(at..=at, &new.to_string());
                if broken == whole {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Written>(&broken) else {
                    continue;
                };
                readable += 1;
                assert!(Game::read(&value, "", START).is_err(), "{broken}");
            }
        }
        assert!(readable > 100, "most of them are still JSON");
    }
}

#[test]
fn what_is_no_game_is_refused() {
    let game = json!({"v": 1, "minutes": 5, "moves": "", "left": [1, 1], "sum": 0});
    let huge =
        json!({"v": 1, "minutes": 5, "before": u64::MAX, "moves": "", "left": [1, 1], "sum": 0});
    for value in [
        Value::Null,
        json!(1),
        json!("e4"),
        json!([]),
        json!({}),
        json!({"v": 0}),
        json!({"v": -1}),
        json!({"v": "1"}),
        json!({"v": 1}),
        game,
        huge,
    ] {
        assert_eq!(
            Game::read(&written(value.clone()), "", START),
            Err(Unread::Damaged),
            "{value}"
        );
    }
}

#[test]
fn one_of_a_later_program_is_left_alone() {
    let later = written(json!({"v": 2, "something": "new"}));
    assert_eq!(Game::read(&later, "", START), Err(Unread::Newer));
}

/// The first version as it was: whatever comes later has to read this.
#[test]
fn a_game_of_the_first_version_can_be_read() {
    let mut table = Table::begun();
    table.game.offer(Black, table.now).unwrap();
    table.now += SECOND;
    table.game.tick(table.now);
    let kept = json!({
        "v": 1, "minutes": 5, "moves": "Mc0k", "left": [299_000, 300_000],
        "offers": [[false, true], "b"], "sum": 3_664_294_468_u32,
    });
    assert_eq!(serde_json::to_value(table.game.write(0)).unwrap(), kept);
    let game = Game::read(&written(kept), "", START).unwrap();
    assert_eq!(game.played(), table.game.played());
}
