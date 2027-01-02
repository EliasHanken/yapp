//! The five's openings can be played, and are left as soon as the other does something else.

use crate::chess::engine::Computer;
use crate::chess::openings::{next, of};
use crate::chess::position::{Move, Position};

fn moves(line: &str) -> Vec<Move> {
    let mut position = Position::start();
    let play = |typed: &str| {
        let all = position.moves();
        let mv = all.into_iter().find(|mv| mv.to_string() == typed);
        let mv = mv.unwrap_or_else(|| panic!("{typed} in {line}"));
        position.play(mv).unwrap();
        mv
    };
    line.split_whitespace().map(play).collect()
}

#[test]
fn every_line_can_be_played_and_is_known_to_its_end() {
    for computer in Computer::ALL {
        for line in of(computer) {
            let all = moves(line);
            assert_eq!(all.len(), 6, "{line}");
            for (n, _) in all.iter().enumerate() {
                assert!(next(computer, &all[..n]).is_some(), "{line}");
            }
            assert_eq!(next(computer, &all), None, "{line}");
        }
    }
}

#[test]
fn each_has_an_answer_to_both_usual_first_moves() {
    for computer in Computer::ALL {
        for first in ["e2e4", "d2d4"] {
            let knows = next(computer, &moves(first)).is_some();
            assert!(knows, "{computer:?} after {first}");
        }
    }
}

#[test]
fn what_nobody_wrote_down_is_left_to_the_engine() {
    assert_eq!(next(Computer::Pip, &moves("a2a3")), None);
    assert_eq!(next(Computer::Pip, &moves("e2e4 e7e5 h2h4")), None);
}
