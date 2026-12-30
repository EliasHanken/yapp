//! Two people, a third, and a changed page at one table.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use yapp_domain::{ChannelId, GameTableId};
use yapp_protocol::bot_storage::MAX_STORAGE_VALUE_BYTES;

use super::super::desk::{Desk, Event, MOST_GAMES, MOST_READY, PlayerId, Someone, Word};
use super::super::live::{Live, Older};
use super::super::settings::{KEYS, People, settings_key, without};
use super::{BEAT, Duration, MINUTE, OffsetDateTime, SECOND, START};

const ADA: (u8, &str) = (1, "Ada");
const BO: (u8, &str) = (2, "Bo");
const CLEO: (u8, &str) = (3, "Cleo");

fn id(name: &str) -> PlayerId {
    PlayerId::try_from(format!("player-{name}")).unwrap()
}

/// The desk, what's kept, and each seat's last word of every kind, as its page has them.
struct Room {
    desk: Desk,
    now: OffsetDateTime,
    table: GameTableId,
    channel: ChannelId,
    heard: BTreeMap<(GameTableId, u8), Vec<Value>>,
    olders: BTreeMap<usize, String>,
    /// What each seat was told of its own settings.
    settings: Vec<(u8, Value)>,
}

impl Room {
    fn new() -> Room {
        let mut room = Room {
            desk: Desk::new(START, fastrand::Rng::with_seed(7)),
            now: START,
            table: GameTableId::new(),
            channel: ChannelId::new(),
            heard: BTreeMap::new(),
            olders: BTreeMap::new(),
            settings: Vec::new(),
        };
        room.desk.people = People::read(vec![None; KEYS]);
        room.happens(Event::There);
        room
    }

    /// Ada and Bo are at the board, and it's White's first move.
    fn two() -> Room {
        let mut room = Room::new();
        room.sit(&[ADA, BO]);
        room
    }

    /// The same after `moves`.
    fn after(moves: &str) -> Room {
        let mut room = Room::two();
        room.all(moves);
        room
    }

    fn hear(&mut self, words: Vec<Word>) {
        for word in words {
            let m: Value = serde_json::from_str(&word.m).unwrap();
            if let Some(settings) = m.get("settings") {
                self.settings.push((word.seat, settings.clone()));
                continue;
            }
            let heard = self.heard.entry((word.table, word.seat)).or_default();
            heard.push(m);
        }
    }

    fn happens(&mut self, event: Event) {
        let words = self.desk.handle(event, self.now);
        self.hear(words);
    }

    fn sit(&mut self, people: &[(u8, &str)]) {
        self.sit_at(self.table, people);
    }

    fn sit_at(&mut self, table: GameTableId, people: &[(u8, &str)]) {
        let someone = |(seat, name): &(u8, &str)| Someone {
            seat: *seat,
            player: id(name),
            name: (*name).to_owned(),
        };
        self.happens(Event::Here {
            table,
            channel: self.channel,
            people: people.iter().map(someone).collect(),
        });
    }

    fn says(&mut self, who: (u8, &str), m: Value) {
        let (table, seat) = (self.table, who.0);
        let m = m.to_string();
        self.happens(Event::Said { table, seat, m });
    }

    /// The last word to `who`.
    fn last(&self, who: (u8, &str)) -> Value {
        let heard = self.heard.get(&(self.table, who.0));
        heard.and_then(|h| h.last()).cloned().unwrap_or_default()
    }

    /// The game as `who` was told it last.
    fn game(&self, who: (u8, &str)) -> Value {
        let heard = self.heard.get(&(self.table, who.0)).unwrap();
        heard
            .iter()
            .rev()
            .find_map(|w| w.get("game"))
            .cloned()
            .unwrap()
    }

    fn how_many(&self) -> usize {
        self.heard.values().map(Vec::len).sum()
    }

