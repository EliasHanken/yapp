//! **A rented server on a panel**: what runs on it, what went wrong and why, a restart for each
//! program and a new version for the shop. The one it's made for is pretend, and says so.
//!
//! - [`page`]: what the panel shows.
//! - here: how to read the programs' logs.
//! - `yapp-machine` does the rest: it asks the machine, says in the chat that something is wrong
//!   and that it's well again, and decides who may press.
//!
//! README.md says how to run it and how to make it yours.

pub mod page;

use yapp_bot::{Bot, Client};
use yapp_machine::keeper::{self, About, Past};
use yapp_machine::settings::Settings;
use yapp_machine::state::What;
use yapp_machine::watch::Sign;

/// The panel's id in the manifest.
const PANEL: &str = "machine";

/// What the programs write when they go wrong.
const SIGNS: &[Sign] = &[
    Sign {
        words: &["POST /order", " 500 "],
        // How many fail, the machine has counted.
        means: None,
        helps: Some(What::Back),
    },
    Sign {
        // The machine's own words, before the log has one.
        words: &["orders fail since version"],
        means: None,
        helps: Some(What::Back),
    },
    Sign {
        words: &["ERROR", "doesn't answer, giving up"],
        means: Some("It can't reach the mail server it sends through, so it gives up each time."),
        helps: None,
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
        log_lines: page::LOG_LINES,
        // A day.
        past: Past::Machine(1440),
        page: page::page,
    };
    keeper::bot(client, settings, about).await
}
