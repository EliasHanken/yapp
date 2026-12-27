//! Every way a game ends.

use cozy_chess::Square;

use super::super::clock::Limit;
use super::super::game::{Game, LONGEST, Refused, Why};
use super::super::notation::Unclear;
use super::super::position::{Position, Side, Stuck};
use super::Side::{Black, White};
use super::{MINUTE, START, Table};

/// `fen` with the colours changed.
fn mirrored(fen: &str) -> String {
    let mut parts: Vec<String> = fen.split(' ').map(str::to_owned).collect();
    let swap = |c: char| match c.is_ascii_uppercase() {
        true => c.to_ascii_lowercase(),
        false => c.to_ascii_uppercase(),
    };
    let rows: Vec<String> = parts[0]
        .rsplit('/')
        .map(|r| r.chars().map(swap).collect())
        .collect();
    parts[0] = rows.join("/");
    parts[1] = if parts[1] == "w" { "b" } else { "w" }.to_owned();
    parts.join(" ")
}

/// The plan's table (section 3): what White has beside the king on the second row, Black on
/// the seventh, and whether White could still mate. c2 and d7 are light, d2 and c7 dark.
const COULD_MATE: [(&str, &str, bool); 29] = [
    ("8", "8", false),
    ("8", "2q5", false),
    ("8", "2pppp2", false),
    ("2P5", "8", true),
    ("2R5", "8", true),
    ("2Q5", "8", true),
    // Two that need the other's help, but can.
    ("2NN4", "8", true),
    ("2NB4", "8", true),
    ("2BB4", "8", true),
    // One knight.
    ("2N5", "8", false),
    ("2N5", "2q5", false),
    ("2N5", "2qq4", false),
    ("2N5", "2p5", true),
    ("2N5", "2n5", true),
    ("2N5", "2b5", true),
    ("2N5", "2r5", true),
    ("2N5", "2qp4", true),
    // Bishops on one colour only.
    ("2B5", "8", false),
    ("2B1B3", "8", false),
    ("2B5", "2q5", false),
    ("2B5", "2r5", false),
    ("2B5", "2qr4", false),
    ("2B5", "3b4", false),
    ("2B5", "2b5", true),
    ("2B5", "2bb4", true),
    ("2B5", "2p5", true),
    ("2B5", "2n5", true),
    ("2B1B3", "2b5", true),
    ("2B1B3", "3b4", false),
];

fn row((white, black, _): (&str, &str, bool)) -> String {
    format!("7k/{black}/8/8/8/8/{white}/7K w - - 0 1")
}

#[test]
fn who_could_still_mate_for_every_row_and_both_sides() {
    for of in COULD_MATE {
        let fen = row(of);
        assert_eq!(Position::at(&fen).could_mate(White), of.2, "{fen}");
        let fen = mirrored(&fen);
        assert_eq!(Position::at(&fen).could_mate(Black), of.2, "{fen}");
    }
}

/// Each "yes, if the other helps" of the table, as the mate it can come to.
#[test]
fn where_the_table_says_it_could_there_is_such_a_mate() {
    for fen in [
        "7k/5N2/5N1K/8/8/8/8/8 b - - 0 1",
        "7k/8/6KN/4B3/8/8/8/8 b - - 0 1",
        "7k/8/4B1K1/4B3/8/8/8/8 b - - 0 1",
        "5K1k/5N1p/8/8/8/8/8/8 b - - 0 1",
        "6nk/5N2/6K1/8/8/8/8/8 b - - 0 1",
        "5K1k/5N1b/8/8/8/8/8/8 b - - 0 1",
        "6rk/5N2/7K/8/8/8/8/8 b - - 0 1",
        "7k/5K1p/5B2/8/8/8/8/8 b - - 0 1",
        "6nk/6B1/6K1/8/8/8/8/8 b - - 0 1",
        "6bk/6B1/6K1/8/8/8/8/8 b - - 0 1",
    ] {
        let position = Position::at(fen);
        assert_eq!(position.stuck(), Some(Stuck::Mate), "{fen}");
        assert!(position.could_mate(White), "{fen}");
    }
}

