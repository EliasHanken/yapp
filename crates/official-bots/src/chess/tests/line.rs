//! What the server says of the tables, as the desk hears it.

use yapp_bot::games::{AtTable, GamePlayerId, Happens, Person, ProgramTableId, Says, To};
use yapp_domain::GameTableId;

use super::super::desk::{Event, PlayerId, Word};
use super::super::line::{events_of, says_of};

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
    assert!(people(&events_of(Happens::Gone(table))[0]).is_empty());
}

#[test]
fn whoever_takes_their_yes_back_leaves_first() {
    let ada = GamePlayerId::random();
    let events = events_of(Happens::Forget(ada));
    let [
        Event::Left {
            player,
            own_choice: true,
            ..
        },
        Event::Forgotten { player: also },
    ] = &events[..]
    else {
        panic!("{events:?}")
    };
    assert_eq!((player.number(), player), (Some(ada), also));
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