    /// White, then Black.
    fn sides(&self) -> [(u8, &'static str); 2] {
        match self.game(ADA)["you"].as_str().unwrap() {
            "w" => [ADA, BO],
            _ => [BO, ADA],
        }
    }

    fn mover(&self) -> (u8, &'static str) {
        let [white, black] = self.sides();
        if self.game(ADA)["turn"] == "w" {
            white
        } else {
            black
        }
    }

    fn all(&mut self, moves: &str) {
        for typed in moves.split_whitespace() {
            let (who, ply) = (self.mover(), self.game(ADA)["ply"].clone());
            self.says(who, json!({"move": {"typed": typed, "ply": ply}}));
            let now = &self.game(who)["ply"];
            assert_eq!(now.as_u64(), ply.as_u64().map(|p| p + 1), "{typed}");
        }
    }

    fn wait(&mut self, long: Duration) {
        let until = self.now + long;
        while self.now < until {
            self.now = until.min(self.now + BEAT);
            let words = self.desk.tick(self.now);
            self.hear(words);
        }
    }

    fn keep(&mut self) -> Live {
        while let Some(older) = self.desk.older() {
            let Older { place, moves, .. } = older.clone();
            self.olders.insert(place, moves);
            self.desk.older_kept(&older);
        }
        let (live, ends) = self.desk.live(self.now);
        let words = self.desk.kept(&ends, self.now);
        self.hear(words);
        live
    }

    /// The bot stops, and starts again `long` after it last kept its games.
    fn starts_again(&mut self, long: Duration) {
        let live = self.keep();
        self.now += long;
        let text = serde_json::to_string(&live).unwrap();
        let live: Live = serde_json::from_str(&text).unwrap();
        assert!(
            live.needs()
                .iter()
                .all(|place| self.olders.contains_key(place))
        );
        let chance = fastrand::Rng::with_seed(8);
        self.desk = Desk::read(live, &self.olders, self.now, chance).unwrap();
        self.happens(Event::There);
    }
}

fn mv(typed: &str, ply: usize) -> Value {
    json!({"move": {"typed": typed, "ply": ply}})
}

#[test]
fn one_waits_and_with_the_second_a_game_begins() {
    let mut room = Room::new();
    room.sit(&[ADA]);
    assert_eq!(room.last(ADA), "waiting");
    room.sit(&[ADA, BO]);
    let [white, black] = room.sides();
    let (w, b) = (
        room.last(white)["game"].clone(),
        room.last(black)["game"].clone(),
    );
    assert_eq!((&w["you"], &b["you"]), (&json!("w"), &json!("b")));
    assert_eq!(w["names"], json!([white.1, black.1]));
    assert_eq!(w["board"], "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
    assert_eq!(w["moves"], json!([]));
    assert_eq!(
        (&w["minutes"], &w["left"]),
        (&json!(10), &json!([600_000, 600_000]))
    );
    assert_eq!(w["first"], 120_000);
    assert_eq!(w["may"].as_array().unwrap().len(), 20);
    // What White may do is White's to know, though anybody could work it out.
    assert_eq!(b["may"], json!([]));
}

#[test]
fn who_has_white_is_chance() {
    let white = |seed| {
        let mut room = Room::new();
        room.desk = Desk::new(START, fastrand::Rng::with_seed(seed));
        room.happens(Event::There);
        room.sit(&[ADA, BO]);
        room.sides()[0] == ADA
    };
    let times = (0..40).filter(|seed| white(*seed)).count();
    assert!((8..=32).contains(&times), "{times} of 40");
}

#[test]
fn a_move_reaches_both_and_only_the_next_one_may_move() {
    let mut room = Room::two();
    let [white, black] = room.sides();
    room.says(white, mv("e2e4", 0));
    for who in [white, black] {
        let game = room.last(who)["game"].clone();
        assert_eq!(
            (&game["said"], &game["last"]),
            (&json!("e4"), &json!("e2e4"))
        );
        assert_eq!((&game["ply"], &game["turn"]), (&json!(1), &json!("b")));
        assert_eq!(
            game["board"],
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR"
        );
        // The page has the others already.
        assert_eq!(game.get("moves"), None);
        let may = game["may"].as_array().unwrap().len();
        assert_eq!(may, if who == black { 20 } else { 0 });
    }
}

#[test]
fn a_changed_page_moves_nothing_that_isnt_its_own() {
    let mut room = Room::two();
    let [white, black] = room.sides();
    room.sit(&[ADA, BO, CLEO]);
    let said = |room: &mut Room, who, m| {
        room.says(who, m);
        room.last(who)
    };
    let no = |why: &str| json!({"no": {"why": why}});
    // Not its turn, for the other, an illegal one, for another board, twice.
    assert_eq!(said(&mut room, black, mv("e7e5", 0)), no("not_your_turn"));
    assert_eq!(said(&mut room, black, mv("e2e4", 0)), no("not_your_turn"));
    assert_eq!(said(&mut room, white, mv("e2e5", 0)), no("impossible"));
    assert_eq!(said(&mut room, white, mv("e2e4", 4)), no("other_board"));
    room.says(white, mv("e2e4", 0));
    assert_eq!(said(&mut room, white, mv("e2e4", 0)), no("other_board"));
    assert_eq!(said(&mut room, white, json!("claim")), no("too_soon"));
    assert_eq!(said(&mut room, white, json!("accept")), no("no_offer"));
    assert_eq!(said(&mut room, white, json!("call_off")), no("too_soon"));
    // Somebody who doesn't play, a seat that nobody has, and what isn't a word of ours.
    let before = (room.game(white), room.how_many());
    for asks in [
        "offer", "accept", "refuse", "give_up", "claim", "call_off", "again",
    ] {
        room.says(CLEO, json!(asks));
        room.says((9, "Nobody"), json!(asks));
    }
    room.says(CLEO, mv("e7e5", 1));
    room.says(
        black,
        json!({"move": {"typed": "e7e5", "ply": 1, "side": "w"}}),
    );
    room.says(black, json!({"i_won": true}));
    room.says(black, json!("x".repeat(20_000)));
    assert_eq!((room.game(white), room.how_many()), before);
}

#[test]
fn a_third_hears_that_its_taken_and_nothing_else() {
    let mut room = Room::two();
    room.sit(&[ADA, BO, CLEO]);
    assert_eq!(room.last(CLEO), "full");
    room.all("e4 e5 Nf3");
    room.says(CLEO, json!("hi"));
    let heard = &room.heard[&(room.table, CLEO.0)];
    assert!(heard.iter().all(|word| word == "full"), "{heard:?}");
}

#[test]
fn what_isnt_clear_is_asked_back() {
    let mut room = Room::after("Nf3 a6 d3 a5");
    let white = room.sides()[0];
    room.says(white, mv("Nd2", 4));
    let which = json!({"no": {"why": "which", "which": ["b1d2", "f3d2"]}});
    assert_eq!(room.last(white), which);
    room.says(white, mv("hello", 4));
    assert_eq!(room.last(white), json!({"no": {"why": "not_a_move"}}));
}

#[test]
fn a_mate_is_on_the_board_at_once_and_who_won_once_its_kept() {
    let mut room = Room::after("f3 e5 g4 Qh4");
    let [white, black] = room.sides();
    let game = room.game(white);
    assert_eq!(
        (&game["over"], &game["check"]),
        (&json!(true), &json!(true))
    );
    assert_eq!((&game["end"], &game["runs"]), (&Value::Null, &json!(false)));
    room.keep();
    let end = json!({"why": "mate", "winner": "b", "loser": "w"});
    assert_eq!(room.game(white)["end"], end);
    assert_eq!(room.game(black)["end"], end);
}

#[test]
fn if_nothing_can_be_kept_its_told_all_the_same() {
    let mut room = Room::after("f3 e5 g4 Qh4");
    room.wait(8 * SECOND);
    assert_eq!(room.game(ADA)["end"], Value::Null);
    room.wait(4 * SECOND);
    assert_eq!(room.game(ADA)["end"]["winner"], "b");
}

#[test]
fn a_draw_is_offered_refused_by_moving_and_agreed() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.says(white, json!("offer"));
    assert_eq!(room.game(black)["offer"], "w");
    assert_eq!(room.game(white)["may_offer"], false);
    assert_eq!(room.game(black)["may_offer"], true);
    room.says(white, json!("offer"));
    assert_eq!(room.last(white), json!({"no": {"why": "offered_already"}}));
    room.all("Nf3 Nc6");
    assert_eq!(room.game(black)["offer"], Value::Null);
    room.says(black, json!("offer"));
    room.says(white, json!("refuse"));
    assert_eq!(room.game(black)["offer"], Value::Null);
    room.all("d4 d6");
    room.says(black, json!("offer"));
    room.says(white, json!("accept"));
    room.keep();
    assert_eq!(
        room.game(white)["end"],
        json!({"why": "agreed", "winner": null, "loser": null})
    );
}

#[test]
fn giving_up_is_the_players_own() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.says(white, json!("give_up"));
    room.keep();
    let end = json!({"why": "gave_up", "winner": "b", "loser": "w"});
    assert_eq!(room.game(black)["end"], end);
    room.says(black, json!("give_up"));
    assert_eq!(room.last(black), json!({"no": {"why": "over"}}));
}