/// And each "never" with one piece of the other's: no such mate on any squares.
#[test]
#[ignore = "80 million positions; how to run it is at the top of tests/mod.rs"]
fn where_the_table_says_never_there_is_no_mate_at_all() {
    let mut tried = 0_u64;
    for (white, black) in [
        ("N", ""),
        ("B", ""),
        ("N", "q"),
        ("B", "q"),
        ("B", "r"),
        ("B", "b"),
    ] {
        let all: Vec<char> = ["K", "k", white, black].concat().chars().collect();
        for squares in 0..1_usize << (6 * all.len()) {
            let at = |n: usize| squares >> (6 * n) & 63;
            let light = |n: usize| (at(n) / 8 + at(n)) % 2;
            let twice = (1..all.len()).any(|n| (0..n).any(|m| at(m) == at(n)));
            // Bishops on both colours are another row.
            if twice || (black == "b" && light(2) != light(3)) {
                continue;
            }
            let mut fen = String::with_capacity(80);
            for row in (0..8).rev() {
                for file in 0..8 {
                    let here = (0..all.len()).find(|n| at(*n) == row * 8 + file);
                    fen.push(here.map_or('1', |n| all[n]));
                }
                fen.push(if row == 0 { ' ' } else { '/' });
            }
            fen.push_str("b - - 0 1");
            // White in check with Black to move is no position.
            if let Ok(board) = fen.parse::<cozy_chess::Board>() {
                tried += 1;
                let mate = !board.checkers().is_empty() && !board.generate_moves(|_| true);
                assert!(!mate, "{fen}");
            }
        }
    }
    assert!(tried > 10_000_000, "{tried}");
}

type Way = fn(&mut Table, Side);

/// The four ways to lose that the board doesn't make.
const WAYS: [(Why, Way); 4] = [
    (Why::Time, |table, loser| {
        assert_eq!(table.game.turn(), loser);
        table.wait(5 * MINUTE);
    }),
    (Why::Claimed, |table, loser| {
        table.game.gone(loser, table.now);
        table.wait(MINUTE);
        table.game.claim(loser.other(), table.now).unwrap();
    }),
    (Why::GaveUp, |table, loser| {
        table.game.give_up(loser, table.now).unwrap()
    }),
    (Why::Left, |table, loser| {
        table.game.leave(loser, table.now).unwrap()
    }),
];

#[test]
fn time_a_claim_giving_up_and_leaving_lose_or_draw_by_the_table() {
    for of in COULD_MATE {
        // Both never: the game wouldn't have got here.
        if !Side::BOTH
            .iter()
            .any(|s| Position::at(&row(of)).could_mate(*s))
        {
            continue;
        }
        for (why, lose) in WAYS {
            let fen = row(of);
            let mut table = Table::at(&fen.replace(" w ", " b "));
            lose(&mut table, Black);
            let winner = of.2.then_some(White);
            assert_eq!(table.ended(), Some((why, Some(Black), winner)), "{fen}");
            let mut table = Table::at(&mirrored(&fen).replace(" b ", " w "));
            lose(&mut table, White);
            let winner = of.2.then_some(Black);
            assert_eq!(table.ended(), Some((why, Some(White), winner)), "{fen}");
        }
    }
}

#[test]
fn before_both_have_moved_nothing_counts() {
    for moves in ["", "e4"] {
        for (why, lose) in WAYS {
            let mut table = Table::new();
            table.all(moves);
            let turn = table.game.turn();
            lose(&mut table, turn);
            assert_eq!(
                table.ended(),
                Some((Why::CalledOff, None, None)),
                "{moves}, {why:?}"
            );
        }
        let mut table = Table::new();
        table.all(moves);
        table.game.offer(White, table.now).unwrap();
        table.game.accept(Black, table.now).unwrap();
        assert_eq!(table.ended(), Some((Why::CalledOff, None, None)));
    }
}

#[test]
fn someone_taken_out_costs_nobody_anything() {
    let mut table = Table::begun();
    table.game.call_off(table.now).unwrap();
    assert_eq!(table.ended(), Some((Why::CalledOff, None, None)));
}

#[test]
fn too_few_pieces_end_it_at_once() {
    // The last pawn goes, and two bare kings are left.
    let mut table = Table::at("8/8/8/3pK3/8/8/8/k7 w - - 0 1");
    table.all("Kxd5");
    assert_eq!(table.ended(), Some((Why::TooFew, None, None)));
    // A knight against a knight plays on; against a bare king it doesn't.
    let mut table = Table::at("8/8/8/3nK3/8/8/8/k6N w - - 0 1");
    table.all("Ng3");
    assert_eq!(table.ended(), None);
    let mut table = Table::at("8/8/8/3nK3/8/8/8/k6N w - - 0 1");
    table.all("Kxd5");
    assert_eq!(table.ended(), Some((Why::TooFew, None, None)));
    // Two knights play on.
    let mut table = Table::at("8/8/8/3pK3/8/8/8/k5NN w - - 0 1");
    table.all("Kxd5");
    assert_eq!(table.ended(), None);
}

#[test]
fn the_same_position_three_times_not_only_in_a_row() {
    let mut table = Table::new();
    table.all("Nf3 Nf6 Ng1 Ng8 Nc3 Nc6 Nb1");
    assert_eq!(table.ended(), None);
    table.all("Nb8");
    assert_eq!(table.ended(), Some((Why::ThreeTimes, None, None)));
}

