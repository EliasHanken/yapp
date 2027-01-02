//! The five computers, with engines that do each thing wrong (`engines/`, one shell script for
//! each). A real one: `examples/chess_computers.rs`.

use std::path::PathBuf;
use std::time::Duration;

use crate::chess::engine::{Computer, Engines, MOST, Nobody, Opponent, Silent};
use crate::chess::position::{Move, Position};

pub(super) fn engines(name: &str) -> Engines {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let file = here.join(format!("src/chess/tests/engines/{name}.sh"));
    assert!(file.is_file(), "{name}");
    Engines::new(Some(file))
}

/// It plays both sides, `count` half moves of a game.
async fn plays(one: &mut Opponent, count: usize) -> Result<String, Silent> {
    let mut played = Vec::new();
    for _ in 0..count {
        played.push(one.play(&played).await?);
    }
    Ok(said(&played))
}

fn said(moves: &[Move]) -> String {
    let all: Vec<String> = moves.iter().map(Move::to_string).collect();
    all.join(" ")
}

#[tokio::test]
async fn a_computer_answers_with_a_move() {
    let mut pip = engines("well").sit(Computer::Pip).unwrap();
    let all = plays(&mut pip, 6).await;
    assert_eq!(all.unwrap(), "e2e4 e7e5 g1f3 b8c6 f1c4 g8f6");
}

#[tokio::test]
async fn an_engine_that_fails_in_the_middle_is_started_again_with_the_whole_game() {
    for wrong in [
        "hangs_then",
        "dies_then",
        "nonsense_then",
        "illegal_then",
        "endless_then",
    ] {
        let mut moss = engines(wrong).sit(Computer::Moss).unwrap();
        let all = plays(&mut moss, 3).await;
        assert_eq!(all.as_deref(), Ok("e2e4 e7e5 g1f3"), "{wrong}");
    }
}

#[tokio::test]
async fn an_engine_that_never_answers_is_said_to_be_silent() {
    let mut quill = engines("hangs").sit(Computer::Quill).unwrap();
    assert_eq!(quill.play(&[]).await, Err(Silent));
}

#[tokio::test]
async fn two_games_dont_share_an_engine() {
    // This one plays something else the second time it's asked.
    let engines = engines("remembers");
    let mut one = engines.sit(Computer::Crumb).unwrap();
    let mut other = engines.sit(Computer::Crumb).unwrap();
    assert_eq!(said(&[one.play(&[]).await.unwrap()]), "e2e4");
    assert_eq!(said(&[other.play(&[]).await.unwrap()]), "e2e4");
    assert_eq!(said(&[one.play(&[]).await.unwrap()]), "h2h3");
}

#[tokio::test]
async fn an_answer_nobody_waited_for_isnt_taken_for_the_next() {
    let mut pip = engines("hangs_then").sit(Computer::Pip).unwrap();
    let first = [pip.play(&[]).await.unwrap()];
    let was = pip.process();
    let stopped = tokio::time::timeout(Duration::from_millis(50), pip.play(&first));
    assert!(stopped.await.is_err());
    assert_eq!(said(&[pip.play(&first).await.unwrap()]), "e7e5");
    assert_ne!(pip.process(), was);
}

#[tokio::test]
async fn eight_play_at_once_and_a_ninth_when_one_gets_up() {
    let engines = engines("well");
    let mut all: Vec<_> = (0..MOST)
        .map(|_| engines.sit(Computer::Granite).unwrap())
        .collect();
    assert_eq!(engines.sit(Computer::Pip).err(), Some(Nobody::AllBusy));
    all.pop();
    assert!(engines.sit(Computer::Pip).is_ok());
}

#[tokio::test]
async fn a_server_without_an_engine_says_so() {
    let gone = PathBuf::from("/nowhere/an-engine");
    for engines in [Engines::new(None), Engines::new(Some(gone))] {
        assert_eq!(engines.sit(Computer::Pip).err(), Some(Nobody::NotHere));
    }
}

#[tokio::test]
async fn an_engine_that_cant_play_here_is_offered_to_nobody() {
    for (wrong, why) in [("too_new", "signal: 4 (SIGILL)"), ("hangs", "no answer")] {
        let engines = engines(wrong);
        let said = engines.try_out(Duration::from_secs(1)).await.unwrap_err();
        assert!(said.to_string().contains(why), "{wrong}: {said}");
        let engines = engines.if_they_play(Duration::from_secs(1)).await;
        assert!(!engines.are_here(), "{wrong}");
    }
    let well = engines("well").if_they_play(Duration::from_secs(20)).await;
    assert!(well.are_here());
    let all: Vec<_> = (0..MOST).map(|_| well.sit(Computer::Pip)).collect();
    assert!(
        all.iter().all(Result::is_ok),
        "the trial's place is free again"
    );
}

#[tokio::test]
async fn nothing_is_asked_about_a_game_thats_over_or_wasnt_played() {
    let mut position = Position::start();
    let mut mate = Vec::new();
    for typed in ["f2f3", "e7e5", "g2g4", "d8h4"] {
        let mv = *position
            .moves()
            .iter()
            .find(|m| m.to_string() == typed)
            .unwrap();
        position.play(mv).unwrap();
        mate.push(mv);
    }
    let mut pip = engines("well").sit(Computer::Pip).unwrap();
    assert_eq!(pip.play(&mate).await, Err(Silent));
    assert_eq!(pip.play(&mate[1..]).await, Err(Silent));
    assert_eq!(pip.process(), None);
}

/// By `/proc`, so on Linux alone.
#[cfg(target_os = "linux")]
mod process {
    use super::*;

    #[tokio::test]
    async fn it_stands_behind_and_knows_nothing_of_the_bot() {
        let mut pip = engines("well").sit(Computer::Pip).unwrap();
        pip.play(&[]).await.unwrap();
        let it = format!("/proc/{}", pip.process().unwrap());
        let stat = std::fs::read_to_string(format!("{it}/stat")).unwrap();
        let (_, after) = stat.rsplit_once(')').unwrap();
        // The 19th of all, and two came before the bracket.
        assert_eq!(after.split_whitespace().nth(16), Some("10"));
        assert_eq!(std::fs::read(format!("{it}/environ")).unwrap(), b"");
    }

    #[tokio::test]
    async fn it_ends_with_its_game() {
        let mut pip = engines("well").sit(Computer::Pip).unwrap();
        pip.play(&[]).await.unwrap();
        let it = PathBuf::from(format!("/proc/{}", pip.process().unwrap()));
        assert!(it.exists());
        drop(pip);
        let gone = async {
            while it.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), gone)
            .await
            .unwrap();
    }
}
