//! The text for people's own AIs about a bot that answers, and the example in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use yapp_app_content::bot_guide;
use yapp_app_content::program::TIME;

const MIRA: &str = "0193f000-0000-7000-8000-000000000001";

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bots/plants")
}

/// The example in a folder of a folder of its own, as someone would have it.
struct Plants(tempfile::TempDir);

impl Plants {
    fn new() -> Plants {
        let around = tempfile::tempdir().unwrap();
        let folder = around.path().join("plants");
        std::fs::create_dir(&folder).unwrap();
        std::fs::copy(example().join("bot.py"), folder.join("bot.py")).unwrap();
        Plants(around)
    }

    fn folder(&self) -> PathBuf {
        self.0.path().join("plants")
    }

    /// What it answers to `text` in `channel`: `say` or `post`, and the words.
    fn asked(&self, text: &str, channel: &str, check: bool) -> (String, String) {
        let mut asked = json!({ "why": "write", "channel": channel, "maker": MIRA, "text": text,
            "by": { "id": MIRA, "name": "Mira" }, "written_at": "2026-12-25T18:02:11Z" });
        if check {
            asked["check"] = true.into();
        }
        let mut program = Command::new(python())
            .arg("bot.py")
            .current_dir(self.folder())
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = program.stdin.take().unwrap();
        writeln!(input, "{asked}").unwrap();
        drop(input);
        let done = program.wait_with_output().unwrap();
        assert!(done.status.success(), "{text}");
        let answer: Value = serde_json::from_slice(&done.stdout).unwrap();
        let parts = answer.as_object().unwrap();
        assert_eq!(parts.len(), 1, "{answer}");
        let (part, words) = parts.iter().next().unwrap();
        (part.clone(), words.as_str().unwrap().to_owned())
    }

    fn says(&self, text: &str) -> String {
        self.asked(text, "a", false).1
    }

    /// The files there are, in its folder and around it.
    fn files(&self) -> Vec<String> {
        let names = |folder: &Path| {
            let all = std::fs::read_dir(folder).unwrap();
            all.map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect::<Vec<_>>()
        };
        let mut files = [names(self.0.path()), names(&self.folder())].concat();
        files.sort();
        files
    }
}

fn python() -> &'static str {
    let is_three = |name: &&str| {
        let asked = Command::new(name).arg("--version").output();
        asked.is_ok_and(|said| said.stdout.starts_with(b"Python 3"))
    };
    let names = ["python3", "python"];
    names.into_iter().find(is_three).expect("Python 3")
}

#[test]
fn the_plants_are_remembered_and_watered() {
    let plants = Plants::new();
    assert!(plants.says("Who needs water?").contains("don't know any"));
    assert!(plants.says("add Basil every 3 days").contains("the basil"));
    assert_eq!(plants.says("who needs water?"), "Nobody is thirsty today.");
    // Four days ago.
    let notes = plants.folder().join("notes.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    kept["a"]["basil"]["watered"] = "2020-01-01T10:00:00".into();
    std::fs::write(&notes, kept.to_string()).unwrap();
    assert_eq!(plants.says("who needs water"), "These need water: basil.");
    assert_eq!(
        plants.asked("who needs water?", "b", false).1,
        plants.asked("who needs water?", "c", false).1,
        "another channel hears nothing of it"
    );
    let watered = plants.asked("watered the basil!", "a", false);
    let thanks = "Mira watered the basil. Thank you!".to_owned();
    assert_eq!(watered, ("post".to_owned(), thanks));
    assert_eq!(plants.says("who needs water?"), "Nobody is thirsty today.");
}

#[test]
fn a_check_writes_nothing_down() {
    let plants = Plants::new();
    plants.asked("add basil every 3 days", "a", true);
    assert_eq!(plants.files(), ["bot.py", "plants"]);
}

/// Whatever people write, it's only words: nothing is run, and no file is made but its notes.
#[test]
fn what_people_write_does_nothing_to_the_computer() {
    let plants = Plants::new();
    let harm = [
        "../trap",
        "/tmp/../trap",
        "$(echo x > trap)",
        "`echo x > trap`",
        "\"; echo x > trap; \"",
        "'; echo x > trap; '",
        "& echo x > trap",
        "open('trap', 'w')",
        "a\nb\r\n\"c\" 'd' \\",
        "水をやる مرحبا 🌱",
        "",
    ];
    let long = "a ".repeat(2_000);
    for harm in harm.into_iter().chain([long.as_str()]) {
        for text in [
            harm.to_owned(),
            format!("add {harm} every 3 days"),
            format!("watered {harm}"),
        ] {
            assert!(!plants.asked(&text, "a", false).1.is_empty());
        }
    }
    assert_eq!(plants.files(), ["bot.py", "notes.json", "plants"]);
}

#[test]
fn nobody_can_fill_the_disk() {
    let plants = Plants::new();
    for n in 0..50 {
        plants.says(&format!("add plant {n} every 3 days"));
    }
    assert!(
        plants
            .says("add one more every 3 days")
            .contains("50 plants")
    );
}

#[test]
fn the_text_is_whole_and_plain() {
    let text = bot_guide::text();
    for mark in ["{line", "{chars", "{seconds", "{example"] {
        assert!(!text.contains(mark), "{mark}");
    }
    let program = std::fs::read_to_string(example().join("bot.py")).unwrap();
    assert!(text.contains(program.replace('\r', "").trim_end()));
    let toml = std::fs::read_to_string(example().join("bot.toml")).unwrap();
    assert!(text.contains(&format!("```toml\n{}\n```", toml.trim_end())));
    let shown = text.split("```json\n").skip(1);
    for line in shown.flat_map(|b| b.split("\n```").next().unwrap().lines()) {
        serde_json::from_str::<Value>(line).unwrap_or_else(|e| panic!("{line}: {e}"));
    }
    // What the helper holds a bot to, and not the longer time a panel has for a press.
    assert!(text.contains(&format!("It has {} seconds.", TIME.as_secs())));
    let words = text.split_whitespace().count();
    assert!(words < 2_000, "{words} words");
    assert!(text.is_ascii(), "it goes through any clipboard");
    assert!(text.lines().all(|line| line.trim_end() == line));
}
