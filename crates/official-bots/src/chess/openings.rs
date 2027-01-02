//! How each of the five likes to begin: a few known lines, and after those the engine plays
//! alone. All are sound, so nobody is stronger or weaker by them
//! (docs/plans/2026-12-26-chess.md, section 6, *The manner*).

use super::engine::Computer;
use super::position::Move;

/// Both sides' moves. It plays White or Black in them, as long as the other goes along.
pub(super) fn of(computer: Computer) -> &'static [&'static str] {
    match computer {
        // Pieces out, and nothing clever.
        Computer::Crumb => &[
            "e2e4 e7e5 g1f3 b8c6 b1c3 g8f6",
            "d2d4 d7d5 g1f3 g8f6 e2e3 e7e6",
        ],
        // At the king.
        Computer::Pip => &[
            "e2e4 e7e5 b1c3 g8f6 f2f4 d7d5",
            "e2e4 c7c5 g1f3 d7d6 d2d4 c5d4",
            "d2d4 f7f5 g2g3 g8f6 f1g2 g7g6",
        ],
        Computer::Moss => &[
            "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5",
            "e2e4 d7d5 e4d5 d8d5 b1c3 d5a5",
            "d2d4 g8f6 c2c4 g7g6 b1c3 f8g7",
        ],
        // A pawn for the attack, offered by either.
        Computer::Quill => &[
            "d2d4 d7d5 c2c4 c7c6 g1f3 g8f6",
            "e2e4 e7e5 g1f3 b8c6 d2d4 e5d4",
            "e2e4 c7c5 g1f3 b8c6 d2d4 c5d4",
        ],
        // Solid first.
        Computer::Granite => &[
            "d2d4 d7d5 c2c4 e7e6 b1c3 g8f6",
            "c2c4 e7e5 b1c3 g8f6 g1f3 b8c6",
            "e2e4 c7c6 d2d4 d7d5 b1c3 d5e4",
        ],
    }
}

/// One of the moves that `computer` knows after `played`, as the squares are written.
pub(super) fn next(computer: Computer, played: &[Move]) -> Option<&'static str> {
    let so_far: Vec<String> = played.iter().map(Move::to_string).collect();
    let goes_on = |line: &&'static str| {
        let mut moves = line.split(' ');
        so_far
            .iter()
            .all(|mv| moves.next() == Some(mv.as_str()))
            .then(|| moves.next())?
    };
    let known: Vec<&str> = of(computer).iter().filter_map(goes_on).collect();
    fastrand::choice(known)
}