#[test]
fn whoever_is_gone_for_a_minute_can_be_claimed_against() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.sit(&[white]);
    let game = room.game(white);
    assert_eq!(
        (&game["gone"], &game["claim"]),
        (&json!(true), &Value::Null)
    );
    room.wait(58 * SECOND);
    assert_eq!(room.game(white)["claim"], Value::Null);
    room.wait(4 * SECOND);
    assert_eq!(room.game(white)["claim"], "win");
    // Back in time: the same game, all of it.
    room.sit(&[white, (5, black.1)]);
    assert_eq!(room.game(white)["claim"], Value::Null);
    let back = room.last((5, black.1))["game"].clone();
    assert_eq!(
        (&back["you"], &back["moves"]),
        (&json!("b"), &json!(["e4", "e5"]))
    );
    room.sit(&[white]);
    room.wait(62 * SECOND);
    room.says(white, json!("claim"));
    room.keep();
    let end = json!({"why": "claimed", "winner": "w", "loser": "b"});
    assert_eq!(room.game(white)["end"], end);
}

#[test]
fn a_clock_goes_on_while_its_player_is_gone() {
    let mut room = Room::after("e4 e5");
    let black = room.sides()[1];
    room.sit(&[black]);
    room.wait(9 * MINUTE + 58 * SECOND);
    assert_eq!(room.game(black)["over"], false);
    room.wait(4 * SECOND);
    room.keep();
    assert_eq!(room.game(black)["end"]["why"], "time");
}

#[test]
fn leaving_for_good_gives_up_and_being_taken_out_doesnt() {
    for (own_choice, why, moves) in [
        (true, "left", "e4 e5"),
        (false, "called_off", "e4 e5"),
        (true, "called_off", "e4"),
    ] {
        let mut room = Room::after(moves);
        let [white, black] = room.sides();
        let (channel, player) = (room.channel, id(black.1));
        // Another channel's news is nothing to this game.
        room.happens(Event::Left {
            channel: ChannelId::new(),
            player: player.clone(),
            own_choice,
        });
        assert_eq!(room.game(white)["over"], false);
        room.happens(Event::Left {
            channel,
            player,
            own_choice,
        });
        room.keep();
        assert_eq!(room.game(white)["end"]["why"], why);
    }
}

#[test]
fn a_first_move_that_doesnt_come_calls_it_off() {
    let mut room = Room::two();
    room.wait(2 * MINUTE + 2 * SECOND);
    room.keep();
    assert_eq!(
        room.game(ADA)["end"],
        json!({"why": "called_off", "winner": null, "loser": null})
    );
}

#[test]
fn pages_arent_told_the_time_all_the_time() {
    let mut room = Room::after("e4 e5");
    let before = room.how_many();
    room.wait(3 * MINUTE);
    assert_eq!(room.how_many(), before, "a page counts by itself");
    let white = room.sides()[0];
    room.says(white, json!("hi"));
    assert_eq!(room.game(white)["left"], json!([420_000, 600_000]));
}

#[test]
fn a_page_that_asks_without_end_isnt_answered_without_end() {
    let mut room = Room::after("e4 e5");
    let before = room.how_many();
    for _ in 0..1_000 {
        room.says(ADA, json!("hi"));
    }
    assert!(room.how_many() - before <= 10);
    room.now += SECOND;
    room.says(ADA, json!("there"));
    assert_eq!(room.last(ADA), "there");
}

#[test]
fn while_the_bot_is_away_nobodys_clock_goes() {
    let mut room = Room::after("e4 e5");
    room.wait(10 * SECOND);
    room.happens(Event::Away);
    room.wait(5 * MINUTE);
    room.happens(Event::There);
    // The other alone, at a table with another number: White's clock waits a minute.
    let [white, black] = room.sides();
    room.table = GameTableId::new();
    room.sit(&[black]);
    let game = room.game(black);
    assert_eq!(
        (&game["left"][0], &game["runs"]),
        (&json!(590_000), &json!(false))
    );
    assert_eq!(
        (&game["waits"], &game["gone"]),
        (&json!(true), &json!(false))
    );
    room.wait(20 * SECOND);
    room.sit(&[black, white]);
    let game = room.game(white);
    assert_eq!(
        (&game["left"][0], &game["runs"]),
        (&json!(590_000), &json!(true))
    );
    assert_eq!(game["moves"], json!(["e4", "e5"]));
    assert_eq!(game["may_call_off"], false);
}

#[test]
fn back_at_two_tables_they_still_play_each_other() {
    let mut room = Room::after("e4 e5");
    room.happens(Event::Away);
    room.happens(Event::There);
    let [white, black] = room.sides();
    let (one, two) = (GameTableId::new(), GameTableId::new());
    room.sit_at(one, &[white]);
    room.sit_at(two, &[black]);
    room.table = one;
    room.says(white, mv("Nf3", 2));
    room.table = two;
    assert_eq!(room.game(black)["said"], "Nf3");
}

#[test]
fn a_bot_that_starts_again_knows_every_game() {
    let mut room = Room::after("e4 e5 Nf3");
    room.wait(30 * SECOND);
    room.starts_again(MINUTE);
    let [white, black] = room.sides();
    room.sit(&[ADA, BO]);
    let game = room.game(black);
    assert_eq!(game["moves"], json!(["e4", "e5", "Nf3"]));
    assert_eq!(game["left"], json!([600_000, 570_000]));
    assert_eq!(game["names"], json!([white.1, black.1]));
    room.all("Nc6");
}

#[test]
fn after_ten_minutes_away_either_may_call_it_off() {
    for (away, may) in [(9 * MINUTE, false), (10 * MINUTE, true)] {
        let mut room = Room::after("e4 e5");
        room.starts_again(away);
        room.sit(&[ADA, BO]);
        assert_eq!(room.game(ADA)["may_call_off"], may);
        room.says(ADA, json!("call_off"));
        assert_eq!(room.game(ADA)["over"], may);
    }
    // Playing on settles it.
    let mut room = Room::after("e4 e5");
    room.starts_again(10 * MINUTE);
    room.sit(&[ADA, BO]);
    room.all("Nf3");
    room.says(ADA, json!("call_off"));
    assert_eq!(room.last(ADA), json!({"no": {"why": "too_soon"}}));
}

