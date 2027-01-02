//! Somebody plays a computer: at the desk with moves by hand, and once with an engine.

use serde_json::{Value, json};
use yapp_domain::{ChannelId, GameTableId};

use super::super::desk::{Desk, Event, MOST_GAMES, PlayerId, Someone, Word};
use super::super::engine::{Engines, MOST, Silent};
use super::super::live::Live;
use super::super::position::{Move, Position};
use super::super::words::Tells;
use super::engine::engines;
use super::{MINUTE, OffsetDateTime, SECOND, START};

const ADA: u8 = 1;
const BO: u8 = 2;

/// The desk with an engine that's never asked, and what was said to whom.
struct Room {
    desk: Desk,
    now: OffsetDateTime,
    table: GameTableId,
    channel: ChannelId,
    heard: Vec<(u8, Value)>,
}

impl Room {
    fn new(engines: Engines) -> Room {
        let mut room = Room {
            desk: Desk::new(START, fastrand::Rng::with_seed(7)),
            now: START,
            table: GameTableId::new(),
            channel: ChannelId::new(),
            heard: Vec::new(),
        };
        room.desk.has_engines(engines);
        room.happens(Event::There);
        room
    }

    /// Ada sits there and has asked for Pip.
    fn with_pip() -> Room {
        let mut room = Room::new(engines("well"));
        room.sit(&[ADA]);
        room.says(ADA, json!({"computer": "pip"}));
        room
    }

    fn hear(&mut self, words: Vec<Word>) {
        let words = words.into_iter();
        self.heard
            .extend(words.map(|w| (w.seat, serde_json::from_str(&w.m).unwrap())));
    }

    fn happens(&mut self, event: Event) {
        let words = self.desk.handle(event, self.now);
        self.hear(words);
    }

    fn sit(&mut self, seats: &[u8]) {
        self.sit_as(seats, |seat| {
            PlayerId::try_from(format!("player-{seat}")).unwrap()
        });
    }

    fn sit_as(&mut self, seats: &[u8], who: impl Fn(u8) -> PlayerId) {
        let someone = |seat: &u8| Someone {
            seat: *seat,
            player: who(*seat),
            name: format!("Guest {seat}"),
        };
        self.happens(Event::Here {
            table: self.table,
            channel: self.channel,
            people: seats.iter().map(someone).collect(),
        });
    }

    /// Two people play at a table of their own.
    fn two_elsewhere(&mut self) {
        let table = GameTableId::new();
        let people = [ADA, BO].map(|seat| Someone {
            seat,
            player: PlayerId::guest(table, seat),
            name: format!("Guest {seat}"),
        });
        let (channel, people) = (self.channel, people.to_vec());
        let here = Event::Here {
            table,
            channel,
            people,
        };
        // Said at another table, so it isn't kept here.
        drop(self.desk.handle(here, self.now));
    }

    /// How the games ended is written by now.
    fn is_written(&mut self) {
        let (_, ends) = self.desk.live(self.now);
        let words = self.desk.kept(&ends, self.now);
        self.hear(words);
    }

    /// What `seat` heard last.
    fn heard_last(&self, seat: u8) -> &Value {
        let mut theirs = self.heard.iter().rev().filter(|(to, _)| *to == seat);
        &theirs.next().unwrap().1
    }

    fn says(&mut self, seat: u8, m: Value) {
        let (table, m) = (self.table, m.to_string());
        self.happens(Event::Said { table, seat, m });
    }

    fn wait(&mut self, seconds: u32) {
        for _ in 0..seconds {
            self.now += SECOND;
            let words = self.desk.tick(self.now);
            self.hear(words);
        }
    }

    /// The last word to `seat` that has `what`.
    fn last(&self, seat: u8, what: &str) -> Value {
        let theirs = self.heard.iter().rev().filter(|(to, _)| *to == seat);
        let mut those = theirs.filter_map(|(_, m)| m.get(what));
        those.next().cloned().unwrap_or_default()
    }

    fn game(&self) -> Value {
        self.last(ADA, "game")
    }

    /// The computer thinks, and comes to `move_`, or to nothing. Whether it had to.
    fn thinks(&mut self, move_: Option<&str>) -> bool {
        let Some(thought) = self.desk.thoughts().pop() else {
            return false;
        };
        let mut position = Position::start();
        for mv in &thought.played {
            position.play(*mv).unwrap();
        }
        let of = |typed: &str| -> Move {
            let moves = position.moves();
            *moves.iter().find(|m| m.to_string() == typed).unwrap()
        };
        let words = self
            .desk
            .has_thought(thought, move_.map(of).ok_or(Silent), self.now);
        self.hear(words);
        true
    }

