//! Moves as people type them.

use super::super::notation::{Unclear, read};
use super::super::position::Position;

/// `typed` in the position `fen`: the move, or why not.
fn says(fen: &str, typed: &str) -> Result<String, Unclear> {
    read(&Position::at(fen), typed).map(|mv| mv.to_string())
}

fn is(fen: &str, typed: &str, mv: &str) {
    assert_eq!(says(fen, typed).as_deref(), Ok(mv), "{typed}");
}

fn isnt(fen: &str, typed: &str, why: Unclear) {
    assert_eq!(says(fen, typed), Err(why), "{typed}");
}

const FIRST: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
const CASTLES: &str = "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1";
/// Pawns on e4 and c4 can take on d5, and the b pawn or the bishop on c4.
const TAKES: &str = "4k3/8/8/3p4/2p1P3/1P1B4/8/4K3 w - - 0 1";
const KNIGHTS: &str = "4k3/8/8/8/8/5N2/8/RN2K3 w - - 0 1";
const PAWN: &str = "3r2k1/4P3/8/8/8/8/8/4K3 w - - 0 1";

#[test]
fn every_way_to_write_a_move() {
    for typed in [
        "Nf3", "nf3", "g1f3", "g1-f3", "Ng1f3", "Ngf3", "N1f3", " N f 3 ", "Nf3+!?",
    ] {
        is(FIRST, typed, "g1f3");
    }
    for typed in ["e4", "e2e4", "e2-e4"] {
        is(FIRST, typed, "e2e4");
    }
    for typed in ["O-O", "0-0", "o-o", "O-O+", "e1g1"] {
        is(CASTLES, typed, "e1g1");
    }
    for typed in ["O-O-O", "0-0-0", "e1c1"] {
        is(CASTLES, typed, "e1c1");
    }
    for typed in ["exd5", "ed5", "e4d5", "e4xd5"] {
        is(TAKES, typed, "e4d5");
    }
    for typed in ["Bxc4", "Bc4"] {
        is(TAKES, typed, "d3c4");
    }
}

#[test]
fn a_small_b_is_the_file() {
    is(TAKES, "bxc4", "b3c4");
    is(TAKES, "bc4", "b3c4");
}

#[test]
fn what_the_pawn_becomes_has_to_be_said() {
    for typed in ["e8=Q", "e8Q", "e8q", "e7e8q", "e7e8=Q", "e8=Q+"] {
        is(PAWN, typed, "e7e8q");
    }
    is(PAWN, "exd8=N", "e7d8n");
    is(PAWN, "e7d8b", "e7d8b");
    for typed in ["e8", "e7e8", "exd8", "e7d8"] {
        isnt(PAWN, typed, Unclear::BecomesWhat);
    }
    isnt(PAWN, "e8=K", Unclear::NotAMove);
    isnt(PAWN, "Kf1=Q", Unclear::Impossible);
    isnt(FIRST, "e4=Q", Unclear::Impossible);
}

#[test]
fn two_that_could_are_never_guessed() {
    let both = match says(KNIGHTS, "Nd2") {
        Err(Unclear::WhichOne(both)) => both,
        other => panic!("{other:?}"),
    };
    let mut both: Vec<String> = both.iter().map(ToString::to_string).collect();
    both.sort();
    assert_eq!(both, ["b1d2", "f3d2"]);
    is(KNIGHTS, "Nbd2", "b1d2");
    is(KNIGHTS, "N3d2", "f3d2");
    is(KNIGHTS, "f3d2", "f3d2");
    // Where one of the two is pinned, the other is meant.
    is("4k3/4r3/8/8/8/4N3/8/N3K3 w - - 0 1", "Nc2", "a1c2");
}

#[test]
fn what_cannot_be_played_says_so() {
    for typed in [
        "Nf4", "e5", "Ke2", "O-O", "e7e5", "g1g3", "Nxf3", "exd3", "e3e4",
    ] {
        isnt(FIRST, typed, Unclear::Impossible);
    }
    // A pawn that takes says from where, or somebody takes who meant to step.
    isnt(TAKES, "d5", Unclear::Impossible);
    // Castling isn't a king's step, nor taking one's own rook.
    isnt(CASTLES, "Kg1", Unclear::Impossible);
    isnt(CASTLES, "e1h1", Unclear::Impossible);
}

#[test]
fn what_is_no_move_says_so() {
    for typed in [
        "",
        " ",
        "+",
        "e",
        "4",
        "e9",
        "i4",
        "Nf",
        "Xf3",
        "hello",
        "O-O-O-O",
        "O",
        "--",
        "=Q",
        "e2e4e5",
        "NNf3",
        "Nf3=",
        "é4",
        "♘f3",
        "e2 e4 and then some more of it",
    ] {
        isnt(FIRST, typed, Unclear::NotAMove);
    }
}