#[test]
fn a_long_game_is_kept_in_two_parts() {
    let mut room = Room::two();
    for pawn in 0..12 {
        room.wait(SECOND);
        // A pawn move in between, so that nothing comes three times.
        let file = ["a", "b", "c", "d", "e", "h"][pawn / 2];
        match pawn % 2 {
            0 => room.all(&format!("Nf3 Nf6 Ng1 Ng8 {file}3")),
            _ => room.all(&format!("Nf6 Nf3 Ng8 Ng1 {file}6")),
        }
    }
    let moves = room.game(ADA)["ply"].as_u64().unwrap();
    assert_eq!(moves, 60);
    room.starts_again(MINUTE);
    assert_eq!(
        room.olders[&0].len(),
        80,
        "forty half moves, two letters each"
    );
    room.sit(&[ADA, BO]);
    assert_eq!(room.game(ADA)["moves"].as_array().unwrap().len(), 60);
}

#[test]
fn as_many_games_as_fit_are_kept_in_one_value() {
    let mut room = Room::new();
    let name =
        |n: usize| (format!("{n:02}").chars().chain("😀".repeat(40).chars())).collect::<String>();
    let mut tables = Vec::new();
    for n in 0..=MOST_GAMES {
        let table = GameTableId::new();
        tables.push(table);
        let someone = |seat: u8| Someone {
            seat,
            player: PlayerId::try_from(format!("{:0>40}", 2 * n + usize::from(seat))).unwrap(),
            name: name(n),
        };
        let people = vec![someone(1), someone(2)];
        room.happens(Event::Here {
            table,
            channel: room.channel,
            people,
        });
    }
    let last = &room.heard[&(tables[MOST_GAMES], 1)];
    assert_eq!(last.last().unwrap(), "busy");
    let mut chance = fastrand::Rng::with_seed(3);
    for going in room.desk.games.iter_mut().flatten() {
        // As many as there are before the first forty go, and an offer.
        going.game = loop {
            let (mut game, mut now) = (going.game.clone(), START);
            while game.ended().is_none() && game.ply() < 79 {
                let mv = chance.choice(game.moves()).unwrap().to_string();
                now += Duration::from_millis(1234);
                game.play(game.turn(), game.ply(), &mv, now).unwrap();
            }
            if game.offer(super::Side::White, now).is_ok() {
                break game;
            }
        };
    }
    for n in 0..MOST_READY {
        let id = PlayerId::try_from(format!("{n:0>40}")).unwrap();
        room.desk.ready.push((room.channel, id));
    }
    let (live, _) = room.desk.live(START + MINUTE);
    let size = serde_json::to_string(&live).unwrap().len();
    assert!(size <= MAX_STORAGE_VALUE_BYTES, "{size}");
    assert!(
        size > MAX_STORAGE_VALUE_BYTES / 2,
        "{size}: do all twenty play?"
    );
    assert_eq!(serde_json::to_value(&live).unwrap()["lost"], false);
    // With as many who have to be asked it's too much: then everybody is.
    for n in 0..MOST_READY {
        let id = PlayerId::try_from(format!("{n:9>40}")).unwrap();
        room.desk.unsure.push((room.channel, id));
    }
    let live = serde_json::to_value(room.desk.live(START + MINUTE).0).unwrap();
    let size = live.to_string().len();
    assert!(size <= MAX_STORAGE_VALUE_BYTES, "{size}");
    assert_eq!(live["lost"], true);
    assert_eq!(live["unsure"], json!([]));
    // With fewer games there's room for them.
    for going in room.desk.games.iter_mut().take(5) {
        *going = None;
    }
    let live = serde_json::to_value(room.desk.live(START + MINUTE).0).unwrap();
    assert_eq!(live["lost"], false);
    assert_eq!(live["unsure"].as_array().unwrap().len(), MOST_READY);
}

#[test]
fn one_broken_game_harms_no_other_and_a_newer_one_is_left_alone() {
    let mut room = Room::after("e4 e5");
    let other = GameTableId::new();
    room.sit_at(other, &[(1, "Cleo"), (2, "Dan")]);
    let live = serde_json::to_value(room.keep()).unwrap();
    let read = |live: &Value| {
        let live: Live = serde_json::from_value(live.clone()).unwrap();
        let chance = fastrand::Rng::with_seed(1);
        Desk::read(live, &BTreeMap::new(), START, chance)
    };
    let going = |desk: &Desk| desk.games.iter().flatten().count();
    assert_eq!(going(&read(&live).unwrap()), 2);
    let mut broken = live.clone();
    broken["games"][0] = json!({"what": 1});
    let mut desk = read(&broken).unwrap();
    assert_eq!(going(&desk), 1);
    let mut newer = live.clone();
    newer["v"] = json!(2);
    assert!(read(&newer).is_err());
    // One game by a later program: kept as it is, and its place isn't used.
    let mut newer = live;
    newer["games"][0]["game"] = json!({"v": 9, "clever": true});
    desk = read(&newer).unwrap();
    assert_eq!(going(&desk), 1);
    let again = serde_json::to_value(desk.live(START).0).unwrap();
    assert!(
        again["games"]
            .as_array()
            .unwrap()
            .contains(&newer["games"][0])
    );
}

#[test]
fn after_the_end_two_who_want_to_play_again_and_change_sides() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.says(white, json!("give_up"));
    room.keep();
    room.says(black, json!("again"));
    assert_eq!(room.last(black), "waiting");
    assert_eq!(room.game(white)["next"], black.1);
    room.says(white, json!("again"));
    assert_eq!(room.sides(), [black, white]);
    assert_eq!(room.game(white)["ply"], 0);
}

#[test]
fn sides_change_also_after_a_start_in_between() {
    for seed in 0..8 {
        let mut room = Room::after("e4 e5");
        room.starts_again(MINUTE);
        room.desk.chance_of(seed);
        room.sit(&[ADA, BO]);
        let [white, black] = room.sides();
        room.says(white, json!("give_up"));
        room.keep();
        room.says(black, json!("again"));
        room.says(white, json!("again"));
        assert_eq!(room.sides(), [black, white]);
    }
}

