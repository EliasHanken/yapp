//! The third text for people's own AIs, beside the [guide](crate::guide) to panels and the [one to
//! bots](crate::bot_guide): how to write a web game for friends. The words are in `game_guide.md`,
//! and the limits are the ones that hold.

use yapp_domain::MAX_GAME_LABEL_CHARS;
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::link::talk::{BYTES_A_SECOND, LONGEST_NOW, LONGEST_SAY, MESSAGES_A_SECOND};
use yapp_web_game::page::RULES;

/// The game in it: `examples/last-match`.
const EXAMPLE: &str = include_str!("../../../examples/last-match/index.html");
const NOTE: &str = include_str!("../../../examples/last-match/yapp-game.toml");

/// The kinds of files it names. There are more, for what engines make.
const KINDS: [&str; 20] = [
    "html", "js", "mjs", "css", "json", "txt", "csv", "wasm", "png", "jpg", "gif", "webp", "svg",
    "ogg", "mp3", "wav", "mp4", "woff2", "ttf", "glb",
];

/// The whole text. The app adds what the game is called and how it's tried.
pub fn text() -> String {
    let kinds: Vec<String> = KINDS.iter().map(|end| format!("`.{end}`")).collect();
    let parts = [
        ("players", MOST_AT_A_TABLE.to_string()),
        ("label", MAX_GAME_LABEL_CHARS.to_string()),
        ("note", NOTE.trim_end().to_owned()),
        ("kinds", kinds.join(", ")),
        ("package_mb", (RULES.max_bytes / 1024 / 1024).to_string()),
        ("files", RULES.max_files.to_string()),
        ("say_kb", (LONGEST_SAY / 1024).to_string()),
        ("now_kb", (LONGEST_NOW / 1024).to_string()),
        ("messages", MESSAGES_A_SECOND.to_string()),
        ("bytes_kb", (BYTES_A_SECOND / 1024).to_string()),
        ("example", EXAMPLE.trim_end().to_owned()),
    ];
    let mut text = include_str!("game_guide.md").to_owned();
    for (name, part) in parts {
        text = text.replace(&format!("{{{name}}}"), &part);
    }
    // Where git writes files the Windows way.
    text.replace('\r', "")
}
