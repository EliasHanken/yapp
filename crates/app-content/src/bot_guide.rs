//! The other text for people's own AIs, beside the [guide](crate::guide) to panels: how to write
//! the program behind a bot that answers. The words are in `bot_guide.md`.

use yapp_domain::MAX_BODY_CHARS;

use crate::program::PRESS;

/// The program in it: `examples/bots/plants`.
const EXAMPLE: &str = include_str!("../../../examples/bots/plants/bot.py");

const LINE_IN: &str = r#"{"why": "write", "channel": "0193f000-0000-7000-8000-00000000000a", "maker": "0193f000-0000-7000-8000-000000000002", "text": "who needs water?", "by": {"id": "0193f000-0000-7000-8000-000000000001", "name": "Mira"}, "written_at": "2026-12-25T18:02:11Z"}"#;
const LINE_SAY: &str = r#"{"say": "Nobody is thirsty today."}"#;
const LINE_POST: &str = r#"{"post": "Mira watered the basil. Thank you!"}"#;

/// The whole text. The app adds what the bot is called and how it's checked.
pub fn text() -> String {
    let parts = [
        ("line_in", LINE_IN.to_owned()),
        ("line_say", LINE_SAY.to_owned()),
        ("line_post", LINE_POST.to_owned()),
        ("chars", MAX_BODY_CHARS.to_string()),
        ("seconds", PRESS.as_secs().to_string()),
        ("example", EXAMPLE.trim_end().to_owned()),
    ];
    let mut text = include_str!("bot_guide.md").to_owned();
    for (name, part) in parts {
        text = text.replace(&format!("{{{name}}}"), &part);
    }
    // Where git writes files the Windows way.
    text.replace('\r', "")
}
