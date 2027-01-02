//! The desk with its storage, in made-up time and with the real one's limits.

use serde_json::json;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_domain::{ChannelId, GameTableId};

use super::super::desk::{Event, PlayerId, Someone, Word};
use super::super::engine::Engines;
use super::super::live::{BROKEN, LIVE, older_key};
#[cfg(unix)]
use super::super::run::PAUSE;
use super::super::run::play;
use super::super::settings::settings_key;
use super::{Duration, SECOND};
use crate::kit::fake::Fake;

struct Runs {
    keeps: Fake,
    events: mpsc::Sender<Event>,
    words: mpsc::Receiver<Word>,
    forgotten: mpsc::UnboundedReceiver<PlayerId>,
    task: JoinHandle<()>,
    channel: ChannelId,
}

impl Runs {
    async fn new(keeps: Fake, channel: ChannelId) -> Runs {
        Runs::with(Engines::new(None), keeps, channel).await
    }

    async fn with(engines: Engines, keeps: Fake, channel: ChannelId) -> Runs {
        let (events, happens) = mpsc::channel(64);
        let (says, words) = mpsc::channel(1024);
        let (lets_go, forgotten) = mpsc::unbounded_channel();
        let on = keeps.clone();
        let task = tokio::spawn(async move { play(&on, happens, says, lets_go, engines).await });
        events.send(Event::There).await.unwrap();
        Runs {
            keeps,
            events,
            words,
            forgotten,
            task,
            channel,
        }
    }

    async fn sit(&self, table: GameTableId, names: [&str; 2]) {
        let people = [(1, names[0]), (2, names[1])].map(|(seat, name)| Someone {
            seat,
            player: PlayerId::try_from(name.to_owned()).unwrap(),
            name: name.to_owned(),
        });
        let channel = self.channel;
        let people = people.to_vec();
        let here = Event::Here {
            table,
            channel,
            people,
        };
        self.events.send(here).await.unwrap();
    }

    /// Whoever's turn it is at `table` plays `typed`; both seats ask, and one may.
    async fn move_at(&self, table: GameTableId, typed: &str, ply: usize) {
        for seat in [1, 2] {
            let m = json!({"move": {"typed": typed, "ply": ply}}).to_string();
            self.events
                .send(Event::Said { table, seat, m })
                .await
                .unwrap();
        }
    }

    /// What was said within `long`.
    async fn hears(&mut self, long: Duration) -> Vec<String> {
        let until = tokio::time::Instant::now() + long;
        let mut heard = Vec::new();
        while let Ok(word) = tokio::time::timeout_at(until, self.words.recv()).await {
            let Some(word) = word else { break };
            heard.push(word.m);
        }
        heard
    }

    /// As when the process is killed.
    async fn dies(self) -> Fake {
        self.task.abort();
        let _ = self.task.await;
        self.keeps
    }
}

fn some(heard: &[String], what: &str) -> bool {
    heard.iter().any(|m| m.contains(what))
}

#[tokio::test(start_paused = true)]
async fn after_a_crash_the_game_goes_on_and_two_seconds_are_lost_at_most() {
    let (table, channel) = (GameTableId::new(), ChannelId::new());
    let mut runs = Runs::new(Fake::new(), channel).await;
    runs.sit(table, ["ada", "bo"]).await;
    runs.move_at(table, "e4", 0).await;
    runs.move_at(table, "e5", 1).await;
    runs.hears(100 * SECOND + Duration::from_millis(300)).await;
    let keeps = runs.dies().await;
    tokio::time::sleep(300 * SECOND).await;

    let mut runs = Runs::new(keeps, channel).await;
    runs.sit(GameTableId::new(), ["ada", "bo"]).await;
    let heard = runs.hears(SECOND).await;
    let game = heard
        .iter()
        .find(|m| m.contains("\"game\""))
        .expect("the game");
    let game: serde_json::Value = serde_json::from_str(game).unwrap();
    assert_eq!(game["game"]["moves"], json!(["e4", "e5"]));
    let left = game["game"]["left"][0].as_u64().unwrap();
    assert!((499_000..=502_100).contains(&left), "{left}");
}

