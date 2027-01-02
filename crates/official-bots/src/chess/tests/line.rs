//! What the server says of the tables, as the desk hears it.

use tokio::sync::mpsc;
use yapp_bot::Error;
use yapp_bot::games::{AtTable, GamePlayerId, Happens, Person, ProgramTableId, Says, To};
use yapp_domain::GameTableId;

use super::super::desk::{Event, PlayerId, Word};
use super::super::engine::Engines;
use super::super::line::{events_of, says_of, sits};
use super::super::live::LIVE;
use super::SECOND;
use crate::kit::fake::Fake;

fn at(table: ProgramTableId, people: &[(u8, Option<GamePlayerId>)]) -> AtTable {
    let person = |(seat, player): &(u8, Option<GamePlayerId>)| Person {
        seat: *seat,
        player: *player,
    };
    AtTable {
        table,
        game: serde_json::from_str("\"Chess\"").unwrap(),
        people: people.iter().map(person).collect(),
    }
}

/// Who an event names, and how they're called.
fn people(event: &Event) -> Vec<(u8, PlayerId, String)> {
    let Event::Here { people, .. } = event else {
        panic!("{event:?}")
    };
    let one = |p: &super::super::desk::Someone| (p.seat, p.player.clone(), p.name.clone());
    people.iter().map(one).collect()
}

#[test]
fn everybody_is_a_guest_by_their_seat() {
    let (table, other) = (ProgramTableId::random(), ProgramTableId::random());
    let ada = GamePlayerId::random();
    let there = events_of(Happens::There(vec![
        at(table, &[(1, Some(ada)), (2, None)]),
        at(other, &[(2, None)]),
    ]));
    assert_eq!(there.len(), 3);
    assert_eq!(there[0], Event::There);
    let first = people(&there[1]);
    assert_eq!(first[0].1.number(), Some(ada));
    assert!(first[1].1.is_guest() && first[1].1.number().is_none());
    let names: Vec<_> = first
        .iter()
        .map(|(seat, _, name)| (*seat, &**name))
        .collect();
    assert_eq!(names, [(1, "Guest 1"), (2, "Guest 2")]);
    assert_ne!(first[1].1, people(&there[2])[0].1, "at another table");
    let again = events_of(Happens::Here(at(table, &[(2, None)])));
    assert_eq!(first[1], people(&again[0])[0], "the same as before");
    let gone = Event::Gone {
        table: GameTableId::from_uuid(table.as_uuid()),
    };
    assert_eq!(events_of(Happens::Gone(table)), [gone]);
}

/// Another page that names this program: nobody's game goes on there.
#[test]
fn each_game_has_its_own_tables() {
    let channel = |game: &str| {
        let game = serde_json::from_value(serde_json::json!(game)).unwrap();
        let table = AtTable {
            game,
            ..at(ProgramTableId::random(), &[(1, None)])
        };
        match &events_of(Happens::Here(table))[0] {
            Event::Here { channel, .. } => *channel,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(channel("Chess"), channel("chess"));
    assert_ne!(channel("Chess"), channel("Chess 2"));
}

#[test]
fn whoever_takes_their_yes_back_is_forgotten() {
    let ada = GamePlayerId::random();
    let events = events_of(Happens::Forget(ada));
    let [Event::Forgotten { player }] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(player.number(), Some(ada));
}

/// Whatever ended the line, what isn't kept yet is kept: unless another has its place, whose
/// games these are now.
#[tokio::test(start_paused = true)]
async fn as_its_line_ends_all_is_kept_but_for_a_line_that_was_taken() {
    for taken in [false, true] {
        let keeps = Fake::new();
        let on = keeps.clone();
        let line = async move |tells: mpsc::Sender<Happens>, mut hears: mpsc::Receiver<Says>| {
            let table = ProgramTableId::random();
            let two = [1, 2].map(|seat| (seat, Some(GamePlayerId::random())));
            let there = Happens::There(vec![at(table, &two)]);
            tells.send(there).await.unwrap();
            // Longer than the first write.
            tokio::time::sleep(SECOND).await;
            for seat in [1, 2] {
                let m = r#"{"move":{"typed":"e4","ply":0}}"#.to_owned();
                tells.send(Happens::Said { table, seat, m }).await.unwrap();
            }
            // One of its words to a page says so.
            let played =
                |says: &Says| matches!(says, Says::Say { m, .. } if m.contains(r#""said":"e4""#));
            while !played(&hears.recv().await.unwrap()) {}
            let moves = &on.state().kept[LIVE]["games"][0]["game"]["moves"];
            assert_eq!(moves, "", "not kept yet");
            match taken {
                true => Err(Error::Replaced),
                false => Ok(()),
            }
        };
        sits(&keeps, Engines::new(None), line).await;
        let moves = keeps.state().kept[LIVE]["games"][0]["game"]["moves"].clone();
        assert_eq!(moves == "", taken, "{moves}");
    }
}

#[test]
fn a_word_goes_back_to_the_seat_it_is_for() {
    let table = ProgramTableId::random();
    let word = Word {
        table: GameTableId::from_uuid(table.as_uuid()),
        seat: 3,
        m: "1".to_owned(),
    };
    let (to, m) = (To::Seat(3), "1".to_owned());
    assert_eq!(says_of(word), Says::Say { table, to, m });
}
