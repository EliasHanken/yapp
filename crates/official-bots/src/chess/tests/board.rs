//! What may be played.

use super::super::position::{Position, Square, Stuck};
use super::{Table, may};

/// How many games of `depth` half moves there are from `position`.
fn count(position: &Position, depth: u32) -> u64 {
    let moves = position.moves();
    if depth == 1 {
        return moves.len() as u64;
    }
    let after = moves.into_iter().map(|mv| {
        let mut next = position.clone();
        next.play(mv).unwrap();
        count(&next, depth - 1)
    });
    after.sum()
}

/// Known positions and the games of 1, 2, 3… half moves from each: "Perft Results" in the
/// Chess Programming Wiki (chessprogramming.org/Perft_Results), positions 1 to 6. The second
/// one is known as Kiwipete.
const COUNTED: [(&str, &[u64]); 6] = [
    (
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        &[20, 400, 8_902, 197_281, 4_865_609],
    ),
    (
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        &[48, 2_039, 97_862, 4_085_603],
    ),
    (
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        &[14, 191, 2_812, 43_238, 674_624],
    ),
    (
        "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        &[6, 264, 9_467, 422_333],
    ),
    (
        "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        &[44, 1_486, 62_379, 2_103_487],
    ),
    (
        "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
        &[46, 2_079, 89_890, 3_894_594],
    ),
];

fn counts(most: u64) {
    for (fen, numbers) in COUNTED {
        let position = Position::at(fen);
        let some = numbers.iter().zip(1..).filter(|(n, _)| **n <= most);
        for (number, depth) in some {
            assert_eq!(
                count(&position, depth),
                *number,
                "{fen}, {depth} half moves"
            );
        }
    }
}

#[test]
fn as_many_games_as_the_published_numbers_say() {
    counts(10_000);
}

#[test]
#[ignore = "16 million positions; how to run it is at the top of tests/mod.rs"]
fn as_many_long_games_as_the_published_numbers_say() {
    counts(u64::MAX);
}

/// White's two rooks and king at home, and `black` on the last two rows: may it castle the
/// short way, and the long way?
fn castling(black: &str) -> (bool, bool) {
    let position = Position::at(&format!("{black}/8/8/8/8/8/R3K2R w KQ - 0 1"));
    (may(&position, "e1g1"), may(&position, "e1c1"))
}

#[test]
fn castling_is_refused_in_through_and_into_check() {
    assert_eq!(castling("8/1k6"), (true, true));
    assert_eq!(castling("4r3/1k6"), (false, false), "in check");
    assert_eq!(castling("5r2/1k6"), (false, true), "through check");
    assert_eq!(castling("6r1/1k6"), (false, true), "into check");
    assert_eq!(castling("3r4/1k6"), (true, false), "through check, long");
    assert_eq!(castling("2r5/1k6"), (true, false), "into check, long");
    // Only the king's way counts.
    assert_eq!(castling("7r/1k6"), (true, true), "the rook is attacked");
    assert_eq!(castling("1r6/5k2"), (true, true), "b1 is attacked");
}

#[test]
fn black_castles_too_and_both_pieces_move() {
    for (typed, said, after) in [
        ("e8g8", "O-O", "r4rk1/8/8/8/8/8/8/4K3 w - - 1 2"),
        ("e8c8", "O-O-O", "2kr3r/8/8/8/8/8/8/4K3 w - - 1 2"),
    ] {
        let mut table = Table::at("r3k2r/8/8/8/8/8/8/4K3 b kq - 0 1");
        assert_eq!(table.play(typed).unwrap(), said);
        assert_eq!(*table.game.position(), Position::at(after));
    }
}

/// The library's own way to write it is no move of ours, also where nobody typed it.
#[test]
fn a_king_never_takes_its_own_rook() {
    let mut position = Position::at("4k3/8/8/8/8/8/8/R3K2R w KQ - 0 1");
    let mut mv = position.moves()[0];
    (mv.from, mv.to, mv.becomes) = (Square::E1, Square::H1, None);
    assert_eq!(position.play(mv), None);
}

#[test]
fn nobody_castles_once_the_king_or_that_rook_has_moved() {
    const HOME: &str = "4k3/8/8/8/8/8/8/R3K2R w KQ - 0 1";
    for (moves, short, long) in [
        ("e1e2 e8d8 e2e1 d8e8", false, false),
        ("h1h2 e8d8 h2h1 d8e8", false, true),
        ("a1a2 e8d8 a2a1 d8e8", true, false),
    ] {
        let mut table = Table::at(HOME);
        table.all(moves);
        let position = table.game.position();
        let now = (may(position, "e1g1"), may(position, "e1c1"));
        assert_eq!(now, (short, long), "{moves}");
    }
    // The rook was taken, and the other stands in its place.
    let mut table = Table::at("4k3/8/8/8/8/7R/6b1/R3K2R b KQ - 0 1");
    table.all("Bxh1 Rxh1 Kd8");
    assert!(!may(table.game.position(), "e1g1"));
    assert!(may(table.game.position(), "e1c1"));
}