    /// Ada's first move, and Pip's.
    fn one_each(&mut self) {
        if self.game()["you"] == "b" {
            assert!(self.thinks(Some("e2e4")));
            self.says(ADA, json!({"move": {"typed": "e5", "ply": 1}}));
        } else {
            self.says(ADA, json!({"move": {"typed": "e4", "ply": 0}}));
            assert!(self.thinks(Some("e7e5")));
        }
        assert_eq!(self.game()["ply"], 2);
    }
}

#[test]
fn five_are_offered_where_theres_an_engine() {
    let mut room = Room::new(engines("well"));
    room.sit(&[ADA]);
    let five = room.last(ADA, "computers");
    assert_eq!(five.as_array().unwrap().len(), 5);
    assert_eq!(five[1], json!({"id": "pip", "name": "Pip"}));

    let mut none = Room::new(Engines::new(None));
    none.sit(&[ADA]);
    assert_eq!(none.last(ADA, "computers"), Value::Null);
    none.says(ADA, json!({"computer": "pip"}));
    assert_eq!(none.last(ADA, "no")["why"], "no_computers");
    assert_eq!(none.game(), Value::Null);
}

#[test]
fn a_game_against_one_begins_at_once_and_it_moves_when_its_its_turn() {
    let mut room = Room::with_pip();
    let game = room.game();
    let you = usize::from(game["you"] == "b");
    assert_eq!(game["computer"], "pip");
    assert_eq!(game["names"][you], "Guest 1");
    assert_eq!(game["names"][1 - you], "Pip");
    room.one_each();
    // Once for each turn, and not for hers.
    let hers = room.game()["turn"] == room.game()["you"];
    assert_eq!(room.thinks(Some("g1f3")), !hers);
    assert!(!room.thinks(None));
}

#[test]
fn the_other_has_white_the_next_time() {
    let mut room = Room::with_pip();
    let first = room.game()["you"].clone();
    room.one_each();
    room.says(ADA, json!("give_up"));
    room.is_written();
    assert_eq!(room.game()["end"]["why"], "gave_up");
    room.says(ADA, json!({"computer": "moss"}));
    assert_eq!(room.game()["ply"], 0);
    assert_eq!(room.game()["computer"], "moss");
    assert_ne!(room.game()["you"], first);
}

#[test]
fn its_thinking_costs_it_no_time_and_nobody_is_told_that_its_away() {
    let mut room = Room::with_pip();
    room.one_each();
    if room.game()["turn"] == room.game()["you"] {
        room.says(ADA, json!({"move": {"typed": "g1f3", "ply": 2}}));
    }
    room.says(ADA, json!("hi"));
    let before = room.game();
    assert_ne!(before["turn"], before["you"]);
    // Longer than it has for the whole game. Asked again, all of it is told anew.
    room.wait(11 * 60);
    room.says(ADA, json!("hi"));
    assert_eq!(room.game(), before);
    for no in ["waits", "awaited", "gone", "over"] {
        assert_eq!(before[no], false, "{no}");
    }
    assert!(room.thinks(Some(if before["you"] == "w" { "b8c6" } else { "g1f3" })));
    // Hers goes by.
    room.wait(60);
    room.says(ADA, json!("hi"));
    let you = usize::from(before["you"] == "b");
    let left = |game: &Value| game["left"][you].as_u64().unwrap();
    let gone = left(&before) - left(&room.game());
    assert_eq!(u128::from(gone), MINUTE.as_millis());
}

#[test]
fn it_never_agrees_to_a_draw() {
    let mut room = Room::with_pip();
    room.one_each();
    assert_eq!(room.game()["may_offer"], false);
    room.says(ADA, json!("offer"));
    assert_eq!(room.last(ADA, "no")["why"], "too_soon");
    assert_eq!(room.game()["offer"], Value::Null);
}

#[test]
fn a_game_whose_engine_fails_is_called_off() {
    let mut room = Room::with_pip();
    room.one_each();
    if room.game()["turn"] == room.game()["you"] {
        room.says(ADA, json!({"move": {"typed": "g1f3", "ply": 2}}));
    }
    assert!(room.thinks(None));
    assert_eq!(room.game()["over"], true);
    room.is_written();
    assert_eq!(room.game()["end"]["winner"], Value::Null);
}

