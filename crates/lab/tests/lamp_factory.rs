//! Lamp Factory (examples/lamp-factory): its program and its panel, each run as the helper does,
//! without a server, and that a server would take its page.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use yapp_domain::GamePlayerId;
use yapp_protocol::game_program::ProgramSays;
use yapp_protocol::panels::PanelRow;
use yapp_protocol::widgets::WidgetNode;

const TABLE: &str = "a5d2f0ad-3b1c-4b6e-9d1f-0d5ad2b1a001";

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lamp-factory")
}

/// A copy of the folder, where the two programs keep what they keep.
fn folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    for file in ["factory.py", "game.py", "panel.py"] {
        std::fs::copy(example().join(file), folder.path().join(file)).unwrap();
    }
    folder
}

/// The game's program, as the helper keeps it.
struct Game {
    program: Child,
    to: Option<ChildStdin>,
    from: Receiver<String>,
}

impl Game {
    fn starts(folder: &TempDir) -> Game {
        let mut program = Command::new("python3")
            .arg("game.py")
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(program.stdout.take().unwrap());
        let (says, from) = channel();
        std::thread::spawn(move || {
            for line in out.lines() {
                if says.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let to = program.stdin.take();
        Game { program, to, from }
    }

    fn hears(&mut self, word: Value) {
        writeln!(self.to.as_mut().unwrap(), "{word}").unwrap();
    }

    /// These sit at the table now.
    fn here(&mut self, people: &[(u8, Option<GamePlayerId>)]) {
        let people = people
            .iter()
            .map(|(seat, player)| json!({ "seat": seat, "player": player }));
        let people = Value::from_iter(people);
        self.hears(json!({ "here": { "table": TABLE, "game": "Lamp Factory", "people": people } }));
    }

    fn says(&mut self, seat: u8, m: Value) {
        self.hears(json!({ "say": { "table": TABLE, "from": seat, "m": m } }));
    }

    /// The next word it says, which is one the server takes.
    fn next(&self) -> ProgramSays<Value> {
        let line = self.from.recv_timeout(Duration::from_secs(10)).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    /// What it tells `seat`, once `so` is true of it.
    fn tells(&self, seat: u8, so: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            let word = serde_json::to_value(self.next()).unwrap();
            if word["say"]["to"] == json!({ "seat": seat }) && so(&word["say"]["m"]) {
                return word["say"]["m"].clone();
            }
        }
        panic!("never so");
    }

    /// Its input closes, as when all is to stop.
    fn stops(mut self) {
        self.to = None;
        assert!(self.program.wait().unwrap().success());
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

/// The rows of the panel's page, and its text under them.
fn panel(folder: &TempDir) -> (Vec<PanelRow>, Vec<WidgetNode>) {
    let mut program = Command::new("python3")
        .arg("panel.py")
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let asked = json!({ "why": "time", "channel": "c", "maker": "m" });
    writeln!(program.stdin.take().unwrap(), "{asked}").unwrap();
    let done = program.wait_with_output().unwrap();
    let answer: Value = serde_json::from_slice(&done.stdout).unwrap();
    let page = yapp_app_content::page::read(&answer["page"]).unwrap();
    assert!(page.mended.is_empty(), "{:?}", page.mended);
    let rows = page.content.iter().find_map(|block| match block {
        WidgetNode::Rows { rows } => Some(rows.clone()),
        _ => None,
    });
    (rows.unwrap_or_default(), page.content)
}

/// Keeps `lit` lamps for a player in `folder`, as if they had played before.
fn played(folder: &TempDir, players: &[(GamePlayerId, u64)]) {
    let players = players.iter().map(|(player, lit)| {
        let of = json!({ "lit": lit, "lamps": lit, "hands": 1, "machines": 0 });
        (player.to_string(), of)
    });
    let kept = json!({ "players": serde_json::Map::from_iter(players) });
    std::fs::write(folder.path().join("factory.json"), kept.to_string()).unwrap();
}

#[test]
fn what_somebody_lit_is_there_when_they_come_back() {
    let (folder, ada) = (folder(), GamePlayerId::random());
    let mut game = Game::starts(&folder);
    game.here(&[(3, Some(ada))]);
    game.hears(json!({ "tables": [TABLE] }));
    assert_eq!(game.tells(3, |_| true)["lit"], 0);
    game.says(3, json!({ "press": 7 }));
    let now = game.tells(3, |m| m["lit"] == 7);
    assert_eq!((&now["heard"], &now["lamps"]), (&json!(7), &json!(7)));
    game.stops();

    // Another start, another computer, another seat: the same number.
    let mut game = Game::starts(&folder);
    game.here(&[(1, Some(ada))]);
    assert_eq!(game.tells(1, |_| true)["lit"], 7);
}

#[test]
fn a_guest_plays_and_is_kept_nowhere() {
    let folder = folder();
    let mut game = Game::starts(&folder);
    game.here(&[(2, None)]);
    game.says(2, json!({ "press": 5 }));
    game.tells(2, |m| m["lit"] == 5);
    assert!(panel(&folder).0.is_empty());
    // They got up, and whoever sits there next begins with nothing.
    game.hears(json!({ "gone": { "table": TABLE } }));
    game.here(&[(2, None)]);
    assert_eq!(game.tells(2, |_| true)["lit"], 0);
}

/// The page says "one more", and never how many it has.
#[test]
fn a_page_that_cheats_gets_no_further_than_quick_hands() {
    let (folder, ada) = (folder(), GamePlayerId::random());
    let mut game = Game::starts(&folder);
    game.here(&[(1, Some(ada))]);
    game.tells(1, |_| true);
    for odd in [
        json!({ "press": 1_000_000 }),
        json!({ "press": -5 }),
        json!({ "press": true }),
        json!({ "press": 1.5 }),
        json!({ "lit": 1_000_000 }),
        json!({ "buy": "the moon" }),
        json!({ "buy": ["hands"] }),
        json!({ "buy": "hands" }),
        json!("press"),
        json!([1]),
        Value::Null,
    ] {
        game.says(1, odd);
    }
    // Nobody at a seat or a table it doesn't know.
    game.says(9, json!({ "press": 1 }));
    game.hears(json!({ "say": { "table": "other", "from": 1, "m": { "press": 1 } } }));
    game.says(1, json!({ "press": 1 }));
    let now = game.tells(1, |m| m["heard"] != 0);
    let lit = now["lit"].as_u64().unwrap();
    assert!((1..=40).contains(&lit), "{now}");
    assert_eq!((&now["hands"], &now["machines"]), (&json!(1), &json!(0)));
}

#[test]
fn a_machine_lights_lamps_while_they_sit_there() {
    let (folder, ada) = (folder(), GamePlayerId::random());
    played(&folder, &[(ada, 100)]);
    let mut game = Game::starts(&folder);
    game.here(&[(1, Some(ada))]);
    let costs = game.tells(1, |_| true)["machine_costs"].as_u64().unwrap();
    game.says(1, json!({ "buy": "machines" }));
    let bought = game.tells(1, |m| m["machines"] == 1);
    // What's spent still counts for the list.
    assert!(bought["lit"].as_u64().unwrap() >= 100);
    assert!(bought["lamps"].as_u64().unwrap() < 100 - costs + 5);
    game.tells(1, |m| m["lit"].as_u64() > Some(101));
}

#[test]
fn forgotten_is_gone_from_what_it_keeps_and_from_the_panel() {
    let (folder, ada, bo) = (folder(), GamePlayerId::random(), GamePlayerId::random());
    played(&folder, &[(ada, 100), (bo, 50)]);
    let mut game = Game::starts(&folder);
    assert_eq!(panel(&folder).0.len(), 2);
    game.hears(json!({ "forget": { "player": ada } }));
    assert_eq!(game.next(), ProgramSays::Forgot { player: ada });
    // Saved before it says so.
    let kept = std::fs::read_to_string(folder.path().join("factory.json")).unwrap();
    assert!(!kept.contains(&ada.to_string()), "{kept}");
    assert!(kept.contains(&bo.to_string()), "{kept}");
    assert_eq!(panel(&folder).0.len(), 1);
}

#[test]
fn the_panel_has_the_ten_best_by_their_numbers() {
    let folder = folder();
    let (none, page) = panel(&folder);
    assert!(none.is_empty() && !page.is_empty(), "nobody yet, in words");
    let players: Vec<_> = (1..=12)
        .map(|n| (GamePlayerId::random(), n * 1000))
        .collect();
    played(&folder, &players);
    let (rows, _) = panel(&folder);
    let best = players.iter().rev().take(10);
    let best: Vec<_> = best.map(|(player, _)| Some(player.as_uuid())).collect();
    let shown: Vec<_> = rows.iter().map(|r| r.person.map(|p| p.as_uuid())).collect();
    assert_eq!(shown, best);
    assert_eq!(rows[0].value.as_deref(), Some("12,000 lamps"));
}

#[test]
fn a_file_it_cant_read_is_kept_beside_the_new_one() {
    let folder = folder();
    let file = folder.path().join("factory.json");
    std::fs::write(&file, "{ half a fi").unwrap();
    let mut game = Game::starts(&folder);
    game.here(&[(1, Some(GamePlayerId::random()))]);
    game.says(1, json!({ "press": 1 }));
    game.tells(1, |m| m["lit"] == 1);
    let aside = std::fs::read_to_string(folder.path().join("factory.json.broken")).unwrap();
    assert_eq!(aside, "{ half a fi");
}

/// The game window has no internet: a page that wants something from it would be broken.
#[test]
fn its_page_needs_nothing_from_elsewhere() {
    for file in std::fs::read_dir(example().join("page")).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        for no in ["http:", "https:", "//cdn", "@import", "fetch("] {
            assert!(!text.contains(no), "{no} in {}", path.display());
        }
    }
}