#[test]
fn it_is_another_position_if_castling_was_lost_between() {
    let mut table = Table::at("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
    table.all("Rg1 Rg8 Rh1 Rh8 Rg1 Rg8 Rh1 Rh8");
    assert_eq!(
        table.ended(),
        None,
        "the first of the three had more castling"
    );
    table.all("Rg1 Rg8");
    assert_eq!(table.ended(), Some((Why::ThreeTimes, None, None)));
}

/// After two steps of the pawn, the same pieces at half moves 1, 5 and 9.
fn after_two_steps(fen: &str, shuffle: &str) -> Table {
    let mut table = Table::at(fen);
    table.all("e2e4");
    table.all(shuffle);
    table.all(shuffle);
    table
}

#[test]
fn en_passant_makes_another_position_only_if_it_can_be_played() {
    // Black's pawn could take.
    let real = after_two_steps("4k3/8/8/8/3p4/8/4P3/4K1N1 w - - 0 1", "Ke7 Nf3 Ke8 Ng1");
    assert_eq!(real.ended(), None);
    // There's no pawn to take.
    let paper = after_two_steps("4k3/7p/8/8/8/8/4P3/4K1N1 w - - 0 1", "Ke7 Nf3 Ke8 Ng1");
    assert_eq!(paper.ended(), Some((Why::ThreeTimes, None, None)));
    // There is one, but taking would uncover a check.
    let pinned = after_two_steps("8/8/8/8/k2p3R/8/4P3/4K1N1 w - - 0 1", "Ka5 Nf3 Ka4 Ng1");
    assert_eq!(pinned.ended(), Some((Why::ThreeTimes, None, None)));
}

/// Something else than a pawn that may go to the square stepped over takes nothing there.
#[test]
fn only_a_pawn_takes_en_passant() {
    let mut table = Table::new();
    table.all("h3 e6 h4 Bb4 a4 Nf6 Nf3 Ng8 Ng1 Nf6 Nf3 Ng8");
    assert_eq!(table.ended(), None);
    table.all("Ng1");
    assert_eq!(
        table.ended(),
        Some((Why::ThreeTimes, None, None)),
        "a bishop"
    );
    for (black, fen, three_times) in [
        ("a queen", "4k1n1/7p/8/8/1q6/7P/P7/6NK w - - 0 1", true),
        ("a king", "6n1/7p/8/8/1k6/7P/P7/6NK w - - 0 1", true),
        ("a pawn", "4k1n1/7p/8/8/1p6/7P/P7/6NK w - - 0 1", false),
    ] {
        let mut table = Table::at(fen);
        table.all("a2a4 Nf6 Nf3 Ng8 Ng1 Nf6 Nf3 Ng8");
        assert_eq!(table.ended(), None, "{black}");
        table.all("Ng1");
        let end = three_times.then_some((Why::ThreeTimes, None, None));
        assert_eq!(table.ended(), end, "{black}");
    }
}

#[test]
fn fifty_moves_each_without_a_capture_or_a_pawn() {
    const NEARLY: &str = "4k3/7p/8/8/8/8/4P3/R3K3 w - - 98 80";
    let mut table = Table::at(NEARLY);
    table.all("Ra2");
    assert_eq!(table.ended(), None);
    table.all("Kd8");
    assert_eq!(table.ended(), Some((Why::FiftyMoves, None, None)));
    // A pawn or a capture on the last one, and it starts anew.
    let mut table = Table::at(NEARLY);
    table.all("Ra2 h7h6 Ra1 Kd8");
    assert_eq!(table.ended(), None);
    let mut table = Table::at("4k3/8/8/8/8/8/r7/R3K3 w - - 99 80");
    table.all("Rxa2");
    assert_eq!(table.ended(), None);
}

#[test]
fn mate_comes_before_a_draw_on_the_same_move() {
    let mut table = Table::at("k7/8/1K6/8/8/8/8/7R w - - 99 90");
    table.all("Rh8");
    assert_eq!(table.ended(), Some((Why::Mate, Some(Black), Some(White))));
}

#[test]
fn a_draw_offered_is_taken_refused_or_answered_by_a_move() {
    let taken = |mut table: Table, by: Side| {
        table.game.accept(by, table.now).unwrap();
        assert_eq!(table.ended(), Some((Why::Agreed, None, None)));
    };
    // On one's own turn, and it still stands after one's own move.
    let mut table = Table::begun();
    table.game.offer(White, table.now).unwrap();
    assert_eq!(table.game.offered(), Some(White));
    table.all("Nf3");
    assert_eq!(table.game.offered(), Some(White));
    taken(table, Black);
    // On the other's turn.
    let mut table = Table::begun();
    table.game.offer(Black, table.now).unwrap();
    taken(table, White);
    // Two offers are one agreement.
    let mut table = Table::begun();
    table.game.offer(Black, table.now).unwrap();
    table.game.offer(White, table.now).unwrap();
    assert_eq!(table.ended(), Some((Why::Agreed, None, None)));

    // A move says no.
    let mut table = Table::begun();
    table.game.offer(Black, table.now).unwrap();
    table.all("Nf3");
    assert_eq!(table.game.offered(), None);
    assert_eq!(table.game.accept(White, table.now), Err(Refused::NoOffer));
    // A move that can't be played doesn't.
    let mut table = Table::begun();
    table.game.offer(Black, table.now).unwrap();
    assert_eq!(table.play("Nf6"), Err(Refused::Move(Unclear::Impossible)));
    assert_eq!(table.game.offered(), Some(Black));
}

#[test]
fn a_draw_is_offered_once_until_the_other_has_moved() {
    let mut table = Table::begun();
    table.game.offer(White, table.now).unwrap();
    assert_eq!(
        table.game.offer(White, table.now),
        Err(Refused::OfferedAlready)
    );
    assert_eq!(
        table.game.offered(),
        Some(White),
        "asking twice takes nothing back"
    );
    table.game.refuse(Black, table.now).unwrap();
    assert_eq!(table.game.offered(), None);
    assert_eq!(
        table.game.offer(White, table.now),
        Err(Refused::OfferedAlready)
    );
    table.all("Nf3");
    assert_eq!(
        table.game.offer(White, table.now),
        Err(Refused::OfferedAlready)
    );
    table.all("Nc6");
    table.game.offer(White, table.now).unwrap();
    // Nobody answers their own.
    assert_eq!(table.game.accept(White, table.now), Err(Refused::NoOffer));
    assert_eq!(table.game.refuse(White, table.now), Err(Refused::NoOffer));
    assert_eq!(table.game.offered(), Some(White));
}

#[test]
fn nobody_moves_for_the_other_twice_or_after_the_end() {
    let mut table = Table::begun();
    let before = table.game.clone();
    let mut play = |side, ply, typed| table.game.play(side, ply, typed, START).cloned();
    assert_eq!(play(Black, 2, "Nc6"), Err(Refused::NotYourTurn));
    assert_eq!(play(Black, 2, "Nf3"), Err(Refused::NotYourTurn));
    assert_eq!(play(White, 0, "Nf3"), Err(Refused::OtherBoard));
    assert_eq!(play(White, 4, "Nf3"), Err(Refused::OtherBoard));
    assert_eq!(
        play(White, 2, "e5"),
        Err(Refused::Move(Unclear::Impossible))
    );
    assert_eq!(table.game, before, "a refusal changes nothing");
    let mut play = |side, ply, typed| table.game.play(side, ply, typed, START).cloned();
    play(White, 2, "Nf3").unwrap();
    assert_eq!(
        play(White, 2, "Nf3"),
        Err(Refused::OtherBoard),
        "pressed twice"
    );

    table.game.give_up(White, table.now).unwrap();
    let (end, now) = (table.game.clone(), table.now);
    let game = &mut table.game;
    assert!(game.moves().is_empty());
    for refused in [
        game.play(Black, 3, "Nc6", now).map(drop),
        game.give_up(Black, now),
        game.leave(Black, now),
        game.call_off(now),
        game.offer(Black, now),
        game.accept(Black, now),
        game.claim(Black, now),
    ] {
        assert_eq!(refused, Err(Refused::Over));
    }
    assert_eq!(*game, end);
}

#[test]
fn a_game_that_never_ends_ends() {
    // Every way round the board, a pawn now and then: nothing else would stop it for long.
    let mut table = Table::of(Game::new(Limit::Thirty, START));
    let mut rng = fastrand::Rng::with_seed(7);
    let pawns = |game: &Game| {
        let all = game.moves().into_iter();
        let is_pawn = |sq: Square| game.position().piece(sq) == Some(cozy_chess::Piece::Pawn);
        all.partition::<Vec<_>, _>(|mv| is_pawn(mv.from) || game.position().takes(*mv))
    };
    while table.game.ended().is_none() {
        let (loud, mut quiet) = pawns(&table.game);
        rng.shuffle(&mut quiet);
        // Nothing loud unless it has to be, and nothing that ends the game.
        let wait = table.game.position().quiet() < 98;
        let all = if wait {
            [quiet, loud].concat()
        } else {
            [loud, quiet].concat()
        };
        let goes_on = |mv: &&_| {
            let mut next = table.game.clone();
            let said = next.play(next.turn(), next.ply(), &format!("{mv}"), START);
            said.is_ok() && next.ended().is_none_or(|end| end.why == Why::TooLong)
        };
        let Some(mv) = all.iter().find(goes_on) else {
            break;
        };
        table.play(&mv.to_string()).unwrap();
    }
    assert_eq!(table.ended(), Some((Why::TooLong, None, None)));
    assert_eq!(table.game.ply(), LONGEST);
}