#[tokio::test(start_paused = true)]
async fn an_end_is_told_right_after_its_kept() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    let table = GameTableId::new();
    runs.sit(table, ["ada", "bo"]).await;
    runs.hears(SECOND).await;
    for (ply, typed) in ["f3", "e5", "g4", "Qh4"].into_iter().enumerate() {
        runs.move_at(table, typed, ply).await;
    }
    runs.keeps.state().slow = Duration::from_millis(500);
    let heard = runs.hears(Duration::from_millis(400)).await;
    assert!(some(&heard, r#""over":true"#) && !some(&heard, r#""why":"mate""#));
    // One write may be on its way already.
    let heard = runs.hears(Duration::from_millis(1100)).await;
    assert!(some(&heard, r#""why":"mate""#), "{heard:?}");
}

#[tokio::test(start_paused = true)]
async fn twenty_games_for_an_hour_stay_within_the_servers_limit() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    let tables: Vec<GameTableId> = (0..20).map(|_| GameTableId::new()).collect();
    for (n, table) in tables.iter().enumerate() {
        let names = [format!("w{n}"), format!("b{n}")];
        runs.sit(*table, [&names[0], &names[1]]).await;
    }
    // Quiet moves with a pawn now and then; each game makes eight half moves a minute.
    let mut ply = 0;
    for pawn in ["a", "b", "c", "d", "e", "h"] {
        let round = [
            "Nf3",
            "Nf6",
            "Ng1",
            "Ng8",
            &format!("{pawn}3"),
            &format!("{pawn}6"),
        ];
        for typed in round.map(str::to_owned) {
            for table in &tables {
                runs.move_at(*table, &typed, ply).await;
            }
            ply += 1;
            runs.hears(Duration::from_millis(7500)).await;
        }
    }
    // They stop, and all twenty end by time in the same moments.
    runs.hears(700 * SECOND).await;
    let state = runs.keeps.state();
    assert_eq!(state.not_stored, 0);
    let live = &state.kept[LIVE];
    assert_eq!(live["games"].as_array().unwrap().len(), 20);
    assert!(live["games"][0]["game"]["end"].is_array(), "{live}");
}

#[tokio::test(start_paused = true)]
async fn older_moves_are_kept_before_live_leaves_them_out() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    runs.keeps.state().broken = Some("chess:older");
    let table = GameTableId::new();
    runs.sit(table, ["ada", "bo"]).await;
    let mut ply = 0;
    for pawn in ["a", "b", "c", "d", "e", "h", "g"] {
        for typed in [
            "Nf3",
            "Nf6",
            "Ng1",
            "Ng8",
            &format!("{pawn}3"),
            &format!("{pawn}6"),
        ] {
            runs.move_at(table, typed, ply).await;
            runs.hears(Duration::from_millis(200)).await;
            ply += 1;
        }
    }
    runs.hears(10 * SECOND).await;
    let whole = |keeps: &Fake| {
        let state = keeps.state();
        state.kept[LIVE]["games"][0]["older"].as_u64()
    };
    assert_eq!(whole(&runs.keeps), Some(0));
    runs.keeps.state().broken = None;
    runs.hears(70 * SECOND).await;
    assert_eq!(whole(&runs.keeps), Some(40));
    assert!(runs.keeps.state().kept.contains_key(&older_key(0)));
    let keeps = runs.dies().await;
    // Broken, they harm their own game only.
    keeps.state().kept.insert(older_key(0), json!(5));
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    runs.sit(GameTableId::new(), ["ada", "cleo"]).await;
    // Ada's game is gone, so nobody is put into another.
    assert!(some(&runs.hears(SECOND).await, "over"));
}

#[tokio::test(start_paused = true)]
async fn what_makes_no_sense_stops_nobody_from_playing() {
    for broken in [
        json!("nonsense"),
        json!({"v": 1, "games": 5}),
        json!({"v": 1}),
    ] {
        let keeps = Fake::new();
        keeps.state().kept.insert(LIVE.to_owned(), broken.clone());
        let mut runs = Runs::new(keeps, ChannelId::new()).await;
        let table = GameTableId::new();
        runs.sit(table, ["ada", "bo"]).await;
        // Their game may be among the lost: they're asked first.
        assert!(some(&runs.hears(SECOND).await, "over"), "{broken}");
        for seat in [1, 2] {
            let m = json!("again").to_string();
            let again = Event::Said { table, seat, m };
            runs.events.send(again).await.unwrap();
        }
        assert!(some(&runs.hears(SECOND).await, "\"game\""), "{broken}");
        // What was there can still be looked at.
        assert_eq!(runs.keeps.state().kept[BROKEN], broken);
        // Broken once more, the first copy stays, and there's a second.
        let keeps = runs.dies().await;
        keeps.state().kept.insert(LIVE.to_owned(), json!(7));
        let runs = Runs::new(keeps, ChannelId::new()).await;
        tokio::time::sleep(SECOND).await;
        let kept = runs.keeps.state().kept.clone();
        assert_eq!(kept[BROKEN], broken);
        assert_eq!(kept[&format!("{BROKEN}:2")], json!(7));
    }
    // If it can't be put aside, that stops nobody either.
    let keeps = Fake::new();
    keeps.state().kept.insert(LIVE.to_owned(), json!(5));
    keeps.state().broken = Some(BROKEN);
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    runs.sit(GameTableId::new(), ["ada", "bo"]).await;
    assert!(some(&runs.hears(60 * SECOND).await, "over"));
}

#[tokio::test(start_paused = true)]
async fn settings_are_kept_and_not_written_all_the_time() {
    let (table, channel) = (GameTableId::new(), ChannelId::new());
    let mut runs = Runs::new(Fake::new(), channel).await;
    runs.sit(table, ["ada", "bo"]).await;
    let key = settings_key(0);
    let mut writes = 0;
    let mut before = None;
    for n in 0..300 {
        let board = ["warm", "strong"][n % 2];
        let m = json!({"settings": {"board": board}}).to_string();
        let said = Event::Said { table, seat: 1, m };
        runs.events.send(said).await.unwrap();
        runs.hears(Duration::from_millis(210)).await;
        let now = runs.keeps.state().kept.get(&key).cloned();
        writes += usize::from(now != before);
        before = now;
    }
    // In a minute and a little.
    assert!((1..=3).contains(&writes), "{writes}");
    runs.hears(31 * SECOND).await;
    let mut runs = Runs::new(runs.dies().await, channel).await;
    runs.sit(GameTableId::new(), ["ada", "bo"]).await;
    let heard = runs.hears(SECOND).await;
    assert!(some(&heard, r#""board":"strong""#) && some(&heard, r#""settings":null"#));
}

/// Nothing that's kept names Ada any more, and Bo is still there.
fn without_ada(keeps: &Fake) -> bool {
    let kept = serde_json::to_string(&keeps.state().kept).unwrap();
    !kept.contains(r#""ada"#) && kept.contains("bo")
}

#[tokio::test(start_paused = true)]
async fn whoever_wants_to_be_forgotten_is_gone_at_once_and_everywhere() {
    let keeps = Fake::new();
    for (key, value) in [
        (settings_key(0), json!({"ada": "q@20000", "bo": "=w@20809"})),
        (settings_key(1), json!(["ada", {"no": "settings"}])),
        (settings_key(2), json!(["bo"])),
        (
            BROKEN.to_owned(),
            json!("{\"players\": [{\"id\": \"ada\", \"na"),
        ),
        (
            format!("{BROKEN}:2"),
            json!({"games": [{"players": ["ada", "bo"]}]}),
        ),
    ] {
        keeps.state().kept.insert(key, value);
    }
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    let table = GameTableId::new();
    runs.sit(table, ["ada", "bo"]).await;
    let m = json!({"settings": {"goals": false}}).to_string();
    runs.events
        .send(Event::Said { table, seat: 1, m })
        .await
        .unwrap();
    runs.hears(SECOND).await;
    let player = PlayerId::try_from("ada".to_owned()).unwrap();
    let left = Event::Left {
        channel: runs.channel,
        player: player.clone(),
        own_choice: true,
    };
    runs.events.send(left).await.unwrap();
    let nobody = Event::Here {
        table,
        channel: runs.channel,
        people: Vec::new(),
    };
    runs.events.send(nobody).await.unwrap();
    // Storage fails at first.
    runs.keeps.state().full = true;
    runs.events.send(Event::Forgotten { player }).await.unwrap();
    runs.hears(SECOND).await;
    runs.keeps.state().full = false;
    runs.hears(5 * SECOND).await;
    let settings = runs.keeps.state().kept[&settings_key(0)].clone();
    assert_eq!(settings, json!({"bo": "=w@20809"}));
    assert_eq!(
        runs.keeps.state().kept[&settings_key(2)],
        json!(["bo"]),
        "not hers"
    );
    runs.keeps.state().kept.remove(LIVE);
    assert!(without_ada(&runs.keeps), "{:?}", runs.keeps.state().kept);
}

#[tokio::test(start_paused = true)]
async fn a_forgetting_that_wasnt_done_is_done_after_the_next_start() {
    let keeps = Fake::new();
    let first = json!({"ada": "q@20809", "bo": "=w@20809"});
    keeps.state().kept.insert(settings_key(0), first.clone());
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    runs.hears(SECOND).await;
    let player = PlayerId::try_from("ada".to_owned()).unwrap();
    // It gets as far as writing down whom, and no further.
    runs.keeps.state().broken = Some("chess:settings");
    runs.events.send(Event::Forgotten { player }).await.unwrap();
    let Runs {
        keeps,
        events,
        words,
        task,
        ..
    } = runs;
    drop(events);
    task.await.unwrap();
    drop(words);
    assert_eq!(keeps.state().kept[&settings_key(0)], first);
    keeps.state().broken = None;
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    runs.hears(5 * SECOND).await;
    assert_eq!(
        runs.keeps.state().kept[&settings_key(0)],
        json!({"bo": "=w@20809"})
    );
    assert!(without_ada(&runs.keeps), "{:?}", runs.keeps.state().kept);
}

#[tokio::test(start_paused = true)]
async fn what_isnt_written_yet_is_as_the_bot_ends() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    let table = GameTableId::new();
    runs.sit(table, ["ada", "bo"]).await;
    for board in ["warm", "strong"] {
        let m = json!({"settings": {"board": board}}).to_string();
        runs.events
            .send(Event::Said { table, seat: 1, m })
            .await
            .unwrap();
        runs.hears(SECOND).await;
    }
    runs.move_at(table, "e4", 0).await;
    let Runs {
        keeps,
        events,
        words,
        task,
        ..
    } = runs;
    drop(events);
    task.await.unwrap();
    drop(words);
    let kept = keeps.state().kept.clone();
    assert!(
        kept[&settings_key(0)]["ada"]
            .as_str()
            .unwrap()
            .contains("=s")
    );
    assert!(
        kept[LIVE]["games"][0]["game"]["moves"] != "",
        "{}",
        kept[LIVE]
    );
}

/// Another bot may be at the tables by then, and its games are the ones to keep.
#[tokio::test(start_paused = true)]
async fn away_from_its_tables_it_writes_nothing_anew() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    runs.sit(GameTableId::new(), ["ada", "bo"]).await;
    runs.hears(10 * SECOND).await;
    runs.events.send(Event::Away).await.unwrap();
    runs.hears(SECOND).await;
    let others = json!({"v": 1, "at": 0, "games": []});
    let live = LIVE.to_owned();
    runs.keeps.state().kept.insert(live, others.clone());
    runs.hears(60 * SECOND).await;
    assert_eq!(runs.keeps.state().kept[LIVE], others);
}

#[tokio::test(start_paused = true)]
async fn it_waits_for_its_storage_and_writes_over_nothing_it_couldnt_read() {
    let keeps = Fake::new();
    // Its shape is its own.
    let newer = json!({"v": 2, "games": {"clever": true}});
    keeps.state().kept.insert(LIVE.to_owned(), newer.clone());
    let runs = Runs::new(keeps, ChannelId::new()).await;
    tokio::time::sleep(60 * SECOND).await;
    assert!(
        runs.task.is_finished(),
        "a later program's games aren't ours"
    );
    assert_eq!(runs.keeps.state().kept[LIVE], newer);

    let keeps = Fake::new();
    keeps.state().down = true;
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    runs.sit(GameTableId::new(), ["ada", "bo"]).await;
    assert_eq!(runs.hears(60 * SECOND).await, [""; 0]);
    runs.keeps.state().down = false;
    assert!(some(&runs.hears(60 * SECOND).await, "\"game\""));
}

/// Yes and no again and again, beside a game: the writes are enough for all of it.
#[tokio::test(start_paused = true)]
async fn whoever_is_forgotten_again_and_again_takes_the_writes_from_nobody() {
    let keeps = Fake::new();
    let theirs = (0..100).map(|n| (format!("ada{n}"), json!("q@20809")));
    let theirs = theirs.collect::<serde_json::Map<_, _>>().into();
    keeps.state().kept.insert(settings_key(0), theirs);
    let mut runs = Runs::new(keeps, ChannelId::new()).await;
    let others = GameTableId::new();
    runs.sit(others, ["bo", "cy"]).await;
    runs.move_at(others, "e4", 0).await;
    runs.move_at(others, "e5", 1).await;
    let table = GameTableId::new();
    for n in 0..100 {
        let name = format!("ada{n}");
        runs.sit(table, [&name, "dee"]).await;
        let m = json!({"settings": {"goals": false}}).to_string();
        let said = Event::Said { table, seat: 1, m };
        runs.events.send(said).await.unwrap();
        runs.hears(SECOND).await;
        let player = PlayerId::try_from(name).unwrap();
        runs.events.send(Event::Forgotten { player }).await.unwrap();
        runs.hears(2 * SECOND).await;
    }
    runs.hears(15 * SECOND).await;
    assert_eq!(runs.keeps.state().not_stored, 0);
    let mut let_go = 0;
    while runs.forgotten.try_recv().is_ok() {
        let_go += 1;
    }
    assert_eq!(let_go, 100);
    let kept = serde_json::to_string(&runs.keeps.state().kept).unwrap();
    // A name is "Guest 1" at the real tables.
    // With the quote: a channel's id may have these letters in it.
    assert!(
        !kept.replace(r#""name":"ada"#, "").contains(r#""ada"#),
        "{kept}"
    );
}

/// They're let go when nothing names them any more, a game that just ended neither.
#[tokio::test(start_paused = true)]
async fn whoever_is_forgotten_is_let_go_once_nothing_names_them() {
    let mut runs = Runs::new(Fake::new(), ChannelId::new()).await;
    let table = GameTableId::new();
    runs.sit(table, ["ada", "bo"]).await;
    let chosen = json!({"settings": {"goals": false}}).to_string();
    let chosen = Event::Said {
        table,
        seat: 1,
        m: chosen,
    };
    runs.events.send(chosen).await.unwrap();
    runs.move_at(table, "e4", 0).await;
    runs.hears(40 * SECOND).await;
    let names = |keeps: &Fake| {
        let kept = &keeps.state().kept;
        kept.values()
            .any(|v| v.to_string().contains(r#""id":"ada""#))
            || kept.values().any(|v| v.get("ada").is_some())
    };
    assert!(names(&runs.keeps));

    runs.keeps.state().broken = Some("chess:live");
    let player = PlayerId::try_from("ada".to_owned()).unwrap();
    let left = Event::Left {
        channel: runs.channel,
        player: player.clone(),
        own_choice: true,
    };
    runs.events.send(left).await.unwrap();
    let forgotten = Event::Forgotten {
        player: player.clone(),
    };
    runs.events.send(forgotten).await.unwrap();
    runs.hears(20 * SECOND).await;
    assert!(
        runs.forgotten.try_recv().is_err(),
        "the game still has them"
    );
    runs.keeps.state().broken = None;
    runs.hears(20 * SECOND).await;
    assert_eq!(runs.forgotten.try_recv(), Ok(player));
    assert!(!names(&runs.keeps), "{:?}", runs.keeps.state().kept);
}

/// With real programs, so in real time.
#[cfg(unix)]
#[tokio::test]
async fn a_computer_plays_its_side_of_a_game() {
    let (table, channel) = (GameTableId::new(), ChannelId::new());
    let mut runs = Runs::with(super::engine::engines("well"), Fake::new(), channel).await;
    runs.sit(table, ["ada", "bo"]).await;
    let m = json!("give_up").to_string();
    runs.events
        .send(Event::Said { table, seat: 1, m })
        .await
        .unwrap();
    let m = json!({"computer": "quill"}).to_string();
    let asks = Event::Said { table, seat: 1, m };
    // Once how the first one ended is told.
    let mut heard = runs.hears(3 * SECOND).await;
    runs.events.send(asks).await.unwrap();
    let began = std::time::Instant::now();
    // The one this engine knows by heart, by whoever's turn it is.
    for (ply, typed) in ["e2e4", "e7e5", "g1f3", "b8c6"].into_iter().enumerate() {
        let m = json!({"move": {"typed": typed, "ply": ply}}).to_string();
        runs.events
            .send(Event::Said { table, seat: 1, m })
            .await
            .unwrap();
        let played = format!("\"ply\":{},", ply + 1);
        while !heard
            .iter()
            .any(|m| m.contains("quill") && m.contains(&played))
        {
            let word = tokio::time::timeout(20 * SECOND, runs.words.recv()).await;
            heard.push(word.unwrap().unwrap().m);
        }
    }
    // Two of them are its own, and nobody could follow one that comes at once.
    assert!(began.elapsed() >= 2 * PAUSE, "{:?}", began.elapsed());
}
