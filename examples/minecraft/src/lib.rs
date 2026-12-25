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

use anyhow::Context as _;
use yapp_bot::{Bot, Client, LiveLines};
use yapp_machine::keeper::{self, About};
use yapp_machine::settings::Settings;
use yapp_machine::state::What;
use yapp_machine::watch::Sign;
use yapp_machine::{Machine, live};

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
        page: page::page,
    };
    let log = game_log(&settings)?;
    Ok(keeper::bot(client, settings, about).await?.live_lines(&log))
}

/// The game's log as it's written, for whoever looks at its sheet on the panel ([`page::LOG`]).
/// The machine is asked for it only while somebody does.
pub fn game_log(settings: &Settings) -> anyhow::Result<LiveLines> {
    let machine = Machine::new(&settings.command)?;
    let game = settings.programs.first().context("no game to follow")?;
    Ok(live::log(machine, game.clone(), (PANEL, page::LOG), SIGNS))
}
