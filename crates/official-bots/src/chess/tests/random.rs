//! Games played at random to their end, and whether what's said about them fits together.

use std::collections::HashMap;

use super::super::clock::Limit;
use super::super::game::{Game, LONGEST, Why};
use super::super::notation::read;
use super::super::position::{Move, Position, Side, Square, Stuck};
use super::START;

/// The position as the rules see it, worked out apart from the library's own comparison:
/// en passant counts only if one of the moves is it.
fn key(position: &Position) -> String {
    let fen = position.board().to_string();
    let mut parts = fen.split(' ');
    let same: Vec<&str> = parts.by_ref().take(3).collect();
    let en_passant = position
        .moves()
        .into_iter()
        .any(|mv| position.takes(mv) && position.piece(mv.to).is_none());
    let there = parts.next().filter(|_| en_passant).unwrap_or("-");
    format!("{} {there}", same.join(" "))
}

/// Each move is said in a way that means only it, and no other squares are taken for one.
fn check_words(position: &Position, rng: &mut fastrand::Rng) {
    let moves = position.moves();
    for mv in &moves {
        let said = position.clone().play(*mv).unwrap();
        assert_eq!(read(position, &said), Ok(*mv), "{said}");
        assert_eq!(read(position, &mv.to_string()), Ok(*mv));
    }
    for _ in 0..8 {
        let mut any = || Square::index(rng.usize(..64));
        let mv = Move {
            from: any(),
            to: any(),
            becomes: None,
        };
        let may = moves.contains(&mv);
        assert_eq!(read(position, &mv.to_string()).is_ok(), may);
        assert_eq!(position.clone().play(mv).is_some(), may);
    }
}

/// One game to its end. With `closely`, everything along the way is looked at.
fn one(seed: u64, closely: bool) -> Game {
    let mut rng = fastrand::Rng::with_seed(seed);
    let mut game = Game::new(Limit::Five, START);
    let mut seen: HashMap<String, usize> = HashMap::new();
    seen.insert(key(game.position()), 1);
    let (mut quiet, mut most) = (0, 1);
    while game.ended().is_none() {
        if closely {
            check_words(game.position(), &mut rng);
        }
        let moves = game.moves();
        let mv = *rng.choice(&moves).expect("a game that goes on has moves");
        let loud = game.position().takes(mv)
            || game.position().piece(mv.from) == Some(cozy_chess::Piece::Pawn);
        quiet = if loud { 0 } else { quiet + 1 };
        game.play(game.turn(), game.ply(), &mv.to_string(), START)
            .unwrap();
        if closely {
            let times = seen.entry(key(game.position())).or_default();
            *times += 1;
            most = *times;
            let ended = game.ended().map(|end| end.why);
            assert!(most < 3 || ended.is_some(), "seed {seed}: three times");
            assert!(ended != Some(Why::ThreeTimes) || most == 3, "seed {seed}");
            assert_eq!(usize::from(game.position().quiet()), quiet, "seed {seed}");
        }
    }
    let end = game.ended().unwrap();
    let (position, turn) = (game.position(), game.turn());
    let few = !Side::BOTH.iter().any(|s| position.could_mate(*s));
    match end.why {
        Why::Mate => {
            assert_eq!(position.stuck(), Some(Stuck::Mate));
            assert_eq!((end.loser, end.winner), (Some(turn), Some(turn.other())));
            assert!(
                position.could_mate(turn.other()),
                "seed {seed}: by the table it couldn't"
            );
        }
        Why::NoMove => assert_eq!(position.stuck(), Some(Stuck::NoMove)),
        Why::TooFew => assert!(few),
        Why::ThreeTimes => assert!(!closely || most == 3),
        Why::FiftyMoves => assert_eq!(quiet, 100),
        Why::TooLong => assert_eq!(game.ply(), LONGEST),
        other => panic!("seed {seed}: {other:?} without anybody doing it"),
    }
    assert!(end.why == Why::Mate || (end.loser, end.winner) == (None, None));
    game
}

/// Written down in two parts and read again, it's the same.
fn there_and_back(game: &Game, before: usize) {
    let again = Game::read(&game.write(before), &game.older(before), START).unwrap();
    assert_eq!(again.played(), game.played());
    assert_eq!(again.position(), game.position());
    assert_eq!(again.ended(), game.ended());
}

#[test]
fn random_games_never_contradict_themselves() {
    for seed in 0..12 {
        let game = one(seed, true);
        there_and_back(&game, game.ply() / 2);
    }
}

#[test]
#[ignore = "100,000 games; how to run it is at the top of tests/mod.rs"]
fn a_hundred_thousand_random_games() {
    let mut ends: HashMap<String, u32> = HashMap::new();
    let mut longest = 0;
    for seed in 0..100_000 {
        let game = one(seed, seed % 100 == 0);
        there_and_back(&game, game.ply() / 40 * 40);
        *ends
            .entry(format!("{:?}", game.ended().unwrap().why))
            .or_default() += 1;
        longest = longest.max(game.ply());
    }
    println!("{ends:?}, the longest had {longest} half moves");
}