#[test]
fn after_a_stop_the_game_goes_on_if_theres_still_an_engine() {
    for (engine, goes_on) in [(engines("well"), true), (Engines::new(None), false)] {
        let mut room = Room::with_pip();
        room.one_each();
        if room.game()["turn"] == room.game()["you"] {
            room.says(ADA, json!({"move": {"typed": "g1f3", "ply": 2}}));
        }
        let (live, _) = room.desk.live(room.now);
        let (chance, older) = (fastrand::Rng::with_seed(1), Default::default());
        room.desk = Desk::read(live, &older, room.now, chance).unwrap();
        room.desk.has_engines(engine);
        room.now += MINUTE;
        room.happens(Event::There);
        room.sit(&[ADA]);
        assert_eq!(room.game()["over"], !goes_on);
        assert_eq!(room.game()["awaited"], false);
        assert_eq!(room.thinks(None), goes_on);
    }
}

#[test]
fn while_the_bot_is_away_nothing_is_thought_about() {
    let mut room = Room::with_pip();
    room.one_each();
    if room.game()["turn"] == room.game()["you"] {
        room.says(ADA, json!({"move": {"typed": "g1f3", "ply": 2}}));
    }
    room.happens(Event::Away);
    assert!(!room.thinks(None));
    room.happens(Event::There);
    room.sit(&[ADA]);
    assert!(room.thinks(None));
}

#[test]
fn whoever_plays_gets_no_second_game_and_a_ninth_hears_that_all_are_busy() {
    let engines = engines("well");
    let mut room = Room::new(engines.clone());
    room.sit(&[ADA]);
    room.says(ADA, json!({"computer": "pip"}));
    room.says(ADA, json!({"computer": "moss"}));
    assert_eq!(room.game()["computer"], "pip");
    let others: Vec<_> = (1..MOST)
        .map(|_| engines.sit(super::super::engine::Computer::Pip).unwrap())
        .collect();
    // At the same table: two can each play one.
    room.sit(&[ADA, BO]);
    room.says(BO, json!({"computer": "pip"}));
    assert_eq!(room.last(BO, "no")["why"], "computers_busy");
    drop(others);
    room.says(BO, json!({"computer": "pip"}));
    assert_eq!(room.last(BO, "game")["computer"], "pip");
    // Over, it has got up.
    room.says(ADA, json!("give_up"));
    let left: Vec<_> = (0..MOST)
        .map_while(|_| engines.sit(super::super::engine::Computer::Pip).ok())
        .collect();
    assert_eq!(left.len(), MOST - 1);
}

/// Whoever closes the game and opens it again as a guest is a new one. Eight times over, nobody else
/// would find a computer that's free.
#[test]
fn a_guest_who_gets_up_leaves_the_computer_to_others() {
    let engines = engines("well");
    let mut room = Room::new(engines.clone());
    let table = room.table;
    let free = || {
        let all = (0..MOST).map_while(|_| engines.sit(super::super::engine::Computer::Pip).ok());
        all.collect::<Vec<_>>().len()
    };
    for seat in 1..=MOST as u8 + 1 {
        room.sit_as(&[seat], |seat| PlayerId::guest(table, seat));
        room.says(seat, json!({"computer": "pip"}));
        assert_eq!(room.last(seat, "game")["computer"], "pip", "{seat}");
        assert_eq!(free(), MOST - 1);
    }
    room.sit(&[]);
    assert_eq!(free(), MOST);

    // Whoever has a number comes back to it, and a line that's lost for everybody is nobody's leaving.
    room.sit(&[ADA]);
    room.says(ADA, json!({"computer": "moss"}));
    room.sit(&[]);
    assert_eq!(free(), MOST - 1);
    room.sit(&[ADA]);
    assert_eq!(room.game()["over"], false);
    room.says(ADA, json!("give_up"));
    room.is_written();
    room.sit_as(&[BO], |seat| PlayerId::guest(table, seat));
    room.says(BO, json!({"computer": "pip"}));
    room.happens(Event::Away);
    room.happens(Event::There);
    room.sit_as(&[BO], |seat| PlayerId::guest(table, seat));
    assert_eq!(room.last(BO, "game")["over"], false);
    assert_eq!(free(), MOST - 1);
}

#[test]
fn what_a_page_hears_of_them_is_as_it_reads_it() {
    let five = Tells::Computers(vec![super::super::engine::Computer::Crumb.into()]);
    let said = r#"{"computers":[{"id":"crumb","name":"Crumb"}]}"#;
    assert_eq!(five.to_json(), said);
}