#[test]
fn who_leaves_and_comes_back_after_the_end_begins_anew() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.says(white, json!("give_up"));
    room.keep();
    room.sit(&[black]);
    assert_eq!(room.game(black)["end"]["why"], "gave_up");
    room.sit(&[black, CLEO]);
    assert_eq!(room.last(CLEO), "waiting");
    assert_eq!(room.game(black)["next"], "Cleo");
    room.says(black, json!("again"));
    assert!(
        room.last(CLEO)["game"]["names"]
            .to_string()
            .contains("Cleo")
    );
    assert_eq!(
        room.desk.games.iter().flatten().count(),
        1,
        "the old one is gone"
    );
}

#[test]
fn how_it_ended_is_told_also_when_the_line_dropped_right_after() {
    for (kept, away) in [(true, SECOND), (false, SECOND), (true, 20 * MINUTE)] {
        let mut room = Room::after("f3 e5 g4 Qh4");
        if kept {
            room.keep();
        }
        room.happens(Event::Away);
        room.wait(away);
        room.happens(Event::There);
        let sides = room.sides();
        room.heard.clear();
        // Another number, and one after the other, as after a restart of the server.
        room.table = GameTableId::new();
        room.sit(&[ADA]);
        room.sit(&[ADA, BO]);
        room.keep();
        for who in sides {
            let game = room.game(who);
            assert_eq!((&game["ply"], &game["over"]), (&json!(4), &json!(true)));
            assert_eq!(game["end"]["why"], "mate", "{kept} {away:?}");
        }
        assert!(!room.desk.plays(), "nobody asked for another game");
    }
}

#[test]
fn a_full_house_takes_no_result_from_who_reads_it() {
    let mut room = Room::after("f3 e5 g4 Qh4");
    room.keep();
    let pair = |n: usize| [(1, format!("w{n}")), (2, format!("b{n}"))];
    let mut tables = Vec::new();
    for n in 0..MOST_GAMES {
        let table = GameTableId::new();
        tables.push(table);
        let pair = pair(n);
        room.sit_at(table, &[(1, &pair[0].1), (2, &pair[1].1)]);
    }
    // The twentieth has a game too.
    let last = room.heard[&(tables[MOST_GAMES - 1], 1)].last().unwrap();
    assert_eq!(last["game"]["ply"], 0);
    for who in [ADA, BO] {
        room.says(who, json!("hi"));
        assert_eq!(room.last(who)["game"]["end"]["why"], "mate");
    }
    let (live, _) = room.desk.live(room.now);
    let live = serde_json::to_value(live).unwrap();
    assert_eq!(live["games"].as_array().unwrap().len(), MOST_GAMES);
    // One place gets free: still nobody plays who didn't ask to.
    room.sit_at(tables[0], &[]);
    room.happens(Event::Left {
        channel: room.channel,
        player: id("w0"),
        own_choice: false,
    });
    room.keep();
    room.wait(11 * MINUTE);
    assert_eq!(room.last(ADA)["game"]["end"]["why"], "mate");
    room.says(ADA, json!("again"));
    room.says(BO, json!("again"));
    assert_eq!(room.last(ADA)["game"]["ply"], 0);
}

/// Fills every place, with Ada's and Bo's mate the first that went aside.
fn a_full_house() -> (Room, Vec<GameTableId>) {
    let mut room = Room::after("f3 e5 g4 Qh4");
    room.keep();
    let mut tables = Vec::new();
    for n in 0..MOST_GAMES {
        let table = GameTableId::new();
        tables.push(table);
        room.sit_at(table, &[(1, &format!("w{n}")), (2, &format!("b{n}"))]);
    }
    (room, tables)
}

#[test]
fn nobody_gets_a_game_unasked_after_a_full_house_and_a_restart() {
    let (mut room, _) = a_full_house();
    room.starts_again(MINUTE);
    room.sit(&[ADA, BO]);
    assert_eq!(
        (room.last(ADA), room.last(BO)),
        (json!("over"), json!("over"))
    );
    // Once more, before they've answered.
    room.starts_again(MINUTE);
    room.sit(&[ADA, BO]);
    assert_eq!(room.last(ADA), "over");
    room.wait(20 * MINUTE);
    assert_eq!(room.last(ADA), "over");
    let free = room.desk.games.iter_mut().find(|g| g.is_some()).unwrap();
    *free = None;
    room.says(ADA, json!("again"));
    assert_eq!(
        (room.last(ADA), room.last(BO)),
        (json!("waiting"), json!("over"))
    );
    room.says(BO, json!("again"));
    assert_eq!(room.last(ADA)["game"]["ply"], 0);
}

#[test]
fn after_an_ordinary_restart_nobody_is_asked_first() {
    let mut room = Room::after("e4");
    room.starts_again(MINUTE);
    room.sit_at(GameTableId::new(), &[(1, "Cleo"), (2, "Dan")]);
    assert_eq!(room.desk.games.iter().flatten().count(), 2);
}

#[test]
fn a_game_that_cant_be_read_gives_nobody_another_one_unasked() {
    let mut room = Room::after("e4 e5");
    let mut live = serde_json::to_value(room.keep()).unwrap();
    live["games"][0] = json!({"what": 1});
    let live = Live::read(&live, room.now).unwrap().unwrap();
    let chance = fastrand::Rng::with_seed(1);
    room.desk = Desk::read(live, &BTreeMap::new(), room.now, chance).unwrap();
    room.happens(Event::There);
    room.sit(&[ADA, BO]);
    assert_eq!(room.last(ADA), "over");
}

#[test]
fn results_left_open_dont_keep_others_from_playing_for_ever() {
    let mut room = Room::new();
    let mut n = 0;
    // Games that nobody gets up from, until no place is left.
    let mut tables = Vec::new();
    loop {
        let table = GameTableId::new();
        room.sit_at(table, &[(1, &format!("w{n}")), (2, &format!("b{n}"))]);
        n += 1;
        if room.heard[&(table, 1)].last().unwrap() == "busy" {
            room.sit_at(table, &[]);
            break;
        }
        tables.push(table);
        let m = json!("give_up").to_string();
        room.happens(Event::Said { table, seat: 1, m });
        room.keep();
    }
    assert!(tables.len() > MOST_GAMES);
    room.wait(30 * MINUTE);
    room.sit(&[ADA, BO]);
    assert_eq!(room.last(ADA), "busy");
    room.wait(31 * MINUTE);
    assert_eq!(room.last(ADA)["game"]["ply"], 0);
    // The oldest went, and those two aren't put into a new game.
    let last = |table, seat| room.heard[&(table, seat)].last().unwrap().clone();
    assert_eq!(last(tables[0], 1), "over");
    assert_eq!(last(tables[1], 1)["game"]["over"], true);
}

