//! **Front desk**: people write down what they need with `/request`, and whoever can help
//! presses **I'll take it**. Everyone sees what waits, who has what, and for how long.
//!
//! - [`desk`]: the list and its rules.
//! - [`page`]: what the panel shows.
//! - here: the command and the buttons.
//!
//! README.md says how to run it and how to make it yours.

pub mod desk;
pub mod page;

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::{ChannelId, UserId};
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use desk::{Desk, Pressed};

/// As the manifest calls it.
const PANEL: &str = "requests";
/// How often to see how long the oldest has waited.
const EVERY: Duration = Duration::from_secs(60);

/// What a button does to a request, by its number.
type Act = fn(&mut Desk, &str, UserId) -> Pressed;

/// The bot on `client`.
pub fn bot(client: Client) -> Bot {
    let panel = Panel::new(PANEL, |client: Client, channel| async move {
        let desk: Desk = client.stored(&key(channel)).await?.unwrap_or_default();
        Ok(page::page(&desk, OffsetDateTime::now_utc()))
    })
    .every(EVERY);
    let does = |act: Act| {
        let panel = panel.clone();
        move |pressed| press(pressed, panel.clone(), act)
    };
    let asked = panel.clone();
    Bot::new(client)
        .panel(&panel)
        .command("request", move |i| ask(i, asked.clone()))
        .button(page::TAKE, does(Desk::take))
        .button(page::DONE, does(Desk::finish))
}

async fn ask(asked: Interaction, panel: Panel) -> Result<()> {
    let what = asked.text_option("what").unwrap_or_else(|| asked.text());
    let what = what.trim().to_owned();
    if what.is_empty() {
        let hint = "Say what you need, like: /request a key for the shed";
        return asked.reply_private(hint).await;
    }
    let (channel, who) = (asked.channel_id(), asked.user().id);
    // The command works everywhere, and the list is only where its panel is.
    let panels = asked.client().panels().await?;
    if !panels.iter().any(|panel| panel.channel_id == channel) {
        let elsewhere = "There's no list in this channel. Ask in the one with the Requests tab.";
        return asked.reply_private(elsewhere).await;
    }
    let add = |desk: &mut Desk| desk.ask(&what, who, OffsetDateTime::now_utc());
    let number = asked.client().update(&key(channel), add).await?;
    panel.changed(channel);
    match number {
        Some(_) => {
            asked
                .reply_private("It's on the list, on the Requests tab.")
                .await
        }
        None => {
            let full = "The list is full. Help with one, and there's room for yours.";
            asked.reply_private(full).await
        }
    }
}

async fn press(pressed: Interaction, panel: Panel, act: Act) -> Result<()> {
    let (channel, who) = (pressed.channel_id(), pressed.user().id);
    let number = pressed.row().unwrap_or_default().to_owned();
    let press = |desk: &mut Desk| act(desk, &number, who);
    let came_to = pressed.client().update(&key(channel), press).await?;
    panel.changed(channel);
    match came_to {
        Pressed::Fine => pressed.ack().await,
        Pressed::Theirs => pressed.reply_private("Somebody else is on that one.").await,
        Pressed::Gone => pressed.reply_private("That one is done already.").await,
    }
}

/// Where a channel's list is kept.
fn key(channel: ChannelId) -> String {
    format!("desk:{channel}")
}