#[test]
fn en_passant_is_there_for_one_move() {
    const BEFORE: &str = "4k3/4p3/8/3P4/8/8/8/4K3 b - - 0 1";
    let mut table = Table::at(BEFORE);
    table.all("e7e5");
    assert!(may(table.game.position(), "d5e6"));
    assert_eq!(table.play("dxe6").unwrap(), "dxe6");
    let after = Position::at("4k3/8/4P3/8/8/8/8/4K3 b - - 0 2");
    assert_eq!(*table.game.position(), after, "the pawn beside it is gone");

    let mut table = Table::at(BEFORE);
    table.all("e7e5 e1e2 e8e7");
    assert!(!may(table.game.position(), "d5e6"), "too late");
    // One step isn't two.
    let mut table = Table::at("4k3/8/4p3/3P4/8/8/8/4K3 b - - 0 1");
    table.all("e6e5");
    assert!(!may(table.game.position(), "d5e6"));
}

#[test]
fn en_passant_never_leaves_the_king_in_check() {
    // Both pawns leave the row, and the rook looks at the king.
    let mut table = Table::at("8/8/8/8/k2p3R/8/4P3/4K3 w - - 0 1");
    table.all("e2e4");
    assert!(!may(table.game.position(), "d4e3"));
    // The pawn that would take is pinned to its king along the file.
    let mut table = Table::at("3k4/8/8/8/3p4/8/4P3/3RK3 w - - 0 1");
    table.all("e2e4");
    assert!(!may(table.game.position(), "d4e3"));
    assert!(may(table.game.position(), "d4d3"));
    // Pinned along a diagonal, it stays on that by taking.
    let mut table = Table::at("8/k7/8/8/3p4/8/4P3/4K1B1 w - - 0 1");
    table.all("e2e4");
    assert!(may(table.game.position(), "d4e3"));
    assert!(!may(table.game.position(), "d4d3"));
    // The pawn's step opened a check by the bishop, and taking doesn't answer it.
    let mut table = Table::at("8/8/8/1k6/3p4/8/4P3/4KB2 w - - 0 1");
    table.all("e2e4");
    assert!(!may(table.game.position(), "d4e3"));
    // Taking the pawn that gives check is a way out of it.
    let mut table = Table::at("8/8/8/3k4/3p4/8/4P3/4K3 w - - 0 1");
    table.all("e2e4");
    assert!(may(table.game.position(), "d4e3"));
}

#[test]
fn a_pinned_piece_still_guards_and_gives_check() {
    // The knight can't leave its king, and White's king can't step where it looks.
    let guards = Position::at("4k3/8/8/8/4n3/8/8/4R1K1 w - - 0 1");
    assert!(!may(&guards, "g1f2"));
    assert!(may(&guards, "g1h2"));
    let checks = Position::at("4k3/8/8/8/4n3/8/5K2/4R3 w - - 0 1");
    assert!(!may(&checks, "e1a1"), "White is in check");
    assert!(may(&checks, "e1e4"));
    // And the knight itself stays.
    let pinned = Position::at("4k3/8/8/8/4n3/8/8/4R1K1 b - - 0 1");
    assert!(pinned.moves().iter().all(|mv| mv.from.to_string() == "e8"));
}

#[test]
fn a_pawn_becomes_each_of_the_four() {
    for (typed, said, stuck) in [
        ("b7b8q", "b8=Q+", None),
        ("b7b8r", "b8=R+", None),
        ("b7b8b", "b8=B", None),
        ("b7b8n", "b8=N", None),
        ("b7a8q", "bxa8=Q+", None),
        ("bxa8=N", "bxa8=N", None),
    ] {
        let mut table = Table::at("r5k1/1P6/8/8/8/8/8/4K3 w - - 0 1");
        assert_eq!(table.play(typed).unwrap(), said);
        assert_eq!(table.game.position().stuck(), stuck);
    }
    let mut table = Table::at("6k1/1P3ppp/8/8/8/8/8/K7 w - - 0 1");
    assert_eq!(table.play("b8=Q").unwrap(), "b8=Q#");
    assert_eq!(table.game.position().stuck(), Some(Stuck::Mate));
}
