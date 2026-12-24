//! **Server watch** keeps one message in a channel that always shows how something is: a
//! game server, a website, a greenhouse. The message is changed in place, never posted
//! again. While something's wrong it has a button, **I'm on it**, that shows who is.
//!
//! - [`source`]: how to find out. A program's output or an address; add your own there.
//! - [`watch`]: what's known from the answers and silences. No input or output.
//! - [`page`]: what the message says.
//! - [`keeper`]: asks, remembers and shows, and handles `/watch` and the button.
//!
//! README.md says how to set it up. It only looks: it can't change a thing on the machine.

pub mod config;
pub mod keeper;
pub mod page;
pub mod source;
pub mod watch;

use yapp_bot::{Bot, Client};

use config::Config;
use keeper::Keeper;

/// The bot on `client`, looking at what `config` names.
pub async fn bot(client: Client, config: Config) -> anyhow::Result<Bot> {
    let keeper = Keeper::start(client.clone(), config).await?;
    let for_button = keeper.clone();
    let bot = Bot::new(client)
        .command("watch", move |asked| {
            let keeper = keeper.clone();
            async move { keeper.watch(asked).await }
        })
        .button(page::ON_IT, move |pressed| {
            let keeper = for_button.clone();
            async move { keeper.on_it(pressed).await }
        });
    Ok(bot)
}