#[test]
fn without_a_time_the_games_are_read_all_the_same() {
    let mut room = Room::after("e4 e5");
    let live = serde_json::to_value(room.keep()).unwrap();
    let odd = [json!("noon"), json!(null), json!(1e300), json!(i64::MAX)];
    for at in odd.map(Some).into_iter().chain([None]) {
        let mut live = live.clone();
        match &at {
            Some(at) => live["at"] = at.clone(),
            None => drop(live.as_object_mut().unwrap().remove("at")),
        }
        let read = Live::read(&live, room.now).unwrap();
        let read = read.unwrap_or_else(|| panic!("{at:?}"));
        let chance = fastrand::Rng::with_seed(1);
        let desk = Desk::read(read, &BTreeMap::new(), room.now, chance).unwrap();
        assert_eq!(desk.games.iter().flatten().count(), 1, "{at:?}");
    }
}

#[test]
fn whoever_pressed_play_isnt_asked_again() {
    let stops: [fn(&mut Room); 2] = [
        |room| {
            room.happens(Event::Away);
            room.wait(SECOND);
            room.happens(Event::There);
        },
        |room| room.starts_again(MINUTE),
    ];
    for stop in stops {
        // Asked, since a bot before this one lost something.
        let (mut room, _) = a_full_house();
        room.starts_again(MINUTE);
        room.sit(&[ADA, BO]);
        room.says(ADA, json!("again"));
        assert_ne!(room.last(ADA), "over");
        stop(&mut room);
        room.sit(&[ADA, BO]);
        assert_ne!(room.last(ADA), "over");
        assert_eq!(room.last(BO), "over");
        *room.desk.games.iter_mut().find(|g| g.is_some()).unwrap() = None;
        room.says(BO, json!("again"));
        assert_eq!(room.last(ADA)["game"]["ply"], 0);

        // The same after a game of their own.
        let mut room = Room::after("f3 e5 g4 Qh4");
        room.keep();
        room.says(ADA, json!("again"));
        stop(&mut room);
        room.sit(&[ADA, BO]);
        assert_eq!(room.last(ADA), "waiting");
        assert_eq!(room.last(BO)["game"]["end"]["why"], "mate");
        // Who gets up and comes back later hasn't pressed anything.
        room.sit(&[BO]);
        assert_eq!(
            serde_json::to_value(room.keep()).unwrap()["ready"],
            json!([])
        );
    }
}

/// The server says first that Ada is forgotten, and only then who still sits there.
#[test]
fn whoever_is_forgotten_gets_no_new_game_under_the_old_number() {
    let mut room = Room::two();
    room.all("e4 e5");
    room.sit(&[ADA, BO, CLEO]);
    room.happens(Event::Forgotten { player: id("Ada") });
    assert_eq!(room.last(BO)["game"]["over"], json!(true));
    let live = serde_json::to_value(room.keep()).unwrap();
    assert!(!live.to_string().contains("player-Ada"), "{live}");
    assert_eq!(room.last(CLEO), "waiting");
    assert!(!room.desk.has(&id("Ada")));
    // Not even if the server were to name her once more, and it's said only once.
    room.happens(Event::Forgotten { player: id("Ada") });
    room.sit(&[ADA, BO, CLEO]);
    assert!(!room.desk.has(&id("Ada")));
    assert_eq!(room.desk.forgets, [id("Ada")]);
    // A guest now, she plays with Cleo; Bo still looks at how it ended.
    room.sit(&[BO, CLEO, (4, "guest")]);
    assert_eq!(room.last((4, ""))["game"]["ply"], 0);
}

/// All of them, each one other than at first.
fn others() -> Value {
    json!({
        "premoves": false, "knows_premoves": true, "queen": true, "ask_to_give_up": false,
        "ask_moves": true, "goals": false, "last": false, "names": false, "board": "warm",
    })
}

/// The day `now` is, as it's kept.
fn day(now: time::OffsetDateTime) -> i64 {
    now.unix_timestamp() / 86_400
}

#[test]
fn settings_are_each_players_own_and_kept() {
    let mut room = Room::two();
    assert_eq!(room.settings, [(1, json!(null)), (2, json!(null))]);
    room.settings.clear();
    let words = room.how_many();
    room.says(ADA, json!({"settings": others()}));
    assert_eq!(room.how_many(), words, "nobody hears of it");
    // At another table, on another computer, she has them; Bo has his.
    room.sit_at(GameTableId::new(), &[ADA, BO]);
    assert_eq!(room.settings[..], [(1, others()), (2, json!(null))]);
    // One key, and nothing about Bo.
    let (n, part) = room.desk.people.next().unwrap();
    assert_eq!((n, room.desk.people.next()), (0, None));
    let kept = serde_json::to_value(&part).unwrap();
    let today = day(START);
    assert_eq!(kept, json!({"player-Ada": format!("pkqumgln=w@{today}")}));
    // Forgotten, there's nothing left to write or to tell.
    room.says(ADA, json!({"settings": {"queen": false}}));
    room.happens(Event::Forgotten { player: id("Ada") });
    room.settings.clear();
    // Until it's told who sits there now, that's nobody.
    room.says(ADA, json!("hi"));
    assert_eq!(room.settings, []);
    room.sit(&[(1, "guest"), BO]);
    assert_eq!(room.settings, [(1, json!(null))]);
    let kept = room.desk.people.next().unwrap();
    assert_eq!(serde_json::to_value(kept).unwrap(), json!([0, {}]));
    assert!(settings_key(KEYS - 1).ends_with('4'));
}

/// Ada's as `told`, after a bot read `stored`; then what's written once she says `changes`.
fn changed(stored: &Value, changes: &Value) -> (Value, Value) {
    let mut room = Room::two();
    let mut all = vec![None; KEYS];
    all[3] = Some(stored.clone());
    room.desk.people = People::read(all);
    room.settings.clear();
    room.says(ADA, json!("hi"));
    let told = room.settings[0].1.clone();
    room.says(ADA, json!({"settings": changes}));
    let kept = room.desk.people.next();
    let kept = kept.map(|(_, part)| serde_json::to_value(part).unwrap());
    (told, kept.unwrap_or_default())
}

