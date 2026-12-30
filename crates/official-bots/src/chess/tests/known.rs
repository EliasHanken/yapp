//! Whole games that were really played, or are known for their end, from the first move to
//! the last. Each move is said back just as it's in the books.

use super::super::game::Why;
use super::super::position::Side;
use super::Table;

/// Play `moves` as they're written; how the game ended.
fn whole(moves: &str) -> (Why, Option<Side>, Option<Side>) {
    let mut table = Table::new();
    for typed in moves.split_whitespace() {
        assert_eq!(table.game.ended(), None, "before {typed}");
        assert_eq!(table.play(typed).as_deref(), Ok(typed));
    }
    table.ended().unwrap()
}

const WHITE_MATES: (Why, Option<Side>, Option<Side>) =
    (Why::Mate, Some(Side::Black), Some(Side::White));

#[test]
fn morphy_at_the_opera_1858() {
    let end = whole(
        "e4 e5 Nf3 d6 d4 Bg4 dxe5 Bxf3 Qxf3 dxe5 Bc4 Nf6 Qb3 Qe7 Nc3 c6 Bg5 b5 Nxb5 cxb5 \
         Bxb5+ Nbd7 O-O-O Rd8 Rxd7 Rxd7 Rd1 Qe6 Bxd7+ Nxd7 Qb8+ Nxb8 Rd8#",
    );
    assert_eq!(end, WHITE_MATES);
}

#[test]
fn the_immortal_game_1851() {
    let end = whole(
        "e4 e5 f4 exf4 Bc4 Qh4+ Kf1 b5 Bxb5 Nf6 Nf3 Qh6 d3 Nh5 Nh4 Qg5 Nf5 c6 g4 Nf6 Rg1 \
         cxb5 h4 Qg6 h5 Qg5 Qf3 Ng8 Bxf4 Qf6 Nc3 Bc5 Nd5 Qxb2 Bd6 Bxg1 e5 Qxa1+ Ke2 Na6 \
         Nxg7+ Kd8 Qf6+ Nxf6 Be7#",
    );
    assert_eq!(end, WHITE_MATES);
}

#[test]
fn byrne_against_fischer_1956() {
    let end = whole(
        "Nf3 Nf6 c4 g6 Nc3 Bg7 d4 O-O Bf4 d5 Qb3 dxc4 Qxc4 c6 e4 Nbd7 Rd1 Nb6 Qc5 Bg4 Bg5 \
         Na4 Qa3 Nxc3 bxc3 Nxe4 Bxe7 Qb6 Bc4 Nxc3 Bc5 Rfe8+ Kf1 Be6 Bxb6 Bxc4+ Kg1 Ne2+ \
         Kf1 Nxd4+ Kg1 Ne2+ Kf1 Nc3+ Kg1 axb6 Qb4 Ra4 Qxb6 Nxd1 h3 Rxa2 Kh2 Nxf2 Re1 Rxe1 \
         Qd8+ Bf8 Nxe1 Bd5 Nf3 Ne4 Qb8 b5 h4 h5 Ne5 Kg7 Kg1 Bc5+ Kf1 Ng3+ Ke1 Bb4+ Kd1 \
         Bb3+ Kc1 Ne2+ Kb1 Nc3+ Kc1 Rc2#",
    );
    assert_eq!(end, (Why::Mate, Some(Side::White), Some(Side::Black)));
}

#[test]
fn gundersen_against_faul_1928_mates_en_passant() {
    let end = whole(
        "e4 e6 d4 d5 e5 c5 c3 cxd4 cxd4 Bb4+ Nc3 Nc6 Nf3 Nge7 Bd3 O-O Bxh7+ Kxh7 Ng5+ Kg6 \
         h4 Nxd4 Qg4 f5 h5+ Kh6 Nxe6+ g5 hxg6#",
    );
    assert_eq!(end, WHITE_MATES);
}

#[test]
fn loyds_ten_moves_to_no_move_left() {
    let end =
        whole("e3 a5 Qh5 Ra6 Qxa5 h5 h4 Rah6 Qxc7 f6 Qxd7+ Kf7 Qxb7 Qd3 Qxb8 Qh7 Qxc8 Kg6 Qe6");
    assert_eq!(end, (Why::NoMove, None, None));
}

#[test]
fn the_shortest_mate_there_is() {
    let end = whole("f3 e5 g4 Qh4#");
    assert_eq!(end, (Why::Mate, Some(Side::White), Some(Side::Black)));
}
