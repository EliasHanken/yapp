//! **A game server on a panel**: who plays, how full its memory is, what went wrong and why,
//! and a few buttons for its admins. The one it's made for is pretend, and says so.
//!
//! - [`page`]: what the panel shows.
//! - here: how to read the game's log, and how people follow it as it's written.
//! - `yapp-machine` does the rest: it asks the machine, says in the chat that the game is down
//!   and that it's back, and decides who may press.
//!
//! README.md says how to run it and how to make it yours.

pub mod page;

use yapp_bot::{Bot, Client};
use yapp_machine::keeper::{self, About, Past};
use yapp_machine::settings::Settings;
use yapp_machine::state::What;
use yapp_machine::watch::Sign;

/// The panel's id in the manifest.
const PANEL: &str = "server";

/// What the game writes when it goes wrong. Players write in the same log, but never a line of
/// its own with `ERROR]` in it.
const SIGNS: &[Sign] = &[
    Sign {
        words: &["/ERROR]", "Out of memory"],
        means: Some("It used up its memory and stopped."),
        helps: Some(What::Memory),
    },
    Sign {
        words: &["disk is full"],
        means: None,
        helps: None,
    },
];

/// The bot on `client`.
pub async fn bot(client: Client, settings: Settings) -> anyhow::Result<Bot> {
    let about = About {
        panel: PANEL,
        signs: SIGNS,
        line: page::game_line,
        // An evening.
        past: Past::Programs(240),
        page: page::page,
    };
    keeper::bot(client, settings, about).await
}