#[test]
fn settings_of_a_later_bot_and_what_isnt_said_stay_as_they_are() {
    let today = day(START);
    // A switch and a board that this one doesn't know.
    let stored = json!({"player-Ada": "pz=x@20000"});
    let (told, kept) = changed(&stored, &json!({"queen": true}));
    assert_eq!(
        (&told["premoves"], &told["board"]),
        (&json!(false), &json!("calm"))
    );
    assert_eq!(kept["player-Ada"], format!("pzq=x@{today}"));
    // Another board takes the place of that one.
    let (_, kept) = changed(&stored, &json!({"board": "strong"}));
    assert_eq!(kept["player-Ada"], format!("pz=s@{today}"));
    let (_, kept) = changed(&stored, &json!({"board": "calm", "premoves": true}));
    assert_eq!(kept["player-Ada"], format!("z@{today}"));
}

#[test]
fn settings_of_one_that_cant_be_read_harm_no_other() {
    let stored =
        json!({"player-Ada": "=w@20000", "player-Bo": 7, "player-Cleo": "nonsense", "": {}});
    let (told, kept) = changed(&stored, &json!({"queen": true}));
    assert_eq!(told["board"], "warm");
    let today = day(START);
    let mut now = stored.clone();
    now["player-Ada"] = json!(format!("q=w@{today}"));
    assert_eq!(kept, now);
}

#[test]
fn settings_written_in_a_later_way_arent_written_over() {
    // The page keeps its own then.
    for later in [
        json!({"v": 2, "queen": true}),
        json!([1]),
        json!("q=w@20000.5"),
    ] {
        for change in [
            json!({"queen": true}),
            json!({"queen": false, "board": "calm"}),
        ] {
            let (told, kept) = changed(&json!({"player-Ada": later}), &change);
            assert_eq!((told, kept), (json!(null), json!(null)), "{later}");
        }
    }
}

#[test]
fn a_day_that_makes_no_sense_stops_nobody() {
    for day in [i64::MIN, i64::MAX] {
        let stored = json!({"player-Ada": format!("q@{day}")});
        let (told, kept) = changed(&stored, &json!({"board": "warm"}));
        assert_eq!(told["queen"], true);
        assert!(kept["player-Ada"].as_str().unwrap().starts_with("q=w@"));
        let mut room = Room::new();
        let full: serde_json::Map<_, _> = (0..200)
            .map(|n| (format!("x{n}"), format!("q@{day}").into()))
            .collect();
        room.desk.people = People::read(vec![Some(Value::Object(full)); KEYS]);
        choose(&mut room, 0..1, &others());
    }
}

#[test]
fn whoever_is_taken_out_is_no_other_with_a_longer_number() {
    let ann = PlayerId::try_from("ann".to_owned()).unwrap();
    let cut = "{\"players\": [{\"id\": \"anna\", \"na";
    for others in [json!(["anna", {"joann": "bo"}]), json!(cut), json!("ann-a")] {
        assert_eq!(without(&others, &ann), None, "{others}");
    }
    let both = json!({"ann": "q@1", "anna": "q@1"});
    assert_eq!(without(&both, &ann), Some(json!({"anna": "q@1"})));
    let cut = json!(cut.replace("anna", "ann"));
    for hers in [json!([{"ann": 1}]), json!({"bo": ["ann"]}), cut] {
        assert_eq!(without(&hers, &ann), Some(json!(null)), "{hers}");
    }
}

#[test]
fn settings_take_what_they_know_and_leave_the_rest() {
    let nothing = json!({});
    for wrong in [
        json!({"clever": true}),
        json!({"board": "glass"}),
        json!({"premoves": "no"}),
        json!("warm"),
        json!({}),
        // As at first is the same as never set.
        json!({"premoves": true, "board": "calm"}),
    ] {
        assert_eq!(changed(&nothing, &wrong).1, json!(null), "{wrong}");
    }
    // One that isn't known doesn't stand in the way of one that is.
    let all = json!({"clever": true, "premoves": 1, "board": "warm"});
    let (_, kept) = changed(&nothing, &all);
    assert_eq!(kept["player-Ada"], format!("=w@{}", day(START)));
}

/// `n` people come and choose `board`, each at a table of their own.
fn choose(room: &mut Room, people: std::ops::Range<usize>, chosen: &Value) {
    for n in people {
        let (table, name) = (GameTableId::new(), format!("{n:0>33}"));
        room.sit_at(table, &[(1, &name)]);
        let m = json!({"settings": chosen}).to_string();
        room.happens(Event::Said { table, seat: 1, m });
        room.sit_at(table, &[]);
    }
}

/// What person `n` is told as they come.
fn told(room: &mut Room, n: usize) -> Value {
    room.settings.clear();
    room.sit_at(GameTableId::new(), &[(1, &format!("{n:0>33}"))]);
    room.settings.pop().unwrap().1
}

#[test]
fn settings_of_a_thousand_fit_and_then_the_longest_away_give_way() {
    let mut room = Room::new();
    choose(&mut room, 0..1001, &others());
    assert_eq!(told(&mut room, 999), others());
    assert_eq!(
        told(&mut room, 1000),
        json!(null),
        "it says that it has none"
    );
    for _ in 0..KEYS {
        let part = serde_json::to_string(&room.desk.people.next().unwrap().1).unwrap();
        assert!(part.len() <= MAX_STORAGE_VALUE_BYTES, "{}", part.len());
    }
    assert_eq!(room.desk.people.next(), None);
    // Half a year on, only person 5 was here meanwhile.
    let days = |n: u32| 24 * 60 * MINUTE * n;
    room.now += days(100);
    told(&mut room, 5);
    room.now += days(80);
    choose(&mut room, 2000..2999, &json!({"board": "strong"}));
    assert_eq!(told(&mut room, 2998)["board"], "strong");
    assert_eq!(
        (told(&mut room, 5), told(&mut room, 6)),
        (others(), json!(null))
    );
    choose(&mut room, 3000..3001, &others());
    assert_eq!(told(&mut room, 3000), json!(null));
}