/// Else one seat's quick games would fill the places of the whole community, one end after another.
#[test]
fn the_next_game_waits_until_its_told_how_the_last_one_ended() {
    let mut room = Room::with_pip();
    room.says(ADA, json!("give_up"));
    for _ in 0..3 {
        room.says(ADA, json!({"computer": "moss"}));
    }
    assert_eq!(room.game()["computer"], "pip");
    assert_eq!(room.desk.games.iter().flatten().count(), 1);
    room.is_written();
    room.says(ADA, json!({"computer": "moss"}));
    assert_eq!(room.game()["computer"], "moss");

    // It isn't written at all: told anyway after a while, and then the next one is free too.
    room.says(ADA, json!("give_up"));
    room.says(ADA, json!({"computer": "quill"}));
    assert_eq!(room.game()["computer"], "moss");
    room.wait(11);
    room.says(ADA, json!({"computer": "quill"}));
    assert_eq!(room.game()["computer"], "quill");
}

#[test]
fn where_theres_no_room_for_another_game_the_last_ones_end_stays_to_be_read() {
    let mut room = Room::with_pip();
    room.says(ADA, json!("give_up"));
    room.is_written();
    // The last of them takes the place her end was at.
    for _ in 0..MOST_GAMES {
        room.two_elsewhere();
    }
    room.says(ADA, json!({"computer": "moss"}));
    assert_eq!(room.heard_last(ADA)["no"]["why"], "computers_busy");
    room.says(ADA, json!("hi"));
    assert_eq!(room.game()["computer"], "pip");
    assert_eq!(room.heard_last(ADA)["game"]["end"]["why"], "called_off");
}

#[test]
fn whoever_plays_another_has_seen_how_the_last_one_ended() {
    let mut room = Room::with_pip();
    room.says(ADA, json!("give_up"));
    room.is_written();
    room.says(ADA, json!({"computer": "moss"}));
    // Nobody else has to see the first one's end, and no computer ever does.
    assert_eq!(room.desk.games.iter().flatten().count(), 1);
    room.says(ADA, json!("give_up"));
    room.is_written();
    room.says(ADA, json!("again"));
    assert_eq!(room.heard_last(ADA), "waiting");
    assert_eq!(room.desk.games.iter().flatten().count(), 0);
}

/// She pressed *Play* and waits for somebody. That's answered by the computer, so how its game
/// ended is there to be read.
#[test]
fn whoever_was_ready_for_somebody_reads_how_it_ended_against_a_computer() {
    let mut room = Room::new(engines("well"));
    room.sit(&[ADA]);
    room.says(ADA, json!("again"));
    assert_eq!(room.desk.ready.len(), 1);
    room.says(ADA, json!({"computer": "pip"}));
    room.says(ADA, json!("give_up"));
    room.is_written();
    assert_eq!(room.heard_last(ADA)["game"]["end"]["why"], "called_off");
}

/// A game of hers can't be read any more, so she's asked before the next. A computer is an answer
/// too, and a computer is never asked.
#[test]
fn whoever_lost_a_game_and_plays_a_computer_isnt_asked_again() {
    let mut room = Room::with_pip();
    room.one_each();
    let (live, _) = room.desk.live(room.now);
    let mut live = serde_json::to_value(live).unwrap();
    live["games"][0]["game"] = json!("?");
    let live = Live::read(&live, room.now).unwrap().unwrap();
    let chance = fastrand::Rng::with_seed(1);
    room.desk = Desk::read(live, &Default::default(), room.now, chance).unwrap();
    room.desk.has_engines(engines("well"));
    let asked: Vec<_> = room.desk.unsure.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(asked, ["player-1"]);
    room.happens(Event::There);
    room.sit(&[ADA]);
    assert_eq!(room.heard_last(ADA), "over");
    room.says(ADA, json!({"computer": "moss"}));
    assert_eq!(room.game()["computer"], "moss");
    assert!(room.desk.unsure.is_empty());
}

#[test]
fn a_third_hears_who_plays_which_computer() {
    let mut room = Room::with_pip();
    room.sit(&[ADA, BO]);
    let pip = json!({"against": {"seat": 1, "name": "Pip"}});
    assert_eq!(*room.heard_last(BO), pip);
    // Two can each play one, and a third hears of one of them.
    room.says(BO, json!({"computer": "moss"}));
    room.sit(&[ADA, BO, 3]);
    assert_eq!(*room.heard_last(3), pip);
    room.says(ADA, json!("give_up"));
    let moss = json!({"against": {"seat": 2, "name": "Moss"}});
    assert_eq!(*room.heard_last(3), moss);
}