#[test]
fn a_premove_explained_takes_nobodys_place() {
    let mut room = Room::new();
    choose(&mut room, 0..1000, &json!({"knows_premoves": true}));
    assert_eq!(told(&mut room, 999)["knows_premoves"], true);
    choose(&mut room, 1000..1001, &json!({"knows_premoves": true}));
    assert_eq!(told(&mut room, 1000), json!(null));
    choose(&mut room, 2000..3000, &others());
    assert_eq!(told(&mut room, 2999), others());
    assert_eq!(told(&mut room, 999), json!(null));
}

#[test]
fn who_never_answers_makes_nobody_else_be_asked() {
    let (mut room, _) = a_full_house();
    for _ in 0..3 {
        // Ada and Bo sit there without a word, for hours and over stops.
        room.starts_again(MINUTE);
        room.sit(&[ADA, BO]);
        assert_eq!(room.last(ADA), "over");
        room.wait(20 * MINUTE);
        room.happens(Event::Away);
        room.wait(SECOND);
        room.happens(Event::There);
        room.sit(&[ADA, BO]);
        assert_eq!(
            (room.last(ADA), room.last(BO)),
            (json!("over"), json!("over"))
        );
    }
    for going in room.desk.games.iter_mut().take(3) {
        *going = None;
    }
    let table = GameTableId::new();
    room.sit_at(table, &[(1, "Cleo"), (2, "Dan")]);
    assert_eq!(room.heard[&(table, 1)].last().unwrap()["game"]["ply"], 0);
    // Nor does a game that can't be read, if it still says whose it was.
    let mut room = Room::after("e4 e5");
    let mut live = serde_json::to_value(room.keep()).unwrap();
    live["games"][0]["game"] = json!("broken");
    let live = serde_json::from_value(live).unwrap();
    room.desk = Desk::read(
        live,
        &BTreeMap::new(),
        room.now,
        fastrand::Rng::with_seed(8),
    )
    .unwrap();
    room.happens(Event::There);
    room.sit(&[ADA, BO]);
    assert_eq!(room.last(ADA), "over");
    room.sit_at(table, &[(1, "Cleo"), (2, "Dan")]);
    assert_eq!(room.heard[&(table, 1)].last().unwrap()["game"]["ply"], 0);
}

#[test]
fn whoever_isnt_back_yet_is_told_at_once_and_claimed_against_later() {
    let mut room = Room::after("e4 e5");
    let [white, black] = room.sides();
    room.happens(Event::Away);
    room.wait(SECOND);
    room.happens(Event::There);
    room.sit(&[black]);
    let game = room.game(black);
    assert_eq!(
        (&game["awaited"], &game["gone"], &game["claim"]),
        (&json!(true), &json!(false), &json!(null))
    );
    room.wait(MINUTE + SECOND);
    let game = room.game(black);
    assert_eq!(
        (&game["awaited"], &game["gone"], &game["claim"]),
        (&json!(false), &json!(true), &json!(null))
    );
    room.wait(MINUTE);
    assert_eq!(room.game(black)["claim"], "win");
    room.sit(&[black, white]);
    let game = room.game(black);
    assert_eq!(
        (&game["awaited"], &game["gone"], &game["claim"]),
        (&json!(false), &json!(false), &json!(null))
    );
}

#[test]
fn what_each_took_is_told() {
    let room = Room::after("e4 d5 exd5 Qxd5 Nc3 Qxg2 Bxg2 e5 a3 e4 d4 exd3");
    assert_eq!(room.game(ADA)["took"], json!(["pq", "ppp"]));
}

#[test]
fn the_desk_looks_at_the_clock_only_while_a_game_goes_on() {
    let mut room = Room::new();
    assert_eq!(room.desk.next(room.now), None);
    room.sit(&[ADA, BO]);
    assert_eq!(room.desk.next(room.now), Some(room.now + BEAT));
    assert!(room.desk.plays());
}

/// After a restart of the server they may sit on each other's numbers.
#[test]
fn players_are_called_as_they_are_now() {
    let mut room = Room::two();
    let [white, black] = room.sides();
    let called = |who: (u8, &str), name: &str| Someone {
        seat: who.0,
        player: id(who.1),
        name: name.to_owned(),
    };
    room.happens(Event::Here {
        table: room.table,
        channel: room.channel,
        people: vec![called(white, "Guest 7"), called(black, "Guest 3")],
    });
    assert_eq!(room.game(white)["names"], json!(["Guest 7", "Guest 3"]));
    assert_eq!(room.game(black)["names"], json!(["Guest 7", "Guest 3"]));
}

/// By its seat a page finds the name YAPP told it. At another table that number is somebody else.
#[test]
fn a_page_is_told_where_the_players_sit_while_they_do() {
    let mut room = Room::two();
    let [white, black] = room.sides();
    let seats = [white.0, black.0];
    assert_eq!(room.game(white)["seats"], json!(seats));
    let someone = |who: (u8, &str)| Someone {
        seat: who.0,
        player: id(who.1),
        name: format!("Guest {}", who.0),
    };
    room.happens(Event::Here {
        table: room.table,
        channel: room.channel,
        people: vec![someone(white)],
    });
    assert_eq!(room.game(white)["seats"], json!([white.0, null]));
}

#[test]
fn what_a_guest_chose_lasts_as_long_as_they_sit_there() {
    let mut room = Room::new();
    let guest = PlayerId::guest(room.table, 200);
    assert!(PlayerId::try_from(guest.as_str().to_owned()).is_ok());
    let someone = Someone {
        seat: 200,
        player: guest,
        name: "Guest 200".to_owned(),
    };
    let (table, channel) = (room.table, room.channel);
    let here = |people| Event::Here {
        table,
        channel,
        people,
    };
    room.happens(here(vec![someone.clone()]));
    room.says((200, ""), json!({"settings": {"board": "strong"}}));
    room.says((200, ""), json!("hi"));
    assert_eq!(room.settings.last().unwrap().1["board"], "strong");
    assert!(!room.desk.has_settings(), "it would be kept");
    room.happens(Event::Away);
    room.happens(Event::There);
    room.happens(here(vec![someone.clone()]));
    assert_eq!(room.settings.last().unwrap().1["board"], "strong");
    room.happens(here(vec![]));
    room.happens(here(vec![someone]));
    assert_eq!(room.settings.last().unwrap().1, Value::Null);
}
